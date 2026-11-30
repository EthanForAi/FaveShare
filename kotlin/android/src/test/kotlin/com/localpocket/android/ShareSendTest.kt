package com.localpocket.android

import android.content.ClipboardManager
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.ComposeContentTestRule
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.test.core.app.ApplicationProvider
import com.localpocket.android.l10n.Tr
import com.localpocket.android.model.AppModel
import com.localpocket.android.platform.*
import com.localpocket.android.ui.SettingsScreen
import com.localpocket.core.*
import com.localpocket.shared.fake.FakeCore
import com.localpocket.shared.state.SentItems
import com.localpocket.shared.state.SubscriptionState
import com.localpocket.shared.theme.FaveTheme
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File
import java.nio.file.Files
import java.util.Locale

/**
 * "Send to …" on Android (protocol-send §8): the share card's Send to section, every message, the
 * no subscription gate (Android is free), progress, the network rule for a fresh process, and receiving while open.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ShareSendTest {
    @get:Rule val rule = createComposeRule()

    private val tmp: File = Files.createTempDirectory("share-send").toFile()

    class Card(val phone: FakeCore, val pc: FakeCore, val model: AppModel, val copies: MutableList<String>, var closed: Boolean = false, var prepared: Int = 0)

    /** Ann's Pixel (this phone) linked with Ann's PC; the share card for [items]. Stream items get a temp copy. */
    private fun ComposeContentTestRule.card(
        items: List<SharedItem>,
        sub: SubscriptionState = SubscriptionState(true),
        linked: Boolean = true,
        copyIn: ((SharedItem) -> String?)? = null,
        setup: (FakeCore, FakeCore) -> Unit = { _, _ -> },
    ): Card {
        Tr.install(Locale.ENGLISH)
        val phone = FakeCore("Ann's Pixel", DeviceKind.ANDROID, seed = false, hasGroup = linked)
        val pc = FakeCore("Ann's PC", DeviceKind.WINDOWS, seed = false)
        if (linked) FakeCore.link(phone, pc)
        setup(phone, pc)
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
        val model = AppModel(phone, scope, FakeSync(true), sub, toastMs = 60_000)
        val copies = ArrayList<String>()
        val copy: suspend (SharedItem) -> String? = { it ->
            if (copyIn != null) copyIn(it) else {
                val d = File(tmp, "import-${copies.size}").apply { mkdirs() }
                File(d, it.name ?: "Shared file").apply { writeBytes(ByteArray(2000) { 3 }) }.path
            }?.also { p -> copies.add(p) }
        }
        val card = Card(phone, pc, model, copies)
        val sender = ShareSender(phone, copy) { card.prepared++ }
        setContent { FaveTheme { ShareCard(model, items, ShareSaver(phone, copy), sender) { card.closed = true } } }
        waitForIdle()
        return card
    }

    private fun ComposeContentTestRule.waitText(text: String) = waitUntil(5000) { onAllNodesWithText(text).fetchSemanticsNodes().isNotEmpty() }
    private fun ComposeContentTestRule.waitTag(tag: String) = waitUntil(5000) { onAllNodesWithTag(tag, useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty() }
    private fun ComposeContentTestRule.errorText(id: String): String =
        onNodeWithTag("share.error.$id", useUnmergedTree = true).fetchSemanticsNode().config[androidx.compose.ui.semantics.SemanticsProperties.Text].joinToString { it.text }

    private val note = listOf(SharedItem(text = "Dinner at 7"))
    private val photo = listOf(SharedItem(uri = android.net.Uri.parse("content://x/1"), name = "Beach.jpg", mime = "image/jpeg"))

    // MARK: The section

    @Test fun sectionListsMyComputerWithNearbyAndTheFootnotes() {
        // Case: share a note; the phone's only other device is Ann's PC (online); a teammate Cy has a Mac.
        // Expected: "Send to" with one row "Ann's PC" and "Nearby" under it; no row for Cy's Mac; both footnotes shown.
        val c = rule.card(note, setup = { phone, _ -> phone.addTeammate("Cy", "Cy's Mac" to DeviceKind.MAC) })
        rule.waitTag("share.target.${c.pc.deviceId}")
        rule.onNodeWithText("Send to").assertExists()
        rule.onNodeWithText("Ann's PC").assertExists()
        rule.onNodeWithTag("share.nearby.${c.pc.deviceId}", useUnmergedTree = true).assertExists()
        rule.onNodeWithText("Nearby").assertExists()
        assertTrue(rule.onAllNodesWithText("Cy's Mac").fetchSemanticsNodes().isEmpty())
        rule.onNodeWithText("Sends straight to that device. It lands in History there.").assertExists()
        rule.onNodeWithText("It syncs to your other devices the next time FaveShare is open on Wi-Fi.").assertExists()
        rule.onNodeWithTag("share.save").assertExists()
    }

    @Test fun offlineTargetHasNoNearby() {
        // Case: Ann's PC is off the network.
        // Expected: the row is listed without "Nearby".
        val c = rule.card(note, setup = { _, pc -> runBlocking { pc.setNetworkAllowed(false) } })
        rule.waitTag("share.target.${c.pc.deviceId}")
        assertTrue(rule.onAllNodesWithTag("share.nearby.${c.pc.deviceId}", useUnmergedTree = true).fetchSemanticsNodes().isEmpty())
    }

    @Test fun sectionHiddenWithoutOtherDevices() {
        // Case: a phone with no group (no other device of mine).
        // Expected: no "Send to" section and no send footnote; Save is still there.
        rule.card(note, linked = false)
        rule.waitForIdle()
        assertTrue(rule.onAllNodesWithTag("share.sendTo").fetchSemanticsNodes().isEmpty())
        assertTrue(rule.onAllNodesWithText("Sends straight to that device. It lands in History there.").fetchSemanticsNodes().isEmpty())
        rule.onNodeWithTag("share.save").assertExists()
    }

    // MARK: Sending

    @Test fun sendingANoteArrivesAndTheCardCloses() {
        // Case: tap Ann's PC with a note on the card.
        // Expected: the network is prepared once; "Sent to Ann's PC" with the check mark; the card closes after 0.9 s;
        // the PC's History has the note as sent from Ann's Pixel; nothing was saved to Favorites on the phone.
        val c = rule.card(note)
        rule.waitTag("share.target.${c.pc.deviceId}")
        rule.onNodeWithTag("share.target.${c.pc.deviceId}").tap()
        rule.waitText("Sent to Ann's PC")
        assertEquals(1, c.prepared)
        rule.waitUntil(3000) { c.closed }
        val h = runBlocking { c.pc.history("") }
        assertEquals(listOf("Dinner at 7"), h.map { it.text })
        assertTrue(h.single().sent)
        assertEquals("Ann's Pixel", h.single().fromDevice)
        assertEquals(emptyList<FavoriteSummary>(), runBlocking { c.phone.favorites(FavoriteQuery()) })
    }

    @Test fun aLinkTravelsAsALink() {
        // Case: share "Look https://example.com/x" (a link with words around it).
        // Expected: the PC receives a LINK whose text is just the URL.
        val c = rule.card(SharedItem.fromText("Look https://example.com/x", null))
        rule.waitTag("share.target.${c.pc.deviceId}")
        rule.onNodeWithTag("share.target.${c.pc.deviceId}").tap()
        rule.waitText("Sent to Ann's PC")
        val clip = runBlocking { c.pc.history("") }.single()
        assertEquals(FavoriteKind.LINK, clip.kind)
        assertEquals("https://example.com/x", clip.text)
    }

    @Test fun aPhotoIsCopiedInSentAndTheCopyRemoved() {
        // Case: share a photo stream "Beach.jpg".
        // Expected: it arrives on the PC as IMAGE "Beach.jpg" (2000 bytes); the inbox copy's folder is deleted afterwards.
        val c = rule.card(photo)
        rule.waitTag("share.target.${c.pc.deviceId}")
        rule.onNodeWithTag("share.target.${c.pc.deviceId}").tap()
        rule.waitText("Sent to Ann's PC")
        val clip = runBlocking { c.pc.history("") }.single()
        assertEquals(FavoriteKind.IMAGE, clip.kind)
        assertEquals("Beach.jpg", clip.text)
        assertEquals(2000L, clip.byteSize)
        assertEquals(1, c.copies.size)
        assertFalse(File(c.copies[0]).parentFile!!.exists())
    }

    @Test fun progressBarWhileSendingAFile() {
        // Case: a photo send that reports 50 of 100 bytes and then waits.
        // Expected: "Sending to Ann's PC…" with the determinate bar at 0.5; Save is disabled; after it finishes, "Sent to Ann's PC".
        val gate = CompletableDeferred<Unit>()
        val c = rule.card(photo, setup = { phone, _ ->
            phone.sendHook = { _, items, p -> p?.invoke(50, 100); gate.await(); SendOutcome.Sent(items.size, 0) }
        })
        rule.waitTag("share.target.${c.pc.deviceId}")
        rule.onNodeWithTag("share.target.${c.pc.deviceId}").tap()
        rule.waitText("Sending to Ann's PC…")
        rule.waitTag("share.progress")
        rule.onNode(hasProgressBarRangeInfo(androidx.compose.ui.semantics.ProgressBarRangeInfo(0.5f, 0f..1f)), useUnmergedTree = true).assertExists()
        rule.onNodeWithTag("share.save").assertIsNotEnabled()
        gate.complete(Unit)
        rule.waitText("Sent to Ann's PC")
    }

    @Test fun textOnlySendsShowAnIndeterminateBar() {
        // Case: a note send that waits without progress.
        // Expected: "Sending to Ann's PC…" with the indeterminate bar (no determinate one).
        val gate = CompletableDeferred<Unit>()
        val c = rule.card(note, setup = { phone, _ -> phone.sendHook = { _, items, _ -> gate.await(); SendOutcome.Sent(items.size, 0) } })
        rule.waitTag("share.target.${c.pc.deviceId}")
        rule.onNodeWithTag("share.target.${c.pc.deviceId}").tap()
        rule.waitTag("share.progress.indeterminate")
        assertTrue(rule.onAllNodesWithTag("share.progress", useUnmergedTree = true).fetchSemanticsNodes().isEmpty())
        gate.complete(Unit)
        rule.waitText("Sent to Ann's PC")
    }

    // MARK: Every §8 message

    private fun messageFor(result: suspend () -> SendOutcome, items: List<SharedItem> = note): String {
        val c = rule.card(items, setup = { phone, _ -> phone.sendHook = { _, _, _ -> result() } })
        rule.waitTag("share.target.${c.pc.deviceId}")
        rule.onNodeWithTag("share.target.${c.pc.deviceId}").tap()
        rule.waitTag("share.error.${c.pc.deviceId}")
        assertFalse(c.closed)
        return rule.errorText(c.pc.deviceId)
    }

    @Test fun refusalHistoryOff() {
        // Case: the PC answers HistoryOff. Expected: "Turn on History on Ann's PC to send things there."
        assertEquals("Turn on History on Ann's PC to send things there.", messageFor({ SendOutcome.Refused(SendRefusal.HISTORY_OFF) }))
    }

    @Test fun refusalNoSpace() {
        // Case: the PC answers NoSpace with 5 000 000 bytes needed.
        // Expected: "Ann's PC needs <5 MB formatted like the app's other sizes> more free space."
        assertEquals("Ann's PC needs ${CoreText.bytes(5_000_000)} more free space.", messageFor({ SendOutcome.Refused(SendRefusal.NO_SPACE, 5_000_000) }))
    }

    @Test fun refusalNotYourDevice() {
        // Case: NotYourDevice. Expected: "Ann's PC isn't one of your devices any more."
        assertEquals("Ann's PC isn't one of your devices any more.", messageFor({ SendOutcome.Refused(SendRefusal.NOT_YOUR_DEVICE) }))
    }

    @Test fun refusalBusy() {
        // Case: Busy. Expected: "Ann's PC is busy. Try again in a moment."
        assertEquals("Ann's PC is busy. Try again in a moment.", messageFor({ SendOutcome.Refused(SendRefusal.BUSY) }))
    }

    @Test fun refusalNeedsUpdate() {
        // Case: NeedsUpdate. Expected: "Update FaveShare on Ann's PC to send things there."
        assertEquals("Update FaveShare on Ann's PC to send things there.", messageFor({ SendOutcome.Refused(SendRefusal.NEEDS_UPDATE) }))
    }

    @Test fun partlySent() {
        // Case: Sent(stored 2, failed 1) for three items.
        // Expected: "Sent 2 of 3 to Ann's PC. Send the others again." and the card stays open.
        val three = listOf(SharedItem(text = "a"), SharedItem(text = "b"), SharedItem(text = "c"))
        assertEquals("Sent 2 of 3 to Ann's PC. Send the others again.", messageFor({ SendOutcome.Sent(2, 1) }, three))
    }

    @Test fun unreachableAndTimedOut() {
        // Case: the send throws NotFound (not reachable), then (separately) a timeout error.
        // Expected: both: "Couldn't reach Ann's PC. Check that it's on, FaveShare is open there, and you're on the same Wi-Fi."
        val words = "Couldn't reach Ann's PC. Check that it's on, FaveShare is open there, and you're on the same Wi-Fi."
        assertEquals(words, messageFor({ throw CoreError.NotFound() }))
    }

    @Test fun timedOutIsUnreachableToo() {
        // Case: the send throws Other("The other device didn't answer in time."). Expected: the "Couldn't reach" words.
        assertEquals("Couldn't reach Ann's PC. Check that it's on, FaveShare is open there, and you're on the same Wi-Fi.",
            messageFor({ throw CoreError.Other("The other device didn't answer in time. Try again.") }))
    }

    @Test fun fileGone() {
        // Case: the core throws SourceMissing for a photo.
        // Expected: "Couldn't read one of the items. Try sharing it again."
        assertEquals("Couldn't read one of the items. Try sharing it again.", messageFor({ throw CoreError.SourceMissing() }, photo))
    }

    @Test fun streamThatCannotBeRead() {
        // Case: the photo stream can't be copied in (copyIn returns null).
        // Expected: "Couldn't read one of the items. Try sharing it again."; nothing was sent.
        val c = rule.card(photo, copyIn = { null })
        rule.waitTag("share.target.${c.pc.deviceId}")
        rule.onNodeWithTag("share.target.${c.pc.deviceId}").tap()
        rule.waitTag("share.error.${c.pc.deviceId}")
        assertEquals("Couldn't read one of the items. Try sharing it again.", rule.errorText(c.pc.deviceId))
        assertEquals(0, c.phone.sentLog.size)
    }

    @Test fun networkNotAllowedSaysCouldntReachAndTheRowCanBeTappedAgain() {
        // Case: the phone is on mobile data only (the core refuses the network); then Wi-Fi is back and the row is tapped again.
        // Expected: first the "Couldn't reach" words under the row; the second tap sends: "Sent to Ann's PC".
        val c = rule.card(note, setup = { phone, _ -> runBlocking { phone.setNetworkAllowed(false) } })
        rule.waitTag("share.target.${c.pc.deviceId}")
        rule.onNodeWithTag("share.target.${c.pc.deviceId}").tap()
        rule.waitTag("share.error.${c.pc.deviceId}")
        assertEquals("Couldn't reach Ann's PC. Check that it's on, FaveShare is open there, and you're on the same Wi-Fi.", rule.errorText(c.pc.deviceId))
        runBlocking { c.phone.setNetworkAllowed(true) }
        rule.onNodeWithTag("share.target.${c.pc.deviceId}").tap()
        rule.waitText("Sent to Ann's PC")
        assertEquals(1, runBlocking { c.pc.history("") }.size)
    }

    @Test fun historyOffOnTheRealFakeReceiver() {
        // Case: the PC turned History off (no hook: the fake's own receiver answers).
        // Expected: "Turn on History on Ann's PC to send things there."; the PC's History stays empty.
        val c = rule.card(note, setup = { _, pc -> runBlocking { pc.updateSettings(pc.settings().copy(historyEnabled = false)) } })
        rule.waitTag("share.target.${c.pc.deviceId}")
        rule.onNodeWithTag("share.target.${c.pc.deviceId}").tap()
        rule.waitTag("share.error.${c.pc.deviceId}")
        assertEquals("Turn on History on Ann's PC to send things there.", rule.errorText(c.pc.deviceId))
        assertEquals(emptyList<HistoryClip>(), runBlocking { c.pc.history("") })
    }

    @Test fun freeAndroidSendsWithoutASubscriptionGate() {
        // Case: the Android app's own subscription (freeSubscription(), Android is free); tap Ann's PC with a note.
        // Expected: no "Sending needs a FaveShare subscription" text; the network is prepared once; "Sent to Ann's PC";
        // the PC's History has exactly the note.
        val c = rule.card(note, sub = freeSubscription())
        rule.waitTag("share.target.${c.pc.deviceId}")
        rule.onNodeWithTag("share.target.${c.pc.deviceId}").tap()
        rule.waitText("Sent to Ann's PC")
        assertEquals(0, rule.onAllNodesWithText("Sending needs a FaveShare subscription", substring = true).fetchSemanticsNodes().size)
        assertEquals(1, c.prepared)
        assertEquals(listOf("Dinner at 7"), runBlocking { c.pc.history("") }.map { it.text })
    }

    @Test fun saveStillWorks() {
        // Case: tap Save to FaveShare with the Send to section present.
        // Expected: "Saved to FaveShare"; the note is a favorite on the phone; nothing was sent.
        val c = rule.card(note)
        rule.waitTag("share.target.${c.pc.deviceId}")
        rule.onNodeWithTag("share.save").tap()
        rule.waitText("Saved to FaveShare")
        assertEquals(listOf("Dinner at 7"), runBlocking { c.phone.favorites(FavoriteQuery()) }.map { it.title })
        assertEquals(0, c.phone.sentLog.size)
    }

    // MARK: The network rule for a fresh process

    class Monitor(private val now: Boolean?) : NetworkMonitor {
        override fun start(onChange: (Boolean) -> Unit) { onChange(false) } // the first report comes before any callback
        override fun stop() {}
        override fun current(): Boolean? = now
    }
    class Spy : FaveCore by FakeCore("Pixel", DeviceKind.ANDROID) { val network = ArrayList<Boolean>(); override suspend fun setNetworkAllowed(allowed: Boolean) { network.add(allowed) } }
    class NoAdv : ServiceAdvertiser { override fun update(info: DiscoveryInfo?) {} }
    class NoBrowse : ServiceBrowser { override var onResults: ((List<Discovered>) -> Unit)? = null; override fun start(serviceType: String) {}; override fun stop() {} }

    @Test fun prepareForSendTurnsTheNetworkOnInAFreshProcess() = runBlocking {
        // Case: a process the share started: the monitor has only reported "no network" yet; the system says Wi-Fi
        // is up. Then the same with only mobile data (current = false). Android is free: no entitlement argument.
        // Expected: Wi-Fi: prepareForSend returns true and the core hears setNetworkAllowed(true);
        // mobile data: it returns false and the core hears false.
        val core = Spy()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val c = SyncCoordinator(core, scope, Monitor(true), NoAdv(), NoBrowse())
        c.start()
        assertTrue(c.prepareForSend())
        assertEquals(true, core.network.last())
        val core2 = Spy()
        val c2 = SyncCoordinator(core2, scope, Monitor(false), NoAdv(), NoBrowse())
        assertFalse(c2.prepareForSend())
        assertEquals(false, core2.network.last())
    }

    // MARK: Receiving while open

    private fun receiver(write: (suspend (SentItems.Plan) -> Boolean)?): Triple<FakeCore, FakeCore, AppModel> {
        Tr.install(Locale.ENGLISH)
        val me = FakeCore("Ann's Pixel", DeviceKind.ANDROID, seed = false)
        val mac = FakeCore("Ann's Mac", DeviceKind.MAC, seed = false)
        FakeCore.link(me, mac)
        // Unconfined: the event handler's work runs at once (the compose rule's waits do not run Dispatchers.Main posts here).
        val model = AppModel(me, CoroutineScope(SupervisorJob() + Dispatchers.Unconfined), FakeSync(true), SubscriptionState(true), toastMs = 60_000, writeSentToClipboard = write)
        return Triple(me, mac, model)
    }

    /** The Mac sends [items] to me (the fake delivers at once); the event the core emitted, as the app's collector gets it. */
    private fun arrive(me: FakeCore, mac: FakeCore, items: List<SendItem>): CoreEvent.SentItemsArrived {
        assertEquals(SendOutcome.Sent(items.size, 0), runBlocking { mac.sendItems(me.deviceId, items) })
        val ids = runBlocking { me.history("") }.filter { it.sent }.sortedBy { it.copiedAtMs }.map { it.id }
        return CoreEvent.SentItemsArrived(mac.deviceId, "Ann's Mac", ids)
    }

    @Test fun arrivalPutsTheTextOnTheClipboardAndToasts() {
        // Case: the app is open; the Mac sends a note; the setting is on.
        // Expected: the writer gets Text("Dinner at 7"); the toast says "Text from Ann's Mac · copied, ready to paste";
        // History is refreshed (historyVersion went up).
        val plans = ArrayList<SentItems.Plan>()
        val (me, mac, model) = receiver { plans.add(it); true }
        rule.setContent { FaveTheme { androidx.compose.material3.Text(model.toast?.message ?: "") } }
        val v = model.historyVersion
        model.handle(arrive(me, mac, listOf(SendItem(FavoriteKind.TEXT, text = "Dinner at 7"))))
        rule.waitUntil(5000) { model.toast?.message == "Text from Ann's Mac · copied, ready to paste" }
        assertEquals(listOf<SentItems.Plan>(SentItems.Plan.Text("Dinner at 7", false)), plans)
        assertTrue(model.historyVersion > v)
    }

    @Test fun arrivalWithTheSettingOffOnlyToasts() {
        // Case: the setting is off; the Mac sends two notes.
        // Expected: the writer is never called; toast "2 items from Ann's Mac are in History".
        val plans = ArrayList<SentItems.Plan>()
        val (me, mac, model) = receiver { plans.add(it); true }
        runBlocking { me.updateSettings(me.settings().copy(sentToClipboard = false)) }
        rule.setContent { FaveTheme { androidx.compose.material3.Text(model.toast?.message ?: "") } }
        model.handle(arrive(me, mac, listOf(SendItem(FavoriteKind.TEXT, text = "a"), SendItem(FavoriteKind.TEXT, text = "b"))))
        rule.waitUntil(5000) { model.toast?.message == "2 items from Ann's Mac are in History" }
        assertEquals(emptyList<SentItems.Plan>(), plans)
    }

    @Test fun clipboardWriteIsNotRecordedAgainOnOpen() {
        // Case: SentClipboard writes a text plan through the real ClipboardAccess (Robolectric clipboard); then the app
        // checks the clipboard on open (readIfChanged).
        // Expected: the system clipboard holds "Dinner at 7\nhttps://example.com"; readIfChanged returns null (our own write).
        val ctx = ApplicationProvider.getApplicationContext<android.content.Context>()
        val access = ClipboardAccess(ctx)
        assertTrue(SentClipboard.write(ctx, access, SentItems.Plan.Text("Dinner at 7\nhttps://example.com", false)))
        val cm = ctx.getSystemService(ClipboardManager::class.java)
        assertEquals("Dinner at 7\nhttps://example.com", cm.primaryClip!!.getItemAt(0).text.toString())
        assertNull(access.readIfChanged(true))
        assertFalse(SentClipboard.write(ctx, access, SentItems.Plan.Nothing))
    }

    @Test fun historyRowOfASentItemHasNoExpiry() {
        // Case: History meta for a sent 2 000-byte photo and a sent note.
        // Expected: "<time> · From Ann's Mac · <2 KB>" with no "until"; the note: "<time> · From Ann's Mac".
        Tr.install(Locale.ENGLISH)
        val now = 1_000_000_000_000L
        val pic = HistoryClip("a", FavoriteKind.IMAGE, "Beach.jpg", null, now, 2000, "", false, false, false,
            fromDevice = "Ann's Mac", receivedFile = ReceivedFile(true, true, 0), sent = true)
        val meta = com.localpocket.android.ui.historyMeta(pic, now)
        assertEquals(3, meta.split(" · ").size)
        assertTrue(meta, meta.contains("From Ann's Mac") && !meta.contains("until"))
        assertEquals(CoreText.bytes(2000), meta.split(" · ").last())
        val note = pic.copy(kind = FavoriteKind.TEXT, text = "hi", receivedFile = null, byteSize = 2)
        assertEquals(2, com.localpocket.android.ui.historyMeta(note, now).split(" · ").size)
    }

    @Test fun settingsSwitch() {
        // Case: Settings shows the new switch next to "Share with my devices"; turn it off.
        // Expected: "Put items sent from your other devices on the clipboard" is on by default; after a tap the core's
        // sentToClipboard is false.
        Tr.install(Locale.ENGLISH)
        val core = FakeCore("Pixel", DeviceKind.ANDROID, seed = false)
        val model = AppModel(core, CoroutineScope(SupervisorJob() + Dispatchers.Unconfined), FakeSync(true), SubscriptionState(true), toastMs = 60_000)
        rule.setContent { FaveTheme { androidx.compose.runtime.CompositionLocalProvider(com.localpocket.android.ui.LocalPlatform provides FakePlatform()) { SettingsScreen(model) } } }
        rule.onNodeWithTag("settings.sentToClipboard").performScrollTo()
        rule.onNodeWithText("Put items sent from your other devices on the clipboard").assertExists()
        rule.onNodeWithTag("settings.sentToClipboard").assertIsOn()
        rule.onNodeWithTag("settings.sentToClipboard").tap()
        rule.waitUntil(5000) { !runBlocking { core.settings() }.sentToClipboard }
        rule.onNodeWithTag("settings.sentToClipboard").assertIsOff()
    }
}
