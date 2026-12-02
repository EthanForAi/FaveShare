package com.localpocket.windows.platform

import com.localpocket.core.ActivityLog
import com.localpocket.core.DiscoveryInfo
import com.sun.jna.Native
import com.sun.jna.Pointer
import com.sun.jna.Structure
import com.sun.jna.WString
import com.sun.jna.win32.StdCallLibrary
import com.sun.jna.win32.W32APIOptions
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.TimeUnit

// Windows DNS-SD (windns.h, Windows 10 1809+): DnsServiceRegister / DnsServiceBrowse /
// DnsServiceResolve through JNA (design §4). Compile-checked on the Mac; it runs on Windows only.
// When the API is missing (older Windows) or fails, the app falls back to JmDNS.

@Suppress("FunctionName", "LocalVariableName")
internal interface DnsApi : StdCallLibrary {
    fun DnsServiceConstructInstance(
        pServiceName: WString, pHostName: WString, pIp4: Pointer?, pIp6: Pointer?,
        wPort: Short, wPriority: Short, wWeight: Short, dwPropertiesCount: Int, keys: Array<WString>?, values: Array<WString>?,
    ): Pointer?
    fun DnsServiceFreeInstance(pInstance: Pointer)
    fun DnsServiceRegister(request: RegisterRequest, cancel: Pointer?): Int
    fun DnsServiceDeRegister(request: RegisterRequest, cancel: Pointer?): Int
    fun DnsServiceBrowse(request: BrowseRequest, cancel: Cancel): Int
    fun DnsServiceBrowseCancel(cancel: Cancel): Int
    fun DnsServiceResolve(request: ResolveRequest, cancel: Cancel): Int
    fun DnsServiceResolveCancel(cancel: Cancel): Int
    fun DnsRecordListFree(p: Pointer, freeType: Int)

    interface RegisterComplete : StdCallLibrary.StdCallCallback { fun invoke(status: Int, ctx: Pointer?, instance: Pointer?) }
    interface BrowseCallback : StdCallLibrary.StdCallCallback { fun invoke(status: Int, ctx: Pointer?, records: Pointer?) }
    interface ResolveComplete : StdCallLibrary.StdCallCallback { fun invoke(status: Int, ctx: Pointer?, instance: Pointer?) }

    @Structure.FieldOrder("Version", "InterfaceIndex", "pServiceInstance", "pRegisterCompletionCallback", "pQueryContext", "hCredentials", "unicastEnabled")
    class RegisterRequest : Structure() {
        @JvmField var Version: Int = 1
        @JvmField var InterfaceIndex: Int = 0
        @JvmField var pServiceInstance: Pointer? = null
        @JvmField var pRegisterCompletionCallback: RegisterComplete? = null
        @JvmField var pQueryContext: Pointer? = null
        @JvmField var hCredentials: Pointer? = null
        @JvmField var unicastEnabled: Int = 0
    }

    @Structure.FieldOrder("Version", "InterfaceIndex", "QueryName", "pBrowseCallback", "pQueryContext")
    class BrowseRequest : Structure() {
        @JvmField var Version: Int = 1
        @JvmField var InterfaceIndex: Int = 0
        @JvmField var QueryName: WString? = null
        @JvmField var pBrowseCallback: BrowseCallback? = null
        @JvmField var pQueryContext: Pointer? = null
    }

    @Structure.FieldOrder("Version", "InterfaceIndex", "QueryName", "pResolveCompletionCallback", "pQueryContext")
    class ResolveRequest : Structure() {
        @JvmField var Version: Int = 1
        @JvmField var InterfaceIndex: Int = 0
        @JvmField var QueryName: WString? = null
        @JvmField var pResolveCompletionCallback: ResolveComplete? = null
        @JvmField var pQueryContext: Pointer? = null
    }

    @Structure.FieldOrder("reserved")
    class Cancel : Structure() { @JvmField var reserved: Pointer? = null }

    companion object {
        val INSTANCE: DnsApi? by lazy { runCatching { Native.load("dnsapi", DnsApi::class.java, W32APIOptions.UNICODE_OPTIONS) }.getOrNull() }
        const val DNS_REQUEST_PENDING = 9506
        const val DNS_TYPE_PTR = 12
    }
}

