package com.localpocket.android.platform

import com.localpocket.core.DeviceKind
import com.localpocket.core.DiscoveryInfo
import com.localpocket.core.PeerEndpoint

/** TXT record conventions for `_localpocket._tcp` (port of DiscoveryTXT.swift; wire unchanged, D10). */
object DiscoveryTxt {
    const val SERVICE_TYPE = "_localpocket._tcp"

    /** Builds a PeerEndpoint from a resolved service (keys case-insensitive, long-form aliases accepted). */
    fun endpoint(host: String, port: Int, txt: Map<String, String>, instanceName: String? = null): PeerEndpoint {
        val t = LinkedHashMap<String, String>()
        for ((k, v) in txt) { val lk = k.lowercase(); if (lk !in t) t[lk] = v }
        val kindRaw = (t["k"] ?: t["kind"] ?: "").lowercase()
        val kind = DeviceKind.entries.firstOrNull { it.wireName == kindRaw } ?: DeviceKind.OTHER
        val name = sanitize(t["n"] ?: t["name"], 64) ?: defaultName(kind)
        return PeerEndpoint(
            host = normalizedHost(host), port = port, name = name, kind = kind,
            shortCode = sanitize(t["c"] ?: t["code"], 12), groupTag = sanitize(t["g"] ?: t["tag"], 64),
            instanceName = instanceName, acceptsInvites = t["i"] == "1", sharedTag = sanitize(t["s"], 64), acceptsJoinRequests = t["j"] == "1",
        )
    }

    fun normalizedHost(host: String): String {
        var h = host.trim()
        while (h.endsWith(".")) h = h.dropLast(1)
        // Link-local IPv6 from NSD carries a scope ("fe80::1%wlan0"); keep it, strip brackets.
        return h.removePrefix("[").removeSuffix("]")
    }

    fun defaultName(kind: DeviceKind): String = when (kind) {
        DeviceKind.MAC -> "Mac"
        DeviceKind.IPHONE -> "iPhone"
        DeviceKind.IPAD -> "iPad"
        DeviceKind.WINDOWS -> "Windows PC"
        DeviceKind.ANDROID -> "Android"
        DeviceKind.OTHER -> "Device"
    }

    fun sanitize(s: String?, maxLength: Int): String? {
        if (s == null) return null
        val cleaned = s.filter { !it.isISOControl() }.trim()
        return cleaned.ifEmpty { null }?.take(maxLength)
    }

    /** NSD gives TXT values as bytes. */
    fun decodeAttributes(attrs: Map<String, ByteArray?>): Map<String, String> =
        attrs.mapValues { (_, v) -> v?.decodeToString() ?: "" }
}

/** What the platform advertises (NsdManager.registerService) — behind an interface for tests. */
interface ServiceAdvertiser {
    /** null stops advertising. */
    fun update(info: DiscoveryInfo?)
}

/** DNS-SD browse + resolve; results replace the previous list. */
interface ServiceBrowser {
    var onResults: ((List<Discovered>) -> Unit)?
    fun start(serviceType: String)
    fun stop()
}

data class Discovered(val instanceName: String, val endpoint: PeerEndpoint)

/** Wi-Fi / Ethernet rule from the system network callback. */
interface NetworkMonitor {
    fun start(onChange: (Boolean) -> Unit)
    fun stop()
    /** The rule right now, asked synchronously (null = unknown: wait for the callback). */
    fun current(): Boolean? = null
}

/** The phone rule (iPhone: Wi-Fi only): Wi-Fi or Ethernet transport, never cellular-only. */
object NetworkRule {
    fun allowed(wifi: Boolean, ethernet: Boolean, cellular: Boolean): Boolean = wifi || ethernet
}
