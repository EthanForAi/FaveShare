package com.localpocket.windows.platform

import com.localpocket.core.ActivityLog
import com.localpocket.core.CoreEvent
import com.localpocket.core.DeviceKind
import com.localpocket.core.DiscoveryInfo
import com.localpocket.core.FaveCore
import com.localpocket.core.PeerEndpoint
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import java.net.Inet4Address
import java.net.InetAddress
import java.net.NetworkInterface
import javax.jmdns.JmDNS
import javax.jmdns.ServiceEvent
import javax.jmdns.ServiceInfo
import javax.jmdns.ServiceListener

/** TXT conventions for `_localpocket._tcp` (the Apple DiscoveryTXT, unchanged: design D10). */
object DiscoveryTxt {
    const val SERVICE_TYPE = "_localpocket._tcp"

    /** A resolved service → endpoint. Unknown kinds → OTHER; a missing name falls back to the kind. */
    fun endpoint(host: String, port: Int, txt: Map<String, String>, instanceName: String? = null): PeerEndpoint {
        val t = HashMap<String, String>()
        for ((k, v) in txt) t.putIfAbsent(k.lowercase(), v)
        val kindRaw = (t["k"] ?: t["kind"] ?: "").lowercase()
        val kind = DeviceKind.entries.firstOrNull { it.wireName == kindRaw } ?: DeviceKind.OTHER
        val name = sanitize(t["n"] ?: t["name"], 64) ?: defaultName(kind)
        return PeerEndpoint(
            host = normalizedHost(host), port = port, name = name, kind = kind,
            shortCode = sanitize(t["c"] ?: t["code"], 12), groupTag = sanitize(t["g"] ?: t["tag"], 64),
            instanceName = instanceName, acceptsInvites = t["i"] == "1", sharedTag = sanitize(t["s"], 64), acceptsJoinRequests = t["j"] == "1",
        )
    }

    fun normalizedHost(host: String): String = host.trim().trimEnd('.')

    fun defaultName(kind: DeviceKind) = when (kind) {
        DeviceKind.MAC -> "Mac"; DeviceKind.IPHONE -> "iPhone"; DeviceKind.IPAD -> "iPad"
        DeviceKind.WINDOWS -> "Windows PC"; DeviceKind.ANDROID -> "Android"; DeviceKind.OTHER -> "Device"
    }

    fun sanitize(s: String?, maxLength: Int): String? {
        val c = s?.filter { !it.isISOControl() }?.trim() ?: return null
        return c.takeIf { it.isNotEmpty() }?.take(maxLength)
    }
}

/** A service seen on the network. */
data class DiscoveredService(val instanceName: String, val endpoint: PeerEndpoint)

/** Publishes this device's service (null = stop advertising). */
interface ServiceAdvertiser {
    fun update(info: DiscoveryInfo?)
    fun close() = update(null)
}

/** Browses for services; [onResults] gets the full current list after every change. */
interface ServiceBrowser {
    var onResults: ((List<DiscoveredService>) -> Unit)?
    fun start(serviceType: String)
    fun stop()
}

/** Reports whether sync may run on the current networks (Wi-Fi or Ethernet up). */
interface NetworkWatcher {
    fun start(onChange: (Boolean) -> Unit)
    fun stop()
}

/**
 * Wires the network watcher, advertiser and browser to a core — the Kotlin port of the Apple
 * SyncCoordinator: the core always hears the network rule; advertising and browsing run only
 * while sync is allowed (Windows is always "foreground": it lives in the tray); the advertisement
 * follows `discoveryInfo()` and is refreshed on MembersChanged / SyncStatusChanged / RemovedFromGroup;
 * browse results minus our own instance go to `peersChanged`.
 */
