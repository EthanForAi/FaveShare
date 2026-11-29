package com.localpocket.shared.state

import com.localpocket.core.CoreText
import com.localpocket.core.DeviceInfo
import com.localpocket.core.DeviceKind

/**
 * Wording that names the other group devices by kind, so a PC or an Android phone is not called
 * a Mac. Port of the iPhone's `PeerWording` and `DeviceKind.displayName` (Components.swift);
 * the words go through [CoreText] (the apps' translations).
 */
object PeerWording {
    /** "Mac", "PC", "Android phone"… for phrases like "Android phone away". */
    fun displayName(kind: DeviceKind): String = when (kind) {
        DeviceKind.MAC -> CoreText.l("Mac")
        DeviceKind.IPHONE -> CoreText.l("iPhone")
        DeviceKind.IPAD -> CoreText.l("iPad")
        DeviceKind.WINDOWS -> CoreText.l("PC")
        DeviceKind.ANDROID -> CoreText.l("Android phone")
        DeviceKind.OTHER -> CoreText.l("device")
    }

    /** The single kind all other devices share; null with no other device or with mixed kinds. */
    fun sharedKind(members: List<DeviceInfo>): DeviceKind? =
        members.filter { !it.isThisDevice }.map { it.kind }.toSet().singleOrNull()

    /** Sync pill when every other device is away. */
    fun awayLabel(members: List<DeviceInfo>): String {
        if (members.none { !it.isThisDevice }) return CoreText.l("Mac away")
        val kind = sharedKind(members) ?: return CoreText.l("Devices away")
        if (kind == DeviceKind.MAC) return CoreText.l("Mac away")
        return CoreText.f("%@ away", displayName(kind))
    }

    /** The catalog keys this object uses (tests check each one is exported). */
    val keys = listOf("Mac", "iPhone", "iPad", "PC", "Android phone", "device", "Mac away", "Devices away", "%@ away")
}
