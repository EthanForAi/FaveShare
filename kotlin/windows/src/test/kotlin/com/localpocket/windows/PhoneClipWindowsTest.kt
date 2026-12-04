package com.localpocket.windows

import androidx.compose.ui.test.ExperimentalTestApi
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.runComposeUiTest
import com.localpocket.core.*
import com.localpocket.shared.fake.FakeCore
import com.localpocket.windows.platform.ClipFormats
import com.localpocket.windows.platform.ClipWrite
import com.localpocket.windows.platform.ClipboardMonitor
import com.localpocket.windows.platform.FakeSnapshot
import com.localpocket.windows.platform.MemoryClipboard
import com.localpocket.windows.ui.SettingsScreen
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

/**
 * Text copied on my phone → this PC's clipboard (`lp_store::phone_clip`; the core decides, FakeCore
 * answers like it): written on every History change as FaveShare's own write (the watcher never
 * records it, so nothing goes back to the phone), the toast, taken once, a copy made here wins
 * (also one not polled yet), the setting, and Send to unchanged.
 */
class PhoneClipWindowsTest {
    private fun waitFor(what: String, check: () -> Boolean) = runBlocking {
        val end = System.currentTimeMillis() + 5000
        while (!runCatching(check).getOrDefault(false)) {
            if (System.currentTimeMillis() > end) throw AssertionError("timed out: $what")
            delay(20)
        }
    }

    private fun app(): TestApp = TestApp(FakeCore("Ann's PC", DeviceKind.WINDOWS, seed = false)).also { Thread.sleep(150) }

    private fun phoneClip(id: String, kind: FavoriteKind, text: String, at: Long = System.currentTimeMillis(), from: String? = "Ann's Pixel") =
        HistoryClip(id, kind, text, null, at, text.length.toLong(), "", pinned = false, sourceMissing = false, favorited = false, fromDevice = from)

    private fun texts(c: MemoryClipboard) = c.written.map { w -> w.filterIsInstance<ClipWrite.Text>().joinToString { it.text } }

    @Test fun textLandsAsOwnWriteWithToastAndIsNotRecordedAgain() {
        // Case: a text copied on "Ann's Pixel"; History changes; then the watcher polls.
        // Expected: one write exactly [Text("milk and eggs")], marked own write; toast
        // "Text from Ann's Pixel · copied, ready to paste"; the poll records nothing; taken once.
        val app = app()
        app.fake.phoneClipAnswer = phoneClip("p1", FavoriteKind.TEXT, "milk and eggs")
        app.fake.simulateHistoryChanged()
        waitFor("toast") { app.env.toasts.log.contains("Text from Ann's Pixel · copied, ready to paste") }
        assertEquals(listOf(listOf<ClipWrite>(ClipWrite.Text("milk and eggs"))), app.clipboard.written)
        assertTrue(app.clipboard.holdsOwnWrite())
        assertEquals(emptyList(), runBlocking { app.env.clipboard.poll() })
        assertEquals(listOf("p1"), app.fake.phoneClipsTaken)
        assertEquals(0, runBlocking { app.core.history("") }.size)
    }

    @Test fun linkAndCodeLandAsText() {
        // Case: a link, then code. Expected: writes "https://example.com/menu" then "git pull";
        // toasts "Link from Ann's Pixel · …" and "Text from Ann's Pixel · …" (code says Text).
        val app = app()
        app.fake.phoneClipAnswer = phoneClip("l", FavoriteKind.LINK, "https://example.com/menu")
        app.fake.simulateHistoryChanged()
        waitFor("link") { app.env.toasts.log.contains("Link from Ann's Pixel · copied, ready to paste") }
        app.fake.phoneClipAnswer = phoneClip("c", FavoriteKind.CODE, "git pull")
        app.fake.simulateHistoryChanged()
        waitFor("code") { texts(app.clipboard).size == 2 }
        assertEquals(listOf("https://example.com/menu", "git pull"), texts(app.clipboard))
        assertEquals("Text from Ann's Pixel · copied, ready to paste", app.env.toasts.log.last())
    }

