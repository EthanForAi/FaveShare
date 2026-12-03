package com.localpocket.windows

import com.localpocket.core.*
import com.localpocket.shared.fake.FakeCore
import com.localpocket.shared.state.ClipPictures
import com.localpocket.shared.state.ClipPictures.Use
import com.localpocket.windows.model.Fmt
import com.localpocket.windows.model.HistoryModel
import com.localpocket.windows.ui.HistoryPictures
import kotlinx.coroutines.runBlocking
import java.awt.image.BufferedImage
import java.io.ByteArrayOutputStream
import java.io.File
import java.nio.file.Files
import javax.imageio.ImageIO
import kotlin.test.AfterTest
import kotlin.test.BeforeTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

/** Windows History pictures with the real decoders (ImageIO), and the stored-as line of the side panel. */
class HistoryPicturesTest {
    private val tmp: File = Files.createTempDirectory("win-pictures").toFile()
    @BeforeTest fun english() { CoreText.translator = { it }; WinText.installAdapters("en") }
    @AfterTest fun cleanUp() { tmp.deleteRecursively() }

    private fun image(w: Int, h: Int, format: String): ByteArray =
        ByteArrayOutputStream().also { ImageIO.write(BufferedImage(w, h, BufferedImage.TYPE_INT_RGB), format, it) }.toByteArray()
    private fun file(name: String, bytes: ByteArray) = File(tmp, name).apply { writeBytes(bytes) }.path
    private val here = ReceivedFile(requested = true, downloaded = true, expiresAtMs = 3_600_000)
    private val notHere = ReceivedFile(requested = false, downloaded = false, expiresAtMs = 1_800_000)
    private fun clip(id: String, received: ReceivedFile?, kind: FavoriteKind = FavoriteKind.IMAGE, storedAs: String = "Temporary copy expired") =
        HistoryClip(id, kind, "IMG_0412.HEIC", null, 0, 2_000_000, storedAs, false, false, false,
            fromDevice = received?.let { "iPhone 17" }, receivedFile = received)
    private fun size(b: androidx.compose.ui.graphics.ImageBitmap?) = b?.let { it.width to it.height }

    @Test fun aHeicFileImageIoCannotReadFallsBackToThePreview() {
        // Case: a received photo, downloaded, whose file is HEIC (bytes ImageIO can't read: "ftypheic" garbage named
        // .heic), with a 240×180 JPEG preview; large view (1200 px) and row (160 px).
        // Expected: large = the preview at 240×180 (not nothing); row = the preview at 160×120.
        val p = HistoryPictures.create()
        val heic = file("IMG_0412.heic", "....ftypheic not decodable".toByteArray())
        val jpeg = image(240, 180, "jpg")
        val c = clip("heic", here)
        assertEquals(240 to 180, size(runBlocking { p.load(c, HistoryPictures.LARGE_PX, Use.LARGE, { jpeg }, { heic }) }))
        assertEquals(160 to 120, size(runBlocking { p.load(c, HistoryPictures.ROW_PX, Use.ROW, { jpeg }, { heic }) }))
    }

    @Test fun aDownloadedPngIsShownFromTheFileInTheLargeView() {
        // Case: a received 1600×1200 PNG, downloaded, with a 240×180 preview; large view; then a row for a downloaded
        // 800×600 PNG without a preview; then garbage preview bytes for a clip not downloaded.
        // Expected: large = 1200×900 (the file); row = 160×120 (the file); garbage and not here = null.
        val p = HistoryPictures.create()
        val png = file("photo.png", image(1600, 1200, "png"))
        assertEquals(1200 to 900, size(runBlocking { p.load(clip("big", here), HistoryPictures.LARGE_PX, Use.LARGE, { image(240, 180, "jpg") }, { png }) }))
        val small = file("small.png", image(800, 600, "png"))
        assertEquals(160 to 120, size(runBlocking { p.load(clip("row", here), HistoryPictures.ROW_PX, Use.ROW, { null }, { small }) }))
        assertNull(runBlocking { p.load(clip("bad", notHere), HistoryPictures.ROW_PX, Use.ROW, { "garbage".toByteArray() }, { small }) })
    }

    @Test fun aPictureCopiedOnTheIphoneEndToEndWithFakeCore() {
        // Case: the PC's automatic-download cap is lowered to 1 byte (standing in for a file over 200 MB, which waits for
        // a click); FakeCore "iPhone 17" linked to this PC copies a 1600×1200 PNG file; the PC row loads; the iPhone then
        // attaches a 240×180 JPEG preview; the PC row loads again; the PC downloads; the large view loads.
        // Expected: row null (no preview yet, not here), then 160×120; large after download 1200×900.
        val phone = FakeCore("iPhone 17", DeviceKind.IPHONE, seed = false)
        val pc = FakeCore("Ann's PC", DeviceKind.WINDOWS, seed = false).apply { clipAutoDownloadMaxBytes = 1 }
        FakeCore.link(phone, pc)
        val p = HistoryPictures.create()
        val id = runBlocking { phone.recordClip(NewClip(NewClip.Content.File(file("IMG_0001.png", image(1600, 1200, "png")), false), null)) }!!
        fun pcClip() = runBlocking { pc.history("") }.single()
        assertNull(runBlocking { p.load(pc, pcClip(), HistoryPictures.ROW_PX, Use.ROW) })
        runBlocking { phone.setClipThumbnail(id, image(240, 180, "jpg")) }
        assertEquals(160 to 120, size(runBlocking { p.load(pc, pcClip(), HistoryPictures.ROW_PX, Use.ROW) }))
        runBlocking { pc.downloadClip(id) }
        assertEquals(1200 to 900, size(runBlocking { p.load(pc, pcClip(), HistoryPictures.LARGE_PX, Use.LARGE) }))
    }

    @Test fun theSidePanelSaysUntilWhenAReceivedClipIsHereNotThatItExpired() {
        // Case: storedLine for a received clip not downloaded, a downloaded one (both storedAs "Temporary copy
        // expired", as the real core reports for every received clip), and a local cached copy.
        // Expected: "Download until <time>", "Here until <time>" with Fmt.time of their expiry; the local clip keeps
        // its storedAs "Temporary copy · 2 MB · cleared after 7 days".
        assertEquals("Download until ${Fmt.time(1_800_000)}", HistoryModel.storedLine(clip("a", notHere)))
        assertEquals("Here until ${Fmt.time(3_600_000)}", HistoryModel.storedLine(clip("b", here)))
        assertEquals("Temporary copy · 2 MB · cleared after 7 days",
            HistoryModel.storedLine(clip("c", null, storedAs = "Temporary copy · 2 MB · cleared after 7 days")))
    }

    @Test fun theListRefreshCountGrowsWithEachLoad() {
        // Case: HistoryModel.refresh() twice on a FakeCore, after the start-up load has settled (count n).
        // Expected: n + 1, then n + 2 (rows without a picture use it in their reload key: "k|false|false|<n + 2>").
        val app = TestApp(FakeCore("Ann's PC", DeviceKind.WINDOWS, seed = false))
        var start = -1
        while (start != app.env.history.refreshes) { start = app.env.history.refreshes; Thread.sleep(300) }
        runBlocking { app.env.history.refresh() }
        assertEquals(start + 1, app.env.history.refreshes)
        runBlocking { app.env.history.refresh() }
        assertEquals(start + 2, app.env.history.refreshes)
        val c = clip("k", notHere)
        assertEquals("k|false|false|${start + 2}", ClipPictures.reloadKey(c, app.env.history.refreshes, hasPicture = false))
    }
}
