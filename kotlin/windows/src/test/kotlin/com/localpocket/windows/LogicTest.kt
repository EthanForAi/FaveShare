package com.localpocket.windows

import com.localpocket.core.*
import com.localpocket.shared.fake.FakeCore
import com.localpocket.windows.model.*
import com.localpocket.windows.platform.*
import com.localpocket.windows.ui.clickSelection
import com.localpocket.windows.ui.quickKey
import com.localpocket.windows.ui.quickPanelOrigin
import com.localpocket.windows.ui.showsBadge
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import java.util.Locale
import kotlin.test.AfterTest
import kotlin.test.BeforeTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** Strings, discovery TXT, the coordinator, models and small UI rules. */
class LogicTest {
    @BeforeTest fun english() { com.localpocket.core.CoreText.translator = { it }; WinText.installAdapters("en") }
    @AfterTest fun reset() { com.localpocket.core.CoreText.translator = { it } }

    // MARK: Strings

    @Test fun byteSizesMatchTheMacInEveryRegion() {
        // Case: the settings cache label and file sizes (Fmt.bytes) with an English, a German and a
        // Swiss German format locale installed the way WinText.install does at start.
        // Expected: like the Mac's ByteCountFormatter: "524.3 MB" (not "524 MB"), "524,3 MB" in
        // Germany, "524.3 MB" in Switzerland (de_CH uses a point); whole sizes have no separator.
        try {
            WinText.installNumberFormat(Locale.US)
            assertEquals("524.3 MB", Fmt.bytes(524_288_000))
            WinText.installNumberFormat(Locale.GERMANY)
            assertEquals("524,3 MB", Fmt.bytes(524_288_000))
            assertEquals("1,01 GB", Fmt.bytes(1_005_000_000))
            assertEquals("2 KB", Fmt.bytes(1500))
            WinText.installNumberFormat(Locale.forLanguageTag("de-CH"))
            assertEquals("524.3 MB", Fmt.bytes(524_288_000))
        } finally { com.localpocket.core.CoreText.decimalSeparator = '.' }
    }

    @Test fun macShortcutsBecomeWindows() {
        // Case: Mac help texts with ⌘, ⇧⌘ and ⌘↩.
        // Expected: Ctrl+O, Ctrl+Shift+N, Ctrl+Shift+C, Ctrl+Enter; text without symbols unchanged.
        assertEquals("Choose files to save (Ctrl+O). You can also drop files on the window.", t("Choose files to save (⌘O). You can also drop files on the window."))
        assertEquals("Create a collection (Ctrl+Shift+N)", t("Create a collection (⇧⌘N)"))
        assertEquals("Copy (Ctrl+Shift+C)", t("Copy (⇧⌘C)"))
        assertEquals("Ctrl+Enter to save", t("⌘↩ to save"))
        assertEquals("Copy", t("Copy"))
    }

