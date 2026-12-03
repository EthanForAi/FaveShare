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
import com.localpocket.windows.model.Fmt
import com.localpocket.windows.model.HistoryModel
import com.localpocket.windows.platform.ClipWrite
import com.localpocket.windows.ui.SettingsScreen
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import java.awt.image.BufferedImage
import java.io.File
import java.nio.file.Files
import javax.imageio.ImageIO
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertIs
import kotlin.test.assertTrue

/** The Windows receiver of "Send to …" (protocol-send §8): History, the clipboard rule, the toast, the setting. */
class SentToTest {
    private val dir: File = Files.createTempDirectory("sent-win").toFile()

    private fun png(name: String): File = File(dir, name).also { f ->
        val img = BufferedImage(8, 6, BufferedImage.TYPE_INT_RGB).apply { setRGB(1, 1, 0xFF0000) }
        ImageIO.write(img, "png", f)
    }

    /** Ann's PC (the app under test) linked with Ann's Pixel (the sender). */
    private fun app(): Pair<TestApp, FakeCore> {
        val phone = FakeCore("Ann's Pixel", DeviceKind.ANDROID, seed = false)
        val pc = FakeCore("Ann's PC", DeviceKind.WINDOWS, seed = false)
        FakeCore.link(phone, pc)
        return TestApp(pc) to phone
    }

    private fun waitFor(what: String, check: () -> Boolean) = runBlocking {
        val end = System.currentTimeMillis() + 5000
        while (!runCatching(check).getOrDefault(false)) {
            if (System.currentTimeMillis() > end) throw AssertionError("timed out: $what")
            delay(20)
        }
    }

    private fun send(app: TestApp, phone: FakeCore, vararg items: SendItem): SendOutcome {
        Thread.sleep(150) // the app's event collector is subscribed
        return runBlocking { phone.sendItems(app.core.deviceId, items.toList()) }
    }

    @Test fun textsAreJoinedOnTheClipboardAndNotRecordedAgain() {
        // Case: the phone sends a note and a link; afterwards the clipboard watcher polls.
        // Expected: History lists both (sent, from Ann's Pixel); one clipboard write with the text
        // "Dinner at 7\nhttps://example.com"; toast "2 items from Ann's Pixel · copied, ready to paste";
        // the watcher's poll records nothing (our own write) and History still has exactly 2 entries.
        val (app, phone) = app()
        assertEquals(SendOutcome.Sent(2, 0), send(app, phone, SendItem(FavoriteKind.TEXT, text = "Dinner at 7"), SendItem(FavoriteKind.LINK, text = "https://example.com")))
        waitFor("toast") { app.env.toasts.log.contains("2 items from Ann's Pixel · copied, ready to paste") }
        assertEquals(listOf(listOf<ClipWrite>(ClipWrite.Text("Dinner at 7\nhttps://example.com"))), app.clipboard.written)
        waitFor("history") { app.env.history.clips.size == 2 }
        assertTrue(app.env.history.clips.all { it.sent && it.fromDevice == "Ann's Pixel" })
        assertEquals(emptyList(), runBlocking { app.env.clipboard.poll() })
        assertEquals(2, runBlocking { app.core.history("") }.size)
    }

    @Test fun oneLinkStaysALink() {
        // Case: a single link.
        // Expected: the clipboard text is exactly the URL; toast "Link from Ann's Pixel · copied, ready to paste".
        val (app, phone) = app()
        send(app, phone, SendItem(FavoriteKind.LINK, text = "https://example.com/a"))
        waitFor("toast") { app.env.toasts.log.contains("Link from Ann's Pixel · copied, ready to paste") }
        assertEquals(listOf(listOf<ClipWrite>(ClipWrite.Text("https://example.com/a"))), app.clipboard.written)
    }

