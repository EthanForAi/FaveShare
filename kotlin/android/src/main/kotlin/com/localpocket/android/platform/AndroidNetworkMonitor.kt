package com.localpocket.android.platform

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest

/** ConnectivityManager callback: allowed while any Wi-Fi or Ethernet network is up (hotspot client = Wi-Fi). */
class AndroidNetworkMonitor(context: Context) : NetworkMonitor {
    private val cm = context.getSystemService(ConnectivityManager::class.java)
    private var callback: ConnectivityManager.NetworkCallback? = null
    private val up = HashMap<Network, Boolean>()

    @Synchronized
    override fun start(onChange: (Boolean) -> Unit) {
        stop()
        fun report() = onChange(synchronized(up) { up.values.any { it } })
        val cb = object : ConnectivityManager.NetworkCallback() {
            override fun onCapabilitiesChanged(n: Network, c: NetworkCapabilities) {
                synchronized(up) {
                    up[n] = NetworkRule.allowed(
                        c.hasTransport(NetworkCapabilities.TRANSPORT_WIFI), c.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET),
                        c.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR),
                    )
                }
                report()
            }
            override fun onLost(n: Network) { synchronized(up) { up.remove(n) }; report() }
        }
        callback = cb
        // No NET_CAPABILITY_INTERNET: a home Wi-Fi without internet still syncs.
        val req = NetworkRequest.Builder().removeCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
            .addTransportType(NetworkCapabilities.TRANSPORT_WIFI).addTransportType(NetworkCapabilities.TRANSPORT_ETHERNET).build()
        cm.registerNetworkCallback(req, cb)
        report()
    }

    /** A share can start the process: callbacks come later, so ask the system for the networks up now. */
    override fun current(): Boolean? = runCatching {
        @Suppress("DEPRECATION")
        cm.allNetworks.any { n ->
            val c = cm.getNetworkCapabilities(n) ?: return@any false
            NetworkRule.allowed(c.hasTransport(NetworkCapabilities.TRANSPORT_WIFI), c.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET), c.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR))
        }
    }.getOrNull()

    @Synchronized
    override fun stop() {
        callback?.let { runCatching { cm.unregisterNetworkCallback(it) } }
        callback = null
        synchronized(up) { up.clear() }
    }
}