    @Test fun thisMacBecomesThisPc() {
        // Case: strings that name this device, in English, German, Polish, Russian, Japanese, Chinese, Turkish.
        // Expected: "Mac" → the language's PC word (inflected in Polish/Turkish); MacBook-like words untouched; other keys untouched.
        assertEquals("Only on this PC", WinText.pcWording("Only on this Mac", "Only on this Mac", "en"))
        assertEquals("Nur auf diesem PC", WinText.pcWording("Only on this Mac", "Nur auf diesem Mac", "de"))
        assertEquals("Tylko na tym komputerze", WinText.pcWording("Only on this Mac", "Tylko na tym Macu", "pl"))
        assertEquals("Только на этом ПК", WinText.pcWording("Only on this Mac", "Только на этом Mac", "ru"))
        assertEquals("このPCのみ", WinText.pcWording("Only on this Mac", "このMacのみ", "ja"))
        assertEquals("仅在这台电脑上", WinText.pcWording("Only on this Mac", "仅在这台 Mac 上", "zh-Hans"))
        // Chinese: no spaces around 电脑/電腦 next to Chinese text or punctuation; kept next to Latin words and %@.
        assertEquals("要停止同步此電腦嗎？", WinText.pcWording("Stop syncing this Mac?", "要停止同步此 Mac 嗎？", "zh-Hant"))
        assertEquals("通过 Wi-Fi 同步你的电脑和 iPhone", WinText.pcWording("Sync your Mac and iPhone over your Wi-Fi", "通过 Wi-Fi 同步你的 Mac 和 iPhone", "zh-Hans"))
        assertEquals("你的收藏，电脑和 iPhone 上都有", WinText.pcWording("Your favorites on your Mac and iPhone", "你的收藏，Mac 和 iPhone 上都有", "zh-Hans"))
        assertEquals("**这台电脑已被移出群组**。", WinText.pcWording("**This Mac was removed from its group.** Favorites saved here stay on this Mac.", "**这台 Mac 已被移出群组**。", "zh-Hans"))
        assertEquals("这台电脑的地址：%@", WinText.pcWording("This Mac's address: %@", "这台 Mac 的地址：%@", "zh-Hans"))
        assertEquals("Yalnızca bu PC'de", WinText.pcWording("Only on this Mac", "Yalnızca bu Mac'te", "tr"))
        assertEquals("Up to date with your Mac", WinText.pcWording("Up to date with your %@", "Up to date with your Mac", "en"))
        assertEquals("This PC", t("This Mac"))
        assertEquals("It leaves your PC and your iPhone. You can restore it from Recently deleted for 30 days.",
            f("It leaves your Mac and your %@. You can restore it from Recently deleted for 30 days.", "iPhone"))
    }

    @Test fun languagesFromLocale() {
        // Case: Windows display languages.
        // Expected: zh-TW/zh-Hant → zh-Hant, zh-CN → zh-Hans, pt-PT → pt-BR, in (old Indonesian) → id, unknown → en.
        assertEquals("zh-Hant", WinText.language(Locale.forLanguageTag("zh-TW")))
        assertEquals("zh-Hant", WinText.language(Locale.forLanguageTag("zh-Hant-SG")))
        assertEquals("zh-Hans", WinText.language(Locale.forLanguageTag("zh-CN")))
        assertEquals("pt-BR", WinText.language(Locale.forLanguageTag("pt-PT")))
        assertEquals("de", WinText.language(Locale.GERMANY))
        assertEquals("en", WinText.language(Locale.forLanguageTag("sv-SE")))
    }

    @Test fun windowsCatalogIsTranslatedEverywhere() {
        // Case: every Windows-only string in resources/strings/Windows.xcstrings.
        // Expected: all 21 app languages present for every key, placeholders kept in every translation.
        val json = WinText::class.java.getResourceAsStream("/strings/Windows.xcstrings")!!.readBytes().toString(Charsets.UTF_8)
        val langs = setOf("ar", "de", "es", "fr", "hi", "id", "it", "ja", "ko", "ms", "nl", "pl", "pt-BR", "ru", "th", "tr", "uk", "vi", "zh-Hans", "zh-Hant", "en")
        val byKey = XcStrings.languages(json)
        assertTrue(byKey.isNotEmpty())
        for ((key, have) in byKey) {
            assertEquals(langs, have, key)
            val placeholders = Regex("%(\\d\\$)?(lld|@|d)").findAll(key).count()
            for (l in langs) {
                val v = XcStrings.parse(json, l)[key]!!
                assertEquals(placeholders, Regex("%(\\d\\$)?(lld|@|d)").findAll(v).count(), "$key [$l] $v")
            }
        }
    }

