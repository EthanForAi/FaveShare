package com.localpocket.android.platform

import com.localpocket.core.ActivityLog
import com.localpocket.core.CoreEvent
import com.localpocket.core.DiscoveryInfo
import com.localpocket.core.FaveCore
import com.localpocket.core.PeerEndpoint
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/**
 * Port of SyncCoordinator.swift: wires the network monitor, NSD advertiser and browser to the core
 * and to the app lifecycle.
 * - The core always hears the current network rule (`setNetworkAllowed`).
 * - Advertising and browsing run only in the foreground while sync is allowed (and entitled).
 * - The advertisement follows `discoveryInfo()`, refreshed on network changes and on
 *   MembersChanged / SyncStatusChanged / RemovedFromGroup.
 * - Browse results minus our own advertisement go to `peersChanged` and [discovered].
 */
class SyncCoordinator(
    private val core: FaveCore,
    private val scope: CoroutineScope,
    private val monitor: NetworkMonitor,
    private val advertiser: ServiceAdvertiser,
    private val browser: ServiceBrowser,
) : SyncControl {
    private val _networkAllowed = MutableStateFlow(false)
    override val networkAllowed: StateFlow<Boolean> = _networkAllowed.asStateFlow()
    private val _discovered = MutableStateFlow<List<PeerEndpoint>>(emptyList())
    override val discovered: StateFlow<List<PeerEndpoint>> = _discovered.asStateFlow()
    var advertised: DiscoveryInfo? = null; private set
    var isForeground = false; private set
    var isStarted = false; private set

    private var monitorAllowed = false
    /** Demo/tests: force the network rule. null = follow the monitor. */
    var networkOverride: Boolean? = null
        set(v) { if (field != v) { field = v; scope.launch { applyNetwork() } } }

    private var browsing = false
    private var netLogged = false
    private var lastPeers: String? = null
    private var eventsJob: Job? = null
    private val lock = Mutex()

    fun start() {
        if (isStarted) return
        isStarted = true
        browser.onResults = { list -> handle(list) }
        monitor.start { allowed -> monitorAllowed = allowed; scope.launch { applyNetwork() } }
        eventsJob = scope.launch {
            core.events().collect { e ->
                if (e == CoreEvent.MembersChanged || e == CoreEvent.SyncStatusChanged || e == CoreEvent.RemovedFromGroup) refreshAdvertisement()
            }
        }
    }

    fun shutdown() {
        eventsJob?.cancel(); eventsJob = null
        monitor.stop()
        stopDiscovery()
        isStarted = false
    }

    suspend fun enterForeground() {
        ActivityLog.debug("life", "sync foreground")
        isForeground = true
        core.setForeground(true)
        applyNetwork()
        if (_networkAllowed.value) core.syncNow()
    }

    suspend fun enterBackground() {
        isForeground = false
        stopDiscovery()
        core.setForeground(false)
    }

    override suspend fun syncNow() = core.syncNow()

    private val discoveryWanted: Boolean get() = isStarted && isForeground && _networkAllowed.value

    override suspend fun refreshAdvertisement() = lock.withLock {
        val info = if (discoveryWanted) core.discoveryInfo() else null
        val wanted = if (discoveryWanted) info else null
        if (wanted != advertised) {
            ActivityLog.info("bonjour", if (wanted == null) "advertising off" else "advertising ${wanted.instanceName} port ${wanted.port}")
            advertiser.update(wanted); advertised = wanted
        }
    }

    /**
     * "Send to …" from the share sheet, possibly in a process the share just started: the network
     * monitor's first callback may not have come yet. Takes the network rule from the system now
     * and tells the core before it dials (Android is free: no entitlement to wait for). Returns
     * whether the core may use the network.
     */
    suspend fun prepareForSend(): Boolean {
        if (!isStarted) start()
        monitor.current()?.let { if (it) monitorAllowed = true }
        applyNetwork()
        return _networkAllowed.value
    }

    suspend fun applyNetwork() {
        val allowed = networkOverride ?: monitorAllowed
        if (allowed != _networkAllowed.value || !netLogged) { netLogged = true; ActivityLog.info("net", if (allowed) "network allowed (Wi-Fi/Ethernet)" else "network not allowed (no Wi-Fi/Ethernet)") }
        _networkAllowed.value = allowed
        core.setNetworkAllowed(allowed)
        refreshAdvertisement()
        updateBrowser()
    }

    private suspend fun updateBrowser() {
        val want = discoveryWanted
        if (want && !browsing) {
            browsing = true
            ActivityLog.info("bonjour", "browsing on")
            browser.start(advertised?.serviceType ?: DiscoveryTxt.SERVICE_TYPE)
        } else if (!want && browsing) {
            browsing = false
            ActivityLog.info("bonjour", "browsing off")
            browser.stop()
            _discovered.value = emptyList()
            lastPeers = null
            core.peersChanged(emptyList())
        }
    }

    private fun stopDiscovery() {
        if (advertised != null) { advertiser.update(null); advertised = null }
        if (browsing) { browsing = false; ActivityLog.info("bonjour", "browsing off"); browser.stop() }
        lastPeers = null
        _discovered.value = emptyList()
    }

    private fun handle(services: List<Discovered>) {
        val own = advertised?.instanceName
        val peers = services.filter { it.instanceName != own }.map { it.endpoint }
        val summary = ActivityLog.peerSummary(peers)
        if (summary != lastPeers) { lastPeers = summary; ActivityLog.info("bonjour", summary) }
        _discovered.value = peers
        scope.launch { core.peersChanged(peers) }
    }
}

/** What the screens need from sync (a fake in tests). */
interface SyncControl {
    val networkAllowed: StateFlow<Boolean>
    val discovered: StateFlow<List<PeerEndpoint>>
    suspend fun syncNow()
    suspend fun refreshAdvertisement()
}