class SyncCoordinator(
    private val core: FaveCore,
    private val network: NetworkWatcher,
    private val advertiser: ServiceAdvertiser,
    private val browser: ServiceBrowser,
    private val scope: CoroutineScope,
) {
    private val _discovered = MutableStateFlow<List<PeerEndpoint>>(emptyList())
    val discovered: StateFlow<List<PeerEndpoint>> = _discovered
    private val _networkAllowed = MutableStateFlow(false)
    val networkAllowed: StateFlow<Boolean> = _networkAllowed
    var advertised: DiscoveryInfo? = null; private set
    private var monitorAllowed = false
    private var browsing = false
    private var started = false
    private var events: Job? = null
    private val lock = Mutex()

    fun start() {
        if (started) return
        started = true
        browser.onResults = { services -> handle(services) }
        events = scope.launch {
            core.events().collect { e ->
                if (e == CoreEvent.MembersChanged || e == CoreEvent.SyncStatusChanged || e == CoreEvent.RemovedFromGroup) refreshAdvertisement()
            }
        }
        network.start { allowed ->
            monitorAllowed = allowed
            scope.launch { applyNetwork() }
        }
        scope.launch { core.setForeground(true) }
    }

    fun shutdown() {
        events?.cancel()
        network.stop()
        if (advertised != null) { advertiser.update(null); advertised = null }
        if (browsing) { browsing = false; browser.stop() }
        started = false
    }

    private val wanted get() = started && _networkAllowed.value

    suspend fun refreshAdvertisement() = lock.withLock {
        val info = if (wanted) core.discoveryInfo() else null
        val w = if (wanted) info else null
        if (w != advertised) {
            ActivityLog.info("bonjour", if (w == null) "advertising off" else "advertising ${w.instanceName} port ${w.port}")
            advertiser.update(w); advertised = w
        }
    }

    private var netLogged = false
    private var lastPeers: String? = null

    private suspend fun applyNetwork() {
        if (monitorAllowed != _networkAllowed.value || !netLogged) { netLogged = true; ActivityLog.info("net", if (monitorAllowed) "network allowed (Wi-Fi/Ethernet up)" else "network not allowed (no Wi-Fi/Ethernet)") }
        _networkAllowed.value = monitorAllowed
        core.setNetworkAllowed(monitorAllowed)
        refreshAdvertisement()
        if (wanted && !browsing) {
            browsing = true
            ActivityLog.info("bonjour", "browsing on")
            browser.start(advertised?.serviceType ?: DiscoveryTxt.SERVICE_TYPE)
        } else if (!wanted && browsing) {
            browsing = false
            ActivityLog.info("bonjour", "browsing off")
            lastPeers = null
            browser.stop()
            _discovered.value = emptyList()
            core.peersChanged(emptyList())
        }
        if (monitorAllowed) core.syncNow()
    }

    private fun handle(services: List<DiscoveredService>) {
        val own = advertised?.instanceName
        val peers = services.filter { it.instanceName != own }.map { it.endpoint }
        val summary = ActivityLog.peerSummary(peers)
        if (summary != lastPeers) { lastPeers = summary; ActivityLog.info("bonjour", summary) }
        _discovered.value = peers
        scope.launch { core.peersChanged(peers) }
    }
}

/** Java NetworkInterface polling (every 3 s): allowed while any non-loopback, non-virtual interface with an address is up. */
class InterfaceNetworkWatcher(private val scope: CoroutineScope, private val intervalMs: Long = 3000) : NetworkWatcher {
    private var job: Job? = null

    companion object {
        /** Adapter names that are not a LAN (VPN tunnels, Hyper-V/WSL/VirtualBox/VMware switches, Bluetooth PAN). */
        fun isLan(name: String, displayName: String?): Boolean {
            val s = (name + " " + (displayName ?: "")).lowercase()
            val virtual = listOf("virtual", "vethernet", "hyper-v", "wsl", "vmware", "vbox", "virtualbox", "tap-", "tun", "wireguard",
                "loopback", "bluetooth", "teredo", "isatap", "utun", "awdl", "llw", "bridge", "docker", "zerotier", "tailscale")
            return virtual.none { s.contains(it) }
        }

        fun currentlyAllowed(): Boolean = runCatching {
            NetworkInterface.getNetworkInterfaces().toList().any { ni ->
                ni.isUp && !ni.isLoopback && !ni.isPointToPoint && isLan(ni.name, ni.displayName) &&
                    ni.inetAddresses.toList().any { it is Inet4Address && !it.isLinkLocalAddress && !it.isLoopbackAddress }
            }
        }.getOrDefault(false)
    }

    override fun start(onChange: (Boolean) -> Unit) {
        if (job != null) return
        job = scope.launch(kotlinx.coroutines.Dispatchers.IO) {
            var last: Boolean? = null
            while (true) {
                val now = currentlyAllowed()
                if (now != last) { last = now; onChange(now) }
                kotlinx.coroutines.delay(intervalMs)
            }
        }
    }