    @Test fun windowsOnlyStringsTranslate() {
        // Case: a Windows-only string in German and Japanese through the installed translator.
        // Expected: the catalog's translation, not the English source.
        WinText.installAdapters("de")
        assertEquals(XcStrings.parse(WinText::class.java.getResourceAsStream("/strings/Windows.xcstrings")!!.readBytes().toString(Charsets.UTF_8), "de")["Show in File Explorer"], t("Show in File Explorer"))
        assertTrue(t("Show in File Explorer") != "Show in File Explorer")
        WinText.installAdapters("ja")
        assertTrue(t("Save as…") != "Save as…")
    }

    @Test fun xcstringsParser() {
        // Case: a small catalog with escapes and a missing translation.
        // Expected: escapes decoded; a missing language falls back to the source.
        val json = """{"sourceLanguage":"en","strings":{"A \"q\"\n":{"localizations":{"de":{"stringUnit":{"state":"translated","value":"B ä"}}}}},"version":"1.0"}"""
        assertEquals("B ä", XcStrings.parse(json, "de")["A \"q\"\n"])
        assertEquals("A \"q\"\n", XcStrings.parse(json, "fr")["A \"q\"\n"])
    }

    // MARK: Discovery

    @Test fun txtToEndpoint() {
        // Case: a Mac's TXT record with mixed-case keys, a trailing-dot host, control characters in the name.
        // Expected: kind MAC, cleaned name, code/tag/invites/shared tag mapped, host without the dot, instance name kept.
        val e = DiscoveryTxt.endpoint("Wens-MacBook.local.", 52011, mapOf("K" to "mac", "n" to "Wen's\u0007 Mac ", "c" to "4821", "g" to "ab12", "i" to "1", "s" to "cd"), "inst-1")
        assertEquals(PeerEndpoint("Wens-MacBook.local", 52011, "Wen's Mac", DeviceKind.MAC, "4821", "ab12", "inst-1", true, "cd"), e)
    }

    @Test fun txtDefaultsAndAliases() {
        // Case: long-form keys, an unknown kind, no name.
        // Expected: aliases read; unknown kind → OTHER with name "Device"; windows kind default "Windows PC".
        val a = DiscoveryTxt.endpoint("10.0.0.2", 1, mapOf("kind" to "android", "name" to "Pixel", "code" to "77"))
        assertEquals(DeviceKind.ANDROID, a.kind); assertEquals("Pixel", a.name); assertEquals("77", a.shortCode)
        assertEquals("Device", DiscoveryTxt.endpoint("h", 1, mapOf("k" to "toaster")).name)
        assertEquals("Windows PC", DiscoveryTxt.endpoint("h", 1, mapOf("k" to "windows")).name)
        assertFalse(DiscoveryTxt.endpoint("h", 1, mapOf("i" to "0")).acceptsInvites)
        // TXT j=1: takes "Ask to join" requests.
        assertTrue(DiscoveryTxt.endpoint("h", 1, mapOf("j" to "1")).acceptsJoinRequests)
        assertFalse(DiscoveryTxt.endpoint("h", 1, mapOf("j" to "x")).acceptsJoinRequests)
        assertFalse(DiscoveryTxt.endpoint("h", 1, emptyMap()).acceptsJoinRequests)
    }

    @Test fun lanAdapterNames() {
        // Case: Windows adapter names.
        // Expected: Wi-Fi and Ethernet are LAN; Hyper-V, WSL, VPN, Bluetooth are not.
        assertTrue(InterfaceNetworkWatcher.isLan("wlan0", "Intel(R) Wi-Fi 6 AX201"))
        assertTrue(InterfaceNetworkWatcher.isLan("eth0", "Realtek PCIe GbE Family Controller"))
        assertFalse(InterfaceNetworkWatcher.isLan("eth3", "Hyper-V Virtual Ethernet Adapter"))
        assertFalse(InterfaceNetworkWatcher.isLan("eth4", "vEthernet (WSL)"))
        assertFalse(InterfaceNetworkWatcher.isLan("net7", "WireGuard Tunnel"))
        assertFalse(InterfaceNetworkWatcher.isLan("net9", "Bluetooth Device (Personal Area Network)"))
    }