/** Reads a `DNS_SERVICE_INSTANCE` (x64 layout: 4 pointers, 3 WORDs, DWORD count, 2 pointer arrays, DWORD). */
internal object DnsInstance {
    data class Value(val name: String, val host: String?, val ip4: String?, val port: Int, val txt: Map<String, String>)

    fun read(p: Pointer): Value {
        val ps = Native.POINTER_SIZE
        val name = p.getPointer(0)?.getWideString(0) ?: ""
        val host = p.getPointer(ps.toLong())?.getWideString(0)
        val ip4 = p.getPointer(2L * ps)?.getInt(0)?.let { v -> "${v and 0xff}.${(v shr 8) and 0xff}.${(v shr 16) and 0xff}.${(v ushr 24) and 0xff}" }
        val base = 4L * ps
        val port = p.getShort(base).toInt() and 0xffff
        val count = p.getInt(base + 8)
        val arrays = base + 12 + (if (ps == 8) 4 else 0) // DWORD count is padded to pointer alignment
        val keys = p.getPointer(arrays)
        val values = p.getPointer(arrays + ps)
        val txt = HashMap<String, String>()
        if (keys != null && values != null) for (i in 0 until count.coerceIn(0, 64)) {
            val k = keys.getPointer(i.toLong() * ps)?.getWideString(0) ?: continue
            txt[k] = values.getPointer(i.toLong() * ps)?.getWideString(0) ?: ""
        }
        return Value(name, host, ip4, port, txt)
    }
}

/** True when this Windows has the DNS-SD API (1809+). */
fun windowsDnsSdAvailable(): Boolean = Os.isWindows && runCatching {
    val api = DnsApi.INSTANCE ?: return false
    com.sun.jna.NativeLibrary.getInstance("dnsapi").getFunction("DnsServiceBrowse") != null && api.hashCode() != 0
}.getOrDefault(false)

class WindowsDnsSdAdvertiser : ServiceAdvertiser {
    private val api = DnsApi.INSTANCE
    private var request: DnsApi.RegisterRequest? = null
    private val callback = object : DnsApi.RegisterComplete { override fun invoke(status: Int, ctx: Pointer?, instance: Pointer?) {
        if (status == 0) ActivityLog.info("bonjour", "advertiser ready (DNS-SD)") else ActivityLog.error("bonjour", "advertiser failed (DNS-SD status $status)")
        instance?.let { api?.DnsServiceFreeInstance(it) } } }

    @Synchronized override fun update(info: DiscoveryInfo?) {
        val a = api ?: return
        request?.let { runCatching { a.DnsServiceDeRegister(it, null) } }
        request = null
        if (info == null) return
        val host = Os.computerName() + ".local"
        val keys = info.txt.keys.toList()
        val instance = a.DnsServiceConstructInstance(
            WString("${info.instanceName}.${info.serviceType}.local"), WString(host), null, null,
            info.port.toShort(), 0, 0, keys.size,
            keys.map { WString(it) }.toTypedArray(), keys.map { WString(info.txt[it] ?: "") }.toTypedArray(),
        ) ?: return
        val r = DnsApi.RegisterRequest().apply { pServiceInstance = instance; pRegisterCompletionCallback = callback }
        r.write()
        val rc = a.DnsServiceRegister(r, null)
        if (rc == DnsApi.DNS_REQUEST_PENDING) request = r else ActivityLog.error("bonjour", "advertiser failed (DnsServiceRegister $rc)")
    }
}

/**
 * Browses with DnsServiceBrowse, resolves each PTR answer with DnsServiceResolve. The Windows
 * browse delivers answers as they come; it is restarted every 60 s so services that left without
 * a goodbye drop out (entries not seen for 3 minutes are removed).
 */
class WindowsDnsSdBrowser : ServiceBrowser {
    override var onResults: ((List<DiscoveredService>) -> Unit)? = null
    private val api = DnsApi.INSTANCE
    private val found = ConcurrentHashMap<String, Pair<DiscoveredService, Long>>()
    private val resolving = ConcurrentHashMap<String, Pair<DnsApi.ResolveRequest, DnsApi.Cancel>>()
    private var cancel: DnsApi.Cancel? = null
    private var request: DnsApi.BrowseRequest? = null
    private var type: String? = null
    private val timer = Executors.newSingleThreadScheduledExecutor { r -> Thread(r, "FaveShare-dnssd").apply { isDaemon = true } }
    private var refresh: ScheduledFuture<*>? = null

