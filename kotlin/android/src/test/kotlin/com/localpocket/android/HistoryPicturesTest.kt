package com.localpocket.android

import android.graphics.Bitmap
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import com.localpocket.android.ui.HistoryPictures
import com.localpocket.android.ui.decodeSmall
import com.localpocket.core.*
import com.localpocket.shared.fake.FakeCore
import com.localpocket.shared.state.ClipPictures.Use
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.ByteArrayOutputStream
import java.io.File
import java.nio.file.Files

/** Android History pictures with the real decoders (BitmapFactory under Robolectric's native graphics), and the row. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class HistoryPicturesTest {
    @get:Rule val rule = createComposeRule()
    private val tmp: File = Files.createTempDirectory("and-pictures").toFile()
    @After fun cleanUp() { tmp.deleteRecursively() }

    private fun image(w: Int, h: Int, format: Bitmap.CompressFormat): ByteArray =
        ByteArrayOutputStream().also { Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888).compress(format, 80, it) }.toByteArray()
    private fun file(name: String, bytes: ByteArray) = File(tmp, name).apply { writeBytes(bytes) }.path
    private val here = ReceivedFile(requested = true, downloaded = true, expiresAtMs = 3_600_000)
    private val notHere = ReceivedFile(requested = false, downloaded = false, expiresAtMs = 1_800_000)
    private fun clip(id: String, received: ReceivedFile?, kind: FavoriteKind = FavoriteKind.IMAGE) =
        HistoryClip(id, kind, "IMG_0412.jpg", null, 0, 2_000_000, "Temporary copy expired", false, false, false,
            fromDevice = received?.let { "iPhone 17" }, receivedFile = received)
    private fun size(b: androidx.compose.ui.graphics.ImageBitmap?) = b?.let { it.width to it.height }

    @Test fun thePreviewIsDecodedAsIsAndImageFilesSmall() {
        // Case: decodePreview of a 240×180 JPEG and of garbage; decodeSmall of a 600×400 PNG at 150 px and of a missing path.
        // Expected: 240×180; null; 300×200 (sample size 2, the largest that keeps both sides ≥ 150); null.
        assertEquals(240 to 180, size(HistoryPictures.decodePreview(image(240, 180, Bitmap.CompressFormat.JPEG), 150)))
        assertNull(HistoryPictures.decodePreview("garbage".toByteArray(), 150))
        assertEquals(300 to 200, size(decodeSmall(file("p.png", image(600, 400, Bitmap.CompressFormat.PNG)), 150)))
        assertNull(decodeSmall(File(tmp, "gone.png").path, 150))
    }

    @Test fun rowsUseThePreviewBeforeAndAfterTheDownloadAndTheFileWithoutOne() {
        // Case: a received photo with a 240×180 preview, not downloaded, then downloaded (file 600×400); a downloaded
        // photo without a preview; a not-downloaded photo with bad preview bytes.
        // Expected: rows 240×180 before and after the download (file never read before); 300×200 from the file
        // without a preview; null for the bad preview while not here.
        val p = HistoryPictures.create()
        val jpeg = image(240, 180, Bitmap.CompressFormat.JPEG)
        val png = file("photo.png", image(600, 400, Bitmap.CompressFormat.PNG))
        var fileCalls = 0
        val c = clip("a", notHere)
        assertEquals(240 to 180, size(runBlocking { p.load(c, HistoryPictures.ROW_PX, Use.ROW, { jpeg }, { fileCalls++; png }) }))
        assertEquals(0, fileCalls)
        assertEquals(240 to 180, size(runBlocking { p.load(c.copy(receivedFile = here), HistoryPictures.ROW_PX, Use.ROW, { jpeg }, { fileCalls++; png }) }))
        assertEquals(300 to 200, size(runBlocking { p.load(clip("b", here), HistoryPictures.ROW_PX, Use.ROW, { null }, { png }) }))
        assertNull(runBlocking { p.load(clip("c", notHere), HistoryPictures.ROW_PX, Use.ROW, { "garbage".toByteArray() }, { png }) })
    }

    @Test fun aPictureFromMyMacDownloadsByItselfWhileHistoryIsOpen() {
        // Case: default settings ("Download automatically" Always); History tab open on the phone; FakeCore
        // "MacBook Air" (linked, my device) copies a 600×400 PNG and never attaches a preview; nobody taps.
        // Expected: the row appears with no Download button and its picture is drawn from the downloaded file (one
        // "history.thumb"); the clip is downloaded in the core.
        val phone = FakeCore("Pixel 9", DeviceKind.ANDROID, seed = false)
        val mac = FakeCore("MacBook Air", DeviceKind.MAC, seed = false)
        FakeCore.link(mac, phone)
        rule.launch(phone)
        rule.onNodeWithTag("tab.history").tap()
        runBlocking { mac.recordClip(NewClip(NewClip.Content.File(file("IMG_0002.png", image(600, 400, Bitmap.CompressFormat.PNG)), false), null)) }!!
        rule.waitUntil(5000) { rule.onAllNodesWithTag("history.thumb", useUnmergedTree = true).fetchSemanticsNodes().size == 1 }
        rule.waitForIdle()
        assertTrue(rule.onAllNodesWithTag("history.download").fetchSemanticsNodes().isEmpty())
        assertEquals(true, runBlocking { phone.history("") }.single().receivedFile?.downloaded)
    }

    @Test fun aRowPictureFromMyMacAppearsWhenItsPreviewComesAfterTheClip() {
        // Case: the phone's "Download automatically" is Never; History tab on the phone; FakeCore "MacBook Air" (linked,
        // my device) copies a 600×400 PNG; then attaches
        // its 240×180 preview (after the clip); then the phone downloads the file.
        // Expected (unmerged tree: the row is clickable and merges its children): the row first shows the kind tile
        // (no "history.thumb"), then the picture without any tap (one
        // "history.thumb"), and still one after the download.
        val phone = FakeCore("Pixel 9", DeviceKind.ANDROID, seed = false)
        val mac = FakeCore("MacBook Air", DeviceKind.MAC, seed = false)
        FakeCore.link(mac, phone)
        runBlocking { phone.updateSettings(phone.settings().copy(phoneAutoDownloadMB = 0)) }
        rule.launch(phone)
        rule.onNodeWithTag("tab.history").tap()
        val id = runBlocking { mac.recordClip(NewClip(NewClip.Content.File(file("IMG_0001.png", image(600, 400, Bitmap.CompressFormat.PNG)), false), null)) }!!
        rule.waitUntil(5000) { rule.onAllNodesWithTag("history.download").fetchSemanticsNodes().isNotEmpty() }
        rule.waitForIdle()
        assertTrue(rule.onAllNodesWithTag("history.thumb", useUnmergedTree = true).fetchSemanticsNodes().isEmpty())
        runBlocking { mac.setClipThumbnail(id, image(240, 180, Bitmap.CompressFormat.JPEG)) }
        rule.waitUntil(5000) { rule.onAllNodesWithTag("history.thumb", useUnmergedTree = true).fetchSemanticsNodes().size == 1 }
        runBlocking { phone.downloadClip(id) }
        rule.waitUntil(5000) { rule.onAllNodesWithTag("history.download").fetchSemanticsNodes().isEmpty() }
        rule.waitForIdle()
        assertEquals(1, rule.onAllNodesWithTag("history.thumb", useUnmergedTree = true).fetchSemanticsNodes().size)
    }
}