    @Test fun onePictureGoesAsFileAndImage() {
        // Case: one PNG picture "Cat.png".
        // Expected: one write with the received file (name Cat.png, same bytes), the image data and the
        // batch marker; toast "Photo from Ann's Pixel · copied, ready to paste"; the watcher does not record it.
        val (app, phone) = app()
        val pic = png("Cat.png")
        send(app, phone, SendItem(FavoriteKind.IMAGE, name = "Cat.png", mime = "image/png", path = pic.path))
        waitFor("toast") { app.env.toasts.log.contains("Photo from Ann's Pixel · copied, ready to paste") }
        val w = app.clipboard.written.single()
        val files = assertIs<ClipWrite.Files>(w[0]).paths
        assertEquals(1, files.size)
        assertTrue(files[0].endsWith("Cat.png"), files[0])
        assertTrue(pic.readBytes().contentEquals(File(files[0]).readBytes()))
        assertIs<ClipWrite.Image>(w[1])
        assertEquals(ClipWrite.BatchMark, w[2])
        assertEquals(3, w.size)
        assertEquals(emptyList(), runBlocking { app.env.clipboard.poll() })
    }

    @Test fun mixedSendsPutOnlyTheFiles() {
        // Case: a picture, a PDF and a note in one send.
        // Expected: one write with only the two files and the batch marker (no text, no image data); toast "3 items from Ann's Pixel ·
        // copied, ready to paste"; all three are in History.
        val (app, phone) = app()
        val pdf = File(dir, "Report.pdf").apply { writeBytes(ByteArray(500) { 1 }) }
        send(app, phone, SendItem(FavoriteKind.IMAGE, name = "Cat.png", path = png("Cat.png").path),
            SendItem(FavoriteKind.FILE, name = "Report.pdf", path = pdf.path), SendItem(FavoriteKind.TEXT, text = "see these"))
        waitFor("toast") { app.env.toasts.log.contains("3 items from Ann's Pixel · copied, ready to paste") }
        val w = app.clipboard.written.single()
        assertEquals(2, w.size)
        assertEquals(ClipWrite.BatchMark, w[1])
        assertEquals(listOf("Cat.png", "Report.pdf"), assertIs<ClipWrite.Files>(w[0]).paths.map { File(it).name })
        waitFor("history") { app.env.history.clips.size == 3 }
    }

    @Test fun settingOffOnlyToasts() {
        // Case: "Put items sent from your other devices on the clipboard" off; the phone sends one photo, then two notes.
        // Expected: nothing is written; toasts "Photo from Ann's Pixel is in History" and
        // "2 items from Ann's Pixel are in History"; the items are in History.
        val (app, phone) = app()
        runBlocking { app.core.updateSettings(app.core.settings().copy(sentToClipboard = false)) }
        send(app, phone, SendItem(FavoriteKind.IMAGE, name = "Cat.png", path = png("Cat.png").path))
        waitFor("toast 1") { app.env.toasts.log.contains("Photo from Ann's Pixel is in History") }
        send(app, phone, SendItem(FavoriteKind.TEXT, text = "a"), SendItem(FavoriteKind.TEXT, text = "b"))
        waitFor("toast 2") { app.env.toasts.log.contains("2 items from Ann's Pixel are in History") }
        assertEquals(emptyList(), app.clipboard.written)
        waitFor("history") { app.env.history.clips.size == 3 }
    }

    @Test fun historyOffRefusesAndNothingHappens() {
        // Case: History off on the PC; the phone sends a note.
        // Expected: Refused(HISTORY_OFF); no clipboard write, no toast about items.
        val (app, phone) = app()
        runBlocking { app.core.updateSettings(app.core.settings().copy(historyEnabled = false)) }
        assertEquals(SendOutcome.Refused(SendRefusal.HISTORY_OFF), send(app, phone, SendItem(FavoriteKind.TEXT, text = "x")))
        Thread.sleep(300)
        assertEquals(emptyList(), app.clipboard.written)
        assertTrue(app.env.toasts.log.none { "from Ann's Pixel" in it })
    }