    private val resolveCallback = object : DnsApi.ResolveComplete {
        override fun invoke(status: Int, ctx: Pointer?, instance: Pointer?) {
            if (status != 0 || instance == null) return
            val v = DnsInstance.read(instance)
            api?.DnsServiceFreeInstance(instance)
            resolving.remove(v.name)
            val host = v.ip4 ?: v.host ?: return
            val label = v.name.substringBefore("._")
            found[v.name] = DiscoveredService(label, DiscoveryTxt.endpoint(host, v.port, v.txt, label)) to System.currentTimeMillis()
            publish()
        }
    }

    private val browseCallback = object : DnsApi.BrowseCallback {
        override fun invoke(status: Int, ctx: Pointer?, records: Pointer?) {
            if (status != 0 || records == null) return
            var r: Pointer? = records
            val ps = Native.POINTER_SIZE.toLong()
            while (r != null) {
                val wType = r.getShort(2 * ps).toInt() and 0xffff
                val ttl = r.getInt(2 * ps + 8)
                if (wType == DnsApi.DNS_TYPE_PTR) {
                    val target = r.getPointer(2 * ps + 16)?.getWideString(0)
                    if (target != null) {
                        if (ttl == 0) { found.remove(target); publish() } else resolve(target)
                    }
                }
                r = r.getPointer(0)
            }
            api?.DnsRecordListFree(records, 1)
        }
    }

    private fun resolve(name: String) {
        val a = api ?: return
        if (resolving.containsKey(name)) return
        val req = DnsApi.ResolveRequest().apply { QueryName = WString(name); pResolveCompletionCallback = resolveCallback }
        val c = DnsApi.Cancel()
        resolving[name] = req to c
        if (a.DnsServiceResolve(req, c) != DnsApi.DNS_REQUEST_PENDING) resolving.remove(name)
    }

    private fun publish() {
        val cutoff = System.currentTimeMillis() - 180_000
        found.entries.removeIf { it.value.second < cutoff }
        onResults?.invoke(found.values.map { it.first })
    }

    @Synchronized private fun browse() {
        val a = api ?: return
        val t = type ?: return
        cancel?.let { runCatching { a.DnsServiceBrowseCancel(it) } }
        val req = DnsApi.BrowseRequest().apply { QueryName = WString("$t.local"); pBrowseCallback = browseCallback }
        val c = DnsApi.Cancel()
        request = req
        val rc = a.DnsServiceBrowse(req, c)
        cancel = if (rc == DnsApi.DNS_REQUEST_PENDING) c else null
        if (cancel == null) ActivityLog.error("bonjour", "browser failed (DnsServiceBrowse $rc)")
    }

    @Synchronized override fun start(serviceType: String) {
        type = serviceType
        browse()
        refresh = timer.scheduleAtFixedRate({ browse(); publish() }, 60, 60, TimeUnit.SECONDS)
    }

    @Synchronized override fun stop() {
        refresh?.cancel(false)
        cancel?.let { c -> api?.let { runCatching { it.DnsServiceBrowseCancel(c) } } }
        cancel = null
        for ((_, v) in resolving) api?.let { runCatching { it.DnsServiceResolveCancel(v.second) } }
        resolving.clear()
        found.clear()
        type = null
    }
}

/**
 * Discovery for this run: the Windows DNS-SD API when available, JmDNS otherwise (older
 * Windows, and the macOS dev runs). `-Dlp.discovery=jmdns|windows|none` overrides.
 */
fun platformDiscovery(): Pair<ServiceAdvertiser, ServiceBrowser> {
    val kind = System.getProperty("lp.discovery") ?: if (windowsDnsSdAvailable()) "windows" else "jmdns"
    ActivityLog.info("bonjour", "discovery: $kind")
    return when (kind) {
        "windows" -> WindowsDnsSdAdvertiser() to WindowsDnsSdBrowser()
        "none" -> NoAdvertiser() to NoBrowser()
        else -> JmDnsHolder().let { JmDnsAdvertiser(it) to JmDnsBrowser(it) }
    }
}
