package com.localpocket.shared

import com.localpocket.core.CoreText
import com.localpocket.core.DeviceInfo
import com.localpocket.core.DeviceKind
import com.localpocket.shared.state.PeerWording
import kotlinx.coroutines.runBlocking
import java.util.Locale
import kotlin.test.AfterTest
import kotlin.test.BeforeTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** The sync pill's "… away" wording (port of the iPhone's PeerWording, AndroidWindowsPeerTests). */
class PeerWordingTest {
    private var oldTr: (String) -> String = { it }

    @BeforeTest fun english() { oldTr = CoreText.translator; CoreText.translator = { it } }
    @AfterTest fun restore() { CoreText.translator = oldTr }

    private fun dev(name: String, kind: DeviceKind, me: Boolean = false, online: Boolean = false) =
        DeviceInfo(name, name, kind, me, online || me, "", null)

    private val me = dev("Pixel 9", DeviceKind.ANDROID, me = true)

    @Test fun noMembers() {
        // Case: no group state yet (empty member list).
        // Expected: "Mac away" (the iPhone's wording with no other device); no shared kind.
        assertEquals("Mac away", PeerWording.awayLabel(emptyList()))
        assertNull(PeerWording.sharedKind(emptyList()))
    }

    @Test fun onlyThisDevice() {
        // Case: the group has only this phone.
        // Expected: "Mac away"; no shared kind (this device is never counted).
        assertEquals("Mac away", PeerWording.awayLabel(listOf(me)))
        assertNull(PeerWording.sharedKind(listOf(me)))
    }

    @Test fun oneOtherDeviceOfEachKind() {
        // Case: this phone plus one other device: Mac, Android phone, PC, iPhone, iPad, unknown kind.
        // Expected: "Mac away", "Android phone away", "PC away", "iPhone away", "iPad away", "device away".
        assertEquals("Mac away", PeerWording.awayLabel(listOf(me, dev("MacBook", DeviceKind.MAC))))
        assertEquals("Android phone away", PeerWording.awayLabel(listOf(me, dev("Pixel 8", DeviceKind.ANDROID))))
        assertEquals("PC away", PeerWording.awayLabel(listOf(me, dev("Desk PC", DeviceKind.WINDOWS))))
        assertEquals("iPhone away", PeerWording.awayLabel(listOf(me, dev("Wen's iPhone", DeviceKind.IPHONE))))
        assertEquals("iPad away", PeerWording.awayLabel(listOf(me, dev("iPad", DeviceKind.IPAD))))
        assertEquals("device away", PeerWording.awayLabel(listOf(me, dev("Box", DeviceKind.OTHER))))
    }

    @Test fun severalOthersOfOneKind() {
        // Case: two other Android phones; two other Macs; two PCs listed before this phone.
        // Expected: "Android phone away", "Mac away", "PC away"; shared kind ANDROID / MAC / WINDOWS.
        val androids = listOf(me, dev("Pixel 8", DeviceKind.ANDROID), dev("Galaxy", DeviceKind.ANDROID))
        assertEquals("Android phone away", PeerWording.awayLabel(androids))
        assertEquals(DeviceKind.ANDROID, PeerWording.sharedKind(androids))
        val macs = listOf(me, dev("MacBook", DeviceKind.MAC), dev("iMac", DeviceKind.MAC))
        assertEquals("Mac away", PeerWording.awayLabel(macs))
        assertEquals(DeviceKind.MAC, PeerWording.sharedKind(macs))
        val pcs = listOf(dev("PC 1", DeviceKind.WINDOWS), dev("PC 2", DeviceKind.WINDOWS), me)
        assertEquals("PC away", PeerWording.awayLabel(pcs))
        assertEquals(DeviceKind.WINDOWS, PeerWording.sharedKind(pcs))
    }

    @Test fun mixedKinds() {
        // Case: other devices of mixed kinds: Mac + Android phone; iPhone + PC; Mac + iPad + Android.
        // Expected: "Devices away" each time; no shared kind.
        assertEquals("Devices away", PeerWording.awayLabel(listOf(me, dev("MacBook", DeviceKind.MAC), dev("Pixel 8", DeviceKind.ANDROID))))
        assertEquals("Devices away", PeerWording.awayLabel(listOf(me, dev("iPhone", DeviceKind.IPHONE), dev("PC", DeviceKind.WINDOWS))))
        val three = listOf(me, dev("MacBook", DeviceKind.MAC), dev("iPad", DeviceKind.IPAD), dev("Pixel 8", DeviceKind.ANDROID))
        assertEquals("Devices away", PeerWording.awayLabel(three))
        assertNull(PeerWording.sharedKind(three))
    }

    @Test fun thisDevicesKindIsIgnored() {
        // Case: this device is an Android phone and the only other device is a Mac (and the reverse: this Mac, other Android).
        // Expected: "Mac away" and "Android phone away": only the other devices' kinds count.
        assertEquals("Mac away", PeerWording.awayLabel(listOf(me, dev("MacBook", DeviceKind.MAC))))
        assertEquals("Android phone away", PeerWording.awayLabel(listOf(dev("MacBook", DeviceKind.MAC, me = true), dev("Pixel 8", DeviceKind.ANDROID))))
    }