    @Test fun takenOnceAndAnImageIsNeverWritten() {
        // Case: applied, then two more History changes; then the core (wrongly) answers an image.
        // Expected: exactly one write; the image is never written.
        val app = app()
        app.fake.phoneClipAnswer = phoneClip("p1", FavoriteKind.TEXT, "once")
        app.fake.simulateHistoryChanged()
        waitFor("written") { app.clipboard.written.size == 1 }
        app.fake.simulateHistoryChanged(); app.fake.simulateHistoryChanged()
        waitFor("asked 3 times") { app.fake.phoneClipAsks.size >= 3 }
        app.fake.phoneClipAnswer = phoneClip("img", FavoriteKind.IMAGE, "Photo.png")
        assertFalse(runBlocking { app.env.applyPhoneClip() })
        assertEquals(1, app.clipboard.written.size)
    }

    @Test fun unknownDeviceNameSaysYourOtherDevice() {
        // Case: no device name. Expected: toast "Text from your other device · copied, ready to paste".
        val app = app()
        app.fake.phoneClipAnswer = phoneClip("p1", FavoriteKind.TEXT, "x", from = null)
        assertTrue(runBlocking { app.env.applyPhoneClip() })
        waitFor("toast") { app.env.toasts.log.contains("Text from your other device · copied, ready to paste") }
    }

    @Test fun watcherStartAndACopyHereNotPolledYetWin() {
        // Case: the watcher starts (slow timer), a phone text copied 5 s before the start arrives.
        // Expected: asked with the start time; nothing written.
        // Case: then a phone text copied after the start, and before the timer polls another app
        // copies "typed here" (after the phone copy); History changes.
        // Expected: checkNow sees the change; nothing written; the clipboard still holds "typed here".
        val app = app()
        val w = app.env.clipboard
        val t0 = System.currentTimeMillis()
        w.start(app.scope)
        val start = w.lastForeignChangeMs
        assertTrue(start >= t0)
        app.fake.phoneClipAnswer = phoneClip("old", FavoriteKind.TEXT, "older", at = t0 - 5_000)
        assertFalse(runBlocking { app.env.applyPhoneClip() })
        assertEquals(start, app.fake.phoneClipAsks.last())
        Thread.sleep(5)
        app.fake.phoneClipAnswer = phoneClip("new", FavoriteKind.TEXT, "newer", at = System.currentTimeMillis())
        Thread.sleep(5)
        app.clipboard.copy(FakeSnapshot(setOf(ClipFormats.TEXT), text = "typed here"))
        assertFalse(runBlocking { app.env.applyPhoneClip() })
        assertTrue(app.fake.phoneClipAsks.last() > start)
        assertTrue(app.clipboard.written.isEmpty())
        assertEquals("typed here", app.clipboard.current?.text())
        w.stop()
    }

    @Test fun watcherTracksForeignChangesOnly() {
        // Case: a watcher over its own clipboard with a fixed clock: before start, at start (100),
        // after FaveShare's write (clock 200), after another app's copy (clock 300).
        // Expected: 0, 100, 100, 300.
        val mem = MemoryClipboard()
        var clock = 100L
        val w = ClipboardMonitor(mem, { Settings() }, {}, intervalMs = 60_000)
        w.now = { clock }
        assertEquals(0, w.lastForeignChangeMs)
        runBlocking { w.checkNow() }
        assertEquals(0, w.lastForeignChangeMs)
        val scope = kotlinx.coroutines.CoroutineScope(kotlinx.coroutines.SupervisorJob())
        w.start(scope)
        assertEquals(100, w.lastForeignChangeMs)
        clock = 200
        mem.write(listOf(ClipWrite.Text("ours")))
        runBlocking { w.checkNow() }
        assertEquals(100, w.lastForeignChangeMs)
        clock = 300
        mem.copy(FakeSnapshot(setOf(ClipFormats.TEXT), text = "theirs"))
        runBlocking { w.checkNow() }
        assertEquals(300, w.lastForeignChangeMs)
        w.stop()
    }