    @Test fun sentRowsSayFromWithoutExpiry() {
        // Case: History rows for a sent 1 500-byte file, a sent note, and (for contrast) a clip copied on the phone
        // and downloaded here that expires.
        // Expected: sent file: "<time> · From Ann's Pixel · 1.5 KB" with no "Here until"; sent note: "<time> · From
        // Ann's Pixel"; storedLine of the sent file is "1.5 KB"; the shared clip still says "Here until …".
        val now = 1_000_000_000_000L
        val file = HistoryClip("a", FavoriteKind.FILE, "R.pdf", null, now, 1500, "Temporary copy expired", false, false, false,
            fromDevice = "Ann's Pixel", receivedFile = ReceivedFile(true, true, 0), sent = true)
        val note = HistoryClip("b", FavoriteKind.TEXT, "hi", null, now, 2, "2 characters", false, false, false, fromDevice = "Ann's Pixel", sent = true)
        val shared = file.copy(sent = false, receivedFile = ReceivedFile(true, true, now + 1_800_000))
        val sub = HistoryModel.subtitle(file, now)
        assertTrue(sub.contains("From Ann's Pixel") && sub.endsWith(Fmt.bytes(1500)) && !sub.contains("until"), sub)
        assertEquals(listOf(Fmt.relative(now, now), "From Ann's Pixel"), HistoryModel.subtitle(note, now).split(" · "))
        assertEquals(Fmt.bytes(1500), HistoryModel.storedLine(file))
        assertTrue(HistoryModel.subtitle(shared, now).contains("Here until"))
        assertTrue(HistoryModel.canShowInFolder(file))
    }

    @Test fun copyAndStarWorkOnASentFile() {
        // Case: after a PDF arrives (setting off), the user clicks Copy and the star on its History row.
        // Expected: Copy writes the file (toast "Copied “Report.pdf”. Paste it anywhere."); the star saves it to
        // Favorites (one FILE favorite "Report.pdf").
        val (app, phone) = app()
        runBlocking { app.core.updateSettings(app.core.settings().copy(sentToClipboard = false)) }
        send(app, phone, SendItem(FavoriteKind.FILE, name = "Report.pdf", path = File(dir, "Report.pdf").apply { writeBytes(ByteArray(10)) }.path))
        waitFor("history") { app.env.history.clips.size == 1 }
        val c = app.env.history.clips.single()
        runBlocking { app.env.history.copy(c) }
        assertTrue(app.env.toasts.log.contains("Copied “Report.pdf”. Paste it anywhere."), app.env.toasts.log.toString())
        assertIs<ClipWrite.Files>(app.clipboard.written.single()[0])
        runBlocking { app.env.history.star(c) }
        val favs = runBlocking { app.core.favorites(FavoriteQuery()) }
        assertEquals(listOf("Report.pdf"), favs.map { it.title })
    }

    @OptIn(ExperimentalTestApi::class)
    @Test fun settingsSwitchSitsNextToClipboardSharing() = runComposeUiTest {
        // Case: open Settings; the new switch is on; turn it off; turn History off.
        // Expected: "Put items sent from your other devices on the clipboard" is shown and on; after a click the core's
        // sentToClipboard is false and the switch is off; with History off the switch is disabled.
        val app = TestApp(); show(app) { SettingsScreen(app.env, embedded = false) }
        waitForTag("settings.sentToClipboard")
        onNodeWithText("Put items sent from your other devices on the clipboard").assertExists()
        onNodeWithTag("settings.sentToClipboard").assertIsOn()
        onNodeWithTag("settings.sentToClipboard").performClick()
        waitFor { !core { app.core.settings() }.sentToClipboard }
        onNodeWithTag("settings.sentToClipboard").assertIsOff()
        onNodeWithTag("settings.history").performClick()
        waitFor { !core { app.core.settings() }.historyEnabled }
        waitFor { runCatching { onNodeWithTag("settings.sentToClipboard").assertIsNotEnabled(); true }.getOrDefault(false) }
        assertFalse(core { app.core.settings() }.sentToClipboard)
    }
}
