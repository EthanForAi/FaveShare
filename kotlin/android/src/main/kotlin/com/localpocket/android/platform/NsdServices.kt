package com.localpocket.android.platform

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.util.Log
import com.localpocket.core.ActivityLog
import com.localpocket.core.DiscoveryInfo
import java.net.Inet4Address

private const val TAG = "FaveShareNsd"

/** NsdManager.registerService with the core's TXT keys (v k n c g i s). */
class NsdAdvertiser(context: Context) : ServiceAdvertiser {
    private val nsd = context.getSystemService(NsdManager::class.java)
    private var listener: NsdManager.RegistrationListener? = null

    @Synchronized
    override fun update(info: DiscoveryInfo?) {
        listener?.let { runCatching { nsd.unregisterService(it) } }
        listener = null
        if (info == null) return
        val si = NsdServiceInfo().apply {
            serviceName = info.instanceName
            serviceType = info.serviceType
            port = info.port
            for ((k, v) in info.txt) setAttribute(k, v)
        }
        val l = object : NsdManager.RegistrationListener {
            override fun onServiceRegistered(s: NsdServiceInfo) { Log.i(TAG, "advertising ${s.serviceName}"); ActivityLog.info("bonjour", "advertiser ready ${s.serviceName}") }
            override fun onRegistrationFailed(s: NsdServiceInfo, code: Int) { Log.w(TAG, "register failed $code"); ActivityLog.error("bonjour", "advertiser failed (NSD code $code)") }
            override fun onServiceUnregistered(s: NsdServiceInfo) {}
            override fun onUnregistrationFailed(s: NsdServiceInfo, code: Int) {}
        }
        listener = l
        runCatching { nsd.registerService(si, NsdManager.PROTOCOL_DNS_SD, l) }.onFailure { Log.w(TAG, "register", it); ActivityLog.error("bonjour", "advertiser failed: ${it.message}") }
    }
}

/** NsdManager discover + resolve (one resolve at a time, as older Android requires), multicast lock while browsing. */
class NsdBrowser(context: Context) : ServiceBrowser {
    private val nsd = context.getSystemService(NsdManager::class.java)
    private val wifi = context.applicationContext.getSystemService(WifiManager::class.java)
    private val main = Handler(Looper.getMainLooper())
    private var lock: WifiManager.MulticastLock? = null
    private var discovery: NsdManager.DiscoveryListener? = null
    private val resolved = LinkedHashMap<String, Discovered>()
    private val queue = ArrayDeque<NsdServiceInfo>()
    private var resolving = false
    override var onResults: ((List<Discovered>) -> Unit)? = null

    @Synchronized
    override fun start(serviceType: String) {
        stop()
        lock = wifi?.createMulticastLock("FaveShare")?.apply { setReferenceCounted(false); acquire() }
        val l = object : NsdManager.DiscoveryListener {
            override fun onDiscoveryStarted(t: String) { ActivityLog.info("bonjour", "browser ready") }
            override fun onDiscoveryStopped(t: String) {}
            override fun onStartDiscoveryFailed(t: String, code: Int) { Log.w(TAG, "discovery failed $code"); ActivityLog.error("bonjour", "browser failed (NSD code $code)") }
            override fun onStopDiscoveryFailed(t: String, code: Int) {}
            override fun onServiceFound(s: NsdServiceInfo) = main.post { enqueue(s) }.let {}
            override fun onServiceLost(s: NsdServiceInfo) = main.post {
                if (resolved.remove(s.serviceName) != null) publish()
            }.let {}
        }
        discovery = l
        runCatching { nsd.discoverServices(serviceType, NsdManager.PROTOCOL_DNS_SD, l) }.onFailure { Log.w(TAG, "discover", it); ActivityLog.error("bonjour", "browser failed: ${it.message}") }
    }

    @Synchronized
    override fun stop() {
        discovery?.let { runCatching { nsd.stopServiceDiscovery(it) } }
        discovery = null
        lock?.let { if (it.isHeld) it.release() }
        lock = null
        resolved.clear(); queue.clear(); resolving = false
    }

    private fun enqueue(s: NsdServiceInfo) {
        if (discovery == null) return
        queue.addLast(s)
        next()
    }

    @Suppress("DEPRECATION")
    private fun next() {
        if (resolving) return
        val s = queue.removeFirstOrNull() ?: return
        resolving = true
        val l = object : NsdManager.ResolveListener {
            override fun onResolveFailed(si: NsdServiceInfo, code: Int) = main.post { ActivityLog.debug("bonjour", "resolve failed ${si.serviceName} (code $code)"); resolving = false; next() }.let {}
            override fun onServiceResolved(si: NsdServiceInfo) = main.post {
                resolving = false
                val addr = if (Build.VERSION.SDK_INT >= 34) si.hostAddresses.firstOrNull { it is Inet4Address } ?: si.hostAddresses.firstOrNull() else si.host
                if (addr != null && discovery != null) {
                    val txt = DiscoveryTxt.decodeAttributes(si.attributes)
                    resolved[si.serviceName] = Discovered(si.serviceName, DiscoveryTxt.endpoint(addr.hostAddress ?: "", si.port, txt, si.serviceName))
                    publish()
                }
                next()
            }.let {}
        }
        runCatching { nsd.resolveService(s, l) }.onFailure { resolving = false; main.post { next() } }
    }

    private fun publish() { onResults?.invoke(resolved.values.toList()) }
}