    @Test fun settingOffLeavesTheClipboardAloneThenOnApplies() {
        // Case: desktopClipToClipboard off; a phone text; then on again.
        // Expected: off → nothing written, nothing taken; on → written "later".
        val app = app()
        runBlocking { app.env.settings.update { it.copy(desktopClipToClipboard = false) } }
        app.fake.phoneClipAnswer = phoneClip("p1", FavoriteKind.TEXT, "later")
        assertFalse(runBlocking { app.env.applyPhoneClip() })
        assertTrue(app.clipboard.written.isEmpty())
        assertEquals(emptyList(), app.fake.phoneClipsTaken.toList())
        runBlocking { app.env.settings.update { it.copy(desktopClipToClipboard = true) } }
        assertTrue(runBlocking { app.env.applyPhoneClip() })
        assertEquals(listOf("later"), texts(app.clipboard))
    }

    @Test fun sendToStillLandsWithTheFeatureOn() {
        // Case: Ann's Pixel sends a note ("Send to …") with no phone copy pending.
        // Expected: the note is written as before; no phone clip taken.
        val phone = FakeCore("Ann's Pixel", DeviceKind.ANDROID, seed = false)
        val app = app()
        FakeCore.link(phone, app.fake)
        Thread.sleep(150)
        runBlocking { phone.sendItems(app.core.deviceId, listOf(SendItem(FavoriteKind.TEXT, text = "sent note"))) }
        waitFor("sent") { texts(app.clipboard).contains("sent note") }
        assertEquals(emptyList(), app.fake.phoneClipsTaken.toList())
    }

    @Test fun settingTitleSaysPcInEveryTranslatedForm() {
        // Case: the new setting's title as translated in the Mac catalog, run through the PC wording.
        // Expected: "Mac" → the language's PC word, inflected where the language needs it.
        val k = "Put what I copy on my phone on this Mac's clipboard"
        assertEquals("Put what I copy on my phone on this PC's clipboard", WinText.pcWording(k, k, "en"))
        assertEquals("Was ich am Telefon kopiere, auf diesem PC in die Zwischenablage legen",
            WinText.pcWording(k, "Was ich am Telefon kopiere, auf diesem Mac in die Zwischenablage legen", "de"))
        assertEquals("Umieszczaj to, co kopiuję na telefonie, w schowku tego komputera",
            WinText.pcWording(k, "Umieszczaj to, co kopiuję na telefonie, w schowku tego Maca", "pl"))
        assertEquals("Telefonumda kopyaladığımı bu PC'nin panosuna koy",
            WinText.pcWording(k, "Telefonumda kopyaladığımı bu Mac'in panosuna koy", "tr"))
        assertEquals("把我在手机上复制的内容放到这台电脑的剪贴板",
            WinText.pcWording(k, "把我在手机上复制的内容放到这台 Mac 的剪贴板", "zh-Hans"))
        assertEquals("スマートフォンでコピーしたものをこの PC のクリップボードに入れる",
            WinText.pcWording(k, "スマートフォンでコピーしたものをこの Mac のクリップボードに入れる", "ja"))
    }

    @OptIn(ExperimentalTestApi::class)
    @Test fun settingsRowShowsAndToggles() = runComposeUiTest {
        // Case: Settings. Expected: "Put what I copy on my phone on this PC's clipboard" with the
        // detail "Text and links arrive when you open FaveShare on the phone.", on; a click turns
        // the core's desktopClipToClipboard off; with clipboard sharing off the switch is disabled.
        val app = TestApp(); show(app) { SettingsScreen(app.env, embedded = false) }
        waitForTag("settings.phoneClipToClipboard")
        onNodeWithText("Put what I copy on my phone on this PC's clipboard").assertExists()
        onNodeWithText("Text and links arrive when you open FaveShare on the phone.").assertExists()
        onNodeWithTag("settings.phoneClipToClipboard").assertIsOn()
        onNodeWithTag("settings.phoneClipToClipboard").performClick()
        waitFor { !core { app.core.settings() }.desktopClipToClipboard }
        onNodeWithTag("settings.phoneClipToClipboard").assertIsOff()
        onNodeWithTag("settings.clipboardSync").performClick()
        waitFor { !core { app.core.settings() }.clipboardSync }
        waitFor { runCatching { onNodeWithTag("settings.phoneClipToClipboard").assertIsNotEnabled(); true }.getOrDefault(false) }
    }
}