    @Test fun coordinatorFollowsNetworkAndFiltersSelf() = runBlocking {
        // Case: the network comes up, the browser reports our own service and a peer, then the network goes away.
        // Expected: advertising while allowed (core's discoveryInfo), peers minus our own instance, everything stopped and peers cleared when not allowed.
        val core = FakeCore("PC", DeviceKind.WINDOWS)
        val net = FixedNetworkWatcher(false)
        val adv = NoAdvertiser()
        val browser = NoBrowser()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val c = SyncCoordinator(core, net, adv, browser, scope)
        c.start()
        delay(100)
        assertFalse(browser.running)
        net.set(true)
        delay(200)
        assertTrue(browser.running)
        val own = adv.history.lastOrNull()
        assertTrue(own != null, "advertised")
        val peer = DiscoveryTxt.endpoint("10.0.0.5", 4000, mapOf("k" to "iphone", "n" to "iPhone"), "peer")
        browser.emit(listOf(DiscoveredService(own!!.instanceName, DiscoveryTxt.endpoint("10.0.0.9", own.port, own.txt, own.instanceName)), DiscoveredService("peer", peer)))
        delay(100)
        assertEquals(listOf(peer), c.discovered.value)
        net.set(false)
        delay(200)
        assertFalse(browser.running)
        assertNull(adv.history.last())
        assertEquals(emptyList(), c.discovered.value)
        c.shutdown()
    }

    // MARK: Models

    @Test fun isMineAndRemovablePeople() {
        // Case: my devices (with and without a person id) and a teammate's device; person groups.
        // Expected: only my devices are "mine"; a teammate person with devices can be removed, I can't.
        val me = DeviceInfo("1", "PC", DeviceKind.WINDOWS, true, true, "", null, personId = "p1")
        val laptop = DeviceInfo("2", "Laptop", DeviceKind.WINDOWS, false, true, "", null)
        val anna = DeviceInfo("3", "Anna's iPhone", DeviceKind.IPHONE, false, true, "", null, personId = "p2", personName = "Anna")
        val g = GroupState(true, listOf(me, laptop, anna), false, false, myPersonId = "p1")
        assertTrue(DevicesModel.isMine(me, g)); assertTrue(DevicesModel.isMine(laptop, g)); assertFalse(DevicesModel.isMine(anna, g))
        val people = g.people
        assertEquals(listOf(true, false), people.map { DevicesModel.canRemove(it) }.reversed())
        assertEquals("Anna", DevicesModel.personTitle(people.single { !it.isMe }))
    }

    @Test fun addresses() {
        // Case: typed addresses.
        // Expected: host:port parsed (IPv4, name, [IPv6]); missing/zero/huge port, spaces, two colons rejected.
        assertEquals(LocalAddress.HostPort("192.168.1.20", 52011), LocalAddress.parse(" 192.168.1.20:52011 "))
        assertEquals(LocalAddress.HostPort("ann-pc.local", 1), LocalAddress.parse("ann-pc.local:1"))
        assertEquals(LocalAddress.HostPort("fe80::1", 80), LocalAddress.parse("[fe80::1]:80"))
        for (bad in listOf("192.168.1.20", "x:0", "x:70000", "a b:1", "fe80::1:80", "")) assertNull(LocalAddress.parse(bad), bad)
    }