    @Test fun onlineFlagDoesNotChangeTheWording() {
        // Case: the same Android peer marked online and offline (the pill decides when to show "away"; the wording only names kinds).
        // Expected: "Android phone away" both times; mixed kinds with one online still "Devices away".
        assertEquals("Android phone away", PeerWording.awayLabel(listOf(me, dev("Pixel 8", DeviceKind.ANDROID, online = false))))
        assertEquals("Android phone away", PeerWording.awayLabel(listOf(me, dev("Pixel 8", DeviceKind.ANDROID, online = true))))
        assertEquals("Devices away", PeerWording.awayLabel(listOf(me, dev("MacBook", DeviceKind.MAC, online = true), dev("PC", DeviceKind.WINDOWS))))
    }

    @Test fun displayNames() {
        // Case: every DeviceKind.
        // Expected: the iPhone's DeviceKind.displayName words.
        assertEquals(
            listOf("Mac", "iPhone", "iPad", "PC", "Android phone", "device"),
            listOf(DeviceKind.MAC, DeviceKind.IPHONE, DeviceKind.IPAD, DeviceKind.WINDOWS, DeviceKind.ANDROID, DeviceKind.OTHER).map(PeerWording::displayName),
        )
    }

    @Test fun everyKeyIsExported() {
        // Case: each catalog key PeerWording uses.
        // Expected: all 12 are exported Compose string keys (so they are translated in every language).
        assertEquals(12, PeerWording.keys.size)
        for (k in PeerWording.keys) assertTrue(Strings.keyFor(k) != null, "not exported: $k")
    }

    @Test fun germanWording() = runBlocking {
        // Case: JVM locale German with the core translations installed: Android-only group, Mac-only, mixed.
        // Expected: "Android-Telefon nicht in der Nähe", "Mac nicht in der Nähe", "Geräte nicht in der Nähe".
        val old = Locale.getDefault()
        try {
            Locale.setDefault(Locale.GERMAN)
            Strings.installCoreTranslations()
            assertEquals("Android-Telefon nicht in der Nähe", PeerWording.awayLabel(listOf(me, dev("Pixel 8", DeviceKind.ANDROID))))
            assertEquals("Mac nicht in der Nähe", PeerWording.awayLabel(listOf(me, dev("MacBook", DeviceKind.MAC))))
            assertEquals("Geräte nicht in der Nähe", PeerWording.awayLabel(listOf(me, dev("MacBook", DeviceKind.MAC), dev("PC", DeviceKind.WINDOWS))))
        } finally { Locale.setDefault(old) }
    }

    private val r30 = "You can restore it for 30 days."

    @Test fun deleteMessageEveryBranch() {
        // Case: delete confirmation body for: no members; only this phone; one other Mac; one PC; one iPhone; one Android phone; two Macs; mixed Mac + PC.
        // Expected: the iPhone catalog wording (Android overrides "your iPhone" to "this phone" on top):
        // Mac wording with no other device, all Macs or a single Mac; "your PC" / "your iPhone" / "your Android phone"; "all your devices" when mixed.
        val mac = "It leaves your iPhone and your Mac. $r30"
        assertEquals(mac, PeerWording.deleteMessage(emptyList()))
        assertEquals(mac, PeerWording.deleteMessage(listOf(me)))
        assertEquals(mac, PeerWording.deleteMessage(listOf(me, dev("MacBook", DeviceKind.MAC))))
        assertEquals("It leaves your iPhone and your PC. $r30", PeerWording.deleteMessage(listOf(me, dev("Desk PC", DeviceKind.WINDOWS))))
        assertEquals("It leaves your iPhone and your iPhone. $r30", PeerWording.deleteMessage(listOf(me, dev("Wen's iPhone", DeviceKind.IPHONE))))
        assertEquals("It leaves your iPhone and your Android phone. $r30", PeerWording.deleteMessage(listOf(me, dev("Pixel 8", DeviceKind.ANDROID))))
        assertEquals(mac, PeerWording.deleteMessage(listOf(me, dev("MacBook", DeviceKind.MAC), dev("iMac", DeviceKind.MAC))))
        assertEquals("It leaves all your devices. $r30", PeerWording.deleteMessage(listOf(me, dev("MacBook", DeviceKind.MAC), dev("Desk PC", DeviceKind.WINDOWS))))
    }

    @Test fun deleteMessageChinese() = runBlocking {
        // Case: JVM locale zh-Hans with the core translations installed: no other device, PC-only, Android-only, mixed.
        // Expected: the iPhone's zh-Hans wording with the kind name translated.
        val old = Locale.getDefault()
        try {
            Locale.setDefault(Locale.SIMPLIFIED_CHINESE)
            Strings.installCoreTranslations()
            assertEquals("它会从你的 iPhone 和 Mac 上移除。30 天内可以恢复。", PeerWording.deleteMessage(listOf(me)))
            assertEquals("它会从你的 iPhone 和 PC 上移除。30 天内可以恢复。", PeerWording.deleteMessage(listOf(me, dev("Desk PC", DeviceKind.WINDOWS))))
            assertEquals("它会从你的 iPhone 和 Android 手机 上移除。30 天内可以恢复。", PeerWording.deleteMessage(listOf(me, dev("Pixel 8", DeviceKind.ANDROID))))
            assertEquals("它会从你的所有设备上移除。30 天内可以恢复。", PeerWording.deleteMessage(listOf(me, dev("MacBook", DeviceKind.MAC), dev("PC", DeviceKind.WINDOWS))))
        } finally { Locale.setDefault(old) }
    }
}