    override fun stop() { job?.cancel(); job = null }
}

/** Always allowed (tests, loopback runs). */
class FixedNetworkWatcher(var allowed: Boolean = true) : NetworkWatcher {
    private var cb: ((Boolean) -> Unit)? = null
    override fun start(onChange: (Boolean) -> Unit) { cb = onChange; onChange(allowed) }
    override fun stop() { cb = null }
    fun set(v: Boolean) { allowed = v; cb?.invoke(v) }
}

// MARK: JmDNS (fallback on Windows; also the macOS dev runs)

/** The first site-local IPv4 address of a LAN adapter (JmDNS binds to one address). */
fun lanAddress(): InetAddress? = runCatching {
    NetworkInterface.getNetworkInterfaces().toList()
        .filter { it.isUp && !it.isLoopback && !it.isPointToPoint && InterfaceNetworkWatcher.isLan(it.name, it.displayName) }
        .flatMap { it.inetAddresses.toList() }
        .firstOrNull { it is Inet4Address && it.isSiteLocalAddress }
}.getOrNull()

/** One JmDNS instance shared by the advertiser and the browser. */
class JmDnsHolder(private val address: () -> InetAddress? = ::lanAddress) {
    private var jmdns: JmDNS? = null
    @Synchronized fun get(): JmDNS? {
        jmdns?.let { return it }
        return runCatching { JmDNS.create(address(), "faveshare-" + Os.computerName().lowercase().filter { it.isLetterOrDigit() }) }.getOrNull()?.also { jmdns = it }
    }
    @Synchronized fun close() { runCatching { jmdns?.close() }; jmdns = null }
}

class JmDnsAdvertiser(private val holder: JmDnsHolder) : ServiceAdvertiser {
    private var current: ServiceInfo? = null
    @Synchronized override fun update(info: DiscoveryInfo?) {
        val j = holder.get() ?: return
        current?.let { runCatching { j.unregisterService(it) } }
        current = null
        if (info == null) return
        val si = ServiceInfo.create("${info.serviceType}.local.", info.instanceName, info.port, 0, 0, info.txt)
        runCatching { j.registerService(si) }
        current = si
    }
}

class JmDnsBrowser(private val holder: JmDnsHolder) : ServiceBrowser {
    override var onResults: ((List<DiscoveredService>) -> Unit)? = null
    private val found = LinkedHashMap<String, DiscoveredService>()
    private var type: String? = null
    private val listener = object : ServiceListener {
        override fun serviceAdded(e: ServiceEvent) { e.dns.requestServiceInfo(e.type, e.name, 3000) }
        override fun serviceRemoved(e: ServiceEvent) { synchronized(found) { found.remove(e.name) }; publish() }
        override fun serviceResolved(e: ServiceEvent) {
            val info = e.info ?: return
            val addr = info.inet4Addresses.firstOrNull()?.hostAddress ?: info.inetAddresses.firstOrNull()?.hostAddress ?: return
            val txt = HashMap<String, String>()
            for (k in info.propertyNames.toList()) txt[k] = info.getPropertyString(k) ?: ""
            synchronized(found) { found[e.name] = DiscoveredService(e.name, DiscoveryTxt.endpoint(addr, info.port, txt, e.name)) }
            publish()
        }
    }

    private fun publish() { onResults?.invoke(synchronized(found) { found.values.toList() }) }

    override fun start(serviceType: String) {
        val j = holder.get() ?: return
        type = "$serviceType.local."
        j.addServiceListener(type, listener)
    }

    override fun stop() {
        type?.let { t -> holder.get()?.removeServiceListener(t, listener) }
        type = null
        synchronized(found) { found.clear() }
    }
}

class NoAdvertiser : ServiceAdvertiser {
    val history = ArrayList<DiscoveryInfo?>()
    override fun update(info: DiscoveryInfo?) { history.add(info) }
}

class NoBrowser : ServiceBrowser {
    override var onResults: ((List<DiscoveredService>) -> Unit)? = null
    var running = false
    override fun start(serviceType: String) { running = true }
    override fun stop() { running = false }
    fun emit(list: List<DiscoveredService>) = onResults?.invoke(list)
}