    @Test fun inviteCountdownAndWarnings() {
        // Case: leaving warnings for "mine" and shared invitations.
        // Expected: mine names my other devices, which come along; not-in-shared gives no shared warning; mine in a
        // shared group also names the other people's devices there (that group is left).
        val me = DeviceInfo("1", "PC", DeviceKind.WINDOWS, true, true, "", null, personId = "p1")
        val phone = DeviceInfo("2", "Ann's iPhone", DeviceKind.IPHONE, false, true, "", null, personId = "p1")
        val g = GroupState(true, listOf(me, phone), false, false, myPersonId = "p1")
        assertEquals("Your other devices come along: Ann's iPhone. All your devices stay linked.", DevicesModel.leaveWarning(g, mine = true))
        val bo = DeviceInfo("3", "Bo's Mac", DeviceKind.MAC, false, true, "", null, personId = "p2")
        val gs = GroupState(true, listOf(me, phone, bo), false, false, myPersonId = "p1", inShared = true)
        assertEquals("Your other devices come along: Ann's iPhone. All your devices stay linked. You leave your current shared group and stop syncing with Bo's Mac. Your own devices stay linked.", DevicesModel.leaveWarning(gs, mine = true))
        assertEquals("You leave your current shared group and stop syncing with Bo's Mac. Your own devices stay linked.", DevicesModel.leaveWarning(gs, mine = false))
        assertNull(DevicesModel.leaveWarning(g, mine = false))
        assertEquals("a, b & c", DevicesModel.joinNames(listOf("a", "b", "c")))
    }

    @Test fun rowDetailAvoidsRepeatingTheTitle() {
        // Case: text rows whose subtitle starts with the title, equals it, or differs.
        // Expected: "…rest", the kind word, or the subtitle; files keep their subtitle.
        fun s(title: String, sub: String, k: FavoriteKind = FavoriteKind.TEXT) = FavoriteSummary("i", k, title, sub, null, false, DeliveryState.SYNCED, AssetLocalState.NONE, null, null, 0)
        assertEquals("…Password: sunflower42", Fmt.rowDetail(s("Network: Garden-5G", "Network: Garden-5G · Password: sunflower42")))
        assertEquals("Text", Fmt.rowDetail(s("School pickup", "School pickup")))
        assertEquals("Tuesdays 15:30", Fmt.rowDetail(s("School pickup", "Tuesdays 15:30")))
        assertEquals("PDF · 240 KB", Fmt.rowDetail(s("Tickets.pdf", "PDF · 240 KB", FavoriteKind.FILE)))
    }

    @Test fun badgesOnlyWhenNotNormal() {
        // Case: synced, only-here with and without other devices, remote file, sending.
        // Expected: no badge for synced; "only here" only when there are other devices; remote and sending always.
        fun s(d: DeliveryState, l: AssetLocalState = AssetLocalState.LOCAL) = FavoriteSummary("i", FavoriteKind.FILE, "t", "s", null, false, d, l, 1, null, 0)
        assertFalse(showsBadge(s(DeliveryState.SYNCED), true))
        assertTrue(showsBadge(s(DeliveryState.ONLY_HERE), true))
        assertFalse(showsBadge(s(DeliveryState.ONLY_HERE), false))
        assertTrue(showsBadge(s(DeliveryState.SYNCED, AssetLocalState.REMOTE), false))
        assertTrue(showsBadge(s(DeliveryState.SENDING), false))
    }

    @Test fun listSelectionClicks() {
        // Case: plain click, Ctrl+click toggling, Shift+click range (both directions).
        // Expected: single; add then remove; contiguous range between anchor and click.
        val ids = listOf("a", "b", "c", "d", "e")
        assertEquals(setOf("c"), clickSelection(setOf("a", "b"), ids, "c", false, false, "a"))
        assertEquals(setOf("a", "c"), clickSelection(setOf("a"), ids, "c", true, false, "a"))
        assertEquals(setOf("c"), clickSelection(setOf("a", "c"), ids, "a", true, false, "a"))
        assertEquals(setOf("b", "c", "d"), clickSelection(setOf("b"), ids, "d", false, true, "b"))
        assertEquals(setOf("b", "c", "d"), clickSelection(setOf("d"), ids, "b", false, true, "d"))
    }

    @Test fun quickPanelKeysAndPlacement() {
        // Case: keys in the quick panel; placement near the pointer in the middle, at the bottom and at the right edge of a 1920×1040 work area.
        // Expected: arrows/Enter/Esc/Ctrl+N/Ctrl+P mapped, other keys not; panel below the pointer, above it near the bottom, clamped inside.
        assertEquals(QuickPanelModel.Key.DOWN, quickKey(androidx.compose.ui.input.key.Key.DirectionDown, false))
        assertEquals(QuickPanelModel.Key.UP, quickKey(androidx.compose.ui.input.key.Key.P, true))
        assertEquals(QuickPanelModel.Key.DOWN, quickKey(androidx.compose.ui.input.key.Key.N, true))
        assertEquals(QuickPanelModel.Key.ENTER, quickKey(androidx.compose.ui.input.key.Key.Enter, false))
        assertEquals(QuickPanelModel.Key.ESCAPE, quickKey(androidx.compose.ui.input.key.Key.Escape, false))
        assertNull(quickKey(androidx.compose.ui.input.key.Key.N, false))
        assertEquals(680 to 314, quickPanelOrigin(960, 300, 0, 0, 1920, 1040))
        assertEquals(680 to 546, quickPanelOrigin(960, 1000, 0, 0, 1920, 1040))
        assertEquals(1352 to 314, quickPanelOrigin(1910, 300, 0, 0, 1920, 1040))
    }

    @Test fun quickPanelModelNavigation() = runBlocking {
        // Case: open the panel on a seeded library, move down twice, up once, Enter; then search with no match; Esc.
        // Expected: index 1 picked; empty results keep Enter a no-op; Esc closes.
        val core = FakeCore("PC", DeviceKind.WINDOWS)
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val q = QuickPanelModel(core, scope)
        q.prepare(); delay(150)
        assertEquals(6, q.results.size)
        q.handle(QuickPanelModel.Key.DOWN); q.handle(QuickPanelModel.Key.DOWN); q.handle(QuickPanelModel.Key.UP)
        assertEquals(QuickPanelModel.Outcome.Pick(q.results[1]), q.handle(QuickPanelModel.Key.ENTER))
        q.updateQuery("zzzz-nothing"); delay(200)
        assertEquals(0, q.results.size)
        assertEquals(QuickPanelModel.Outcome.None, q.handle(QuickPanelModel.Key.ENTER))
        assertEquals(QuickPanelModel.Outcome.Close, q.handle(QuickPanelModel.Key.ESCAPE))
    }

    @Test fun syncStatusWords() = runBlocking {
        // Case: no group; then a group with one iPhone nearby; then the same iPhone away with 3 pending changes.
        // Expected: "Sync not set up"; "<name> nearby" (good) and saved toast naming the iPhone; "<name> away" and "3 changes waiting for your iPhone".
        val alone = SyncStatusModel(FakeCore("PC", DeviceKind.WINDOWS, hasGroup = false))
        alone.refresh()
        assertEquals("Sync not set up" to SyncStatusModel.Tone.QUIET, alone.pill)
        val core = FakeCore("PC", DeviceKind.WINDOWS)
        val phone = FakeCore("Ann's iPhone", DeviceKind.IPHONE)
        FakeCore.link(core, phone)
        val st = SyncStatusModel(core)
        st.refresh()
        assertEquals("Ann's iPhone nearby" to SyncStatusModel.Tone.GOOD, st.pill)
        assertEquals("Saved. On its way to your iPhone.", st.savedMessage)
        assertEquals("Delete on all devices", st.deleteButtonTitle)
        core.setNetworkAllowed(false)
        core.createText(null, "a", FavoriteKind.TEXT, null); core.createText(null, "b", FavoriteKind.TEXT, null); core.createText(null, "c", FavoriteKind.TEXT, null)
        st.refresh()
        assertEquals(SyncStatusModel.Tone.WARN, st.pill.second)
    }
}
