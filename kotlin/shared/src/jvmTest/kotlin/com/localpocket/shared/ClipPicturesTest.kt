package com.localpocket.shared

import com.localpocket.core.*
import com.localpocket.shared.state.ClipPictures
import com.localpocket.shared.state.ClipPictures.Use
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import java.io.File
import java.nio.file.Files
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotEquals
import kotlin.test.assertNull

/**
 * History pictures (Android and Windows rows and the Windows large view): which source each use
 * asks first, when a miss is remembered, and when a view loads again.
 *
 * Pictures here are plain values: a preview is the bytes "preview:<w>x<h>", a file holds
 * "file:<w>x<h>"; anything else does not decode (like a HEIC file ImageIO can't read).
 */
class ClipPicturesTest {
    data class Pic(val from: String, val w: Int, val h: Int)

    private val tmp: File = Files.createTempDirectory("clip-pictures").toFile()
    @AfterTest fun cleanUp() { tmp.deleteRecursively() }

    private fun parse(s: String, prefix: String, maxPx: Int): Pic? {
        val m = Regex("^$prefix:(\\d+)x(\\d+)$").find(s) ?: return null
        val w = m.groupValues[1].toInt(); val h = m.groupValues[2].toInt()
        val scale = minOf(1.0, maxPx.toDouble() / maxOf(w, h))
        return Pic(prefix, (w * scale).toInt(), (h * scale).toInt())
    }
    private fun pictures() = ClipPictures(
        decodePreview = { b, max -> parse(String(b), "preview", max) },
        decodeFile = { p, max -> parse(File(p).readText(), "file", max) },
        io = Dispatchers.Unconfined,
    )

    /** Counts how often each source is asked. */
    private class Sources(var preview: ByteArray? = null, var path: String? = null) {
        var previewCalls = 0; var fileCalls = 0
        val previewFn: suspend () -> ByteArray? = { previewCalls++; preview }
        val fileFn: suspend () -> String? = { fileCalls++; path }
    }
    private fun ClipPictures<Pic>.get(c: HistoryClip, max: Int, use: Use, s: Sources) = runBlocking { load(c, max, use, s.previewFn, s.fileFn) }

    private fun file(text: String, name: String = "photo.png") = File(tmp, "${System.nanoTime()}-$name").apply { writeText(text) }.path
    private val notHere = ReceivedFile(requested = false, downloaded = false, expiresAtMs = 1_800_000)
    private val wanted = ReceivedFile(requested = true, downloaded = false, expiresAtMs = 1_800_000)
    private val here = ReceivedFile(requested = true, downloaded = true, expiresAtMs = 3_600_000)
    private var n = 0
    private fun clip(kind: FavoriteKind = FavoriteKind.IMAGE, received: ReceivedFile? = notHere, missing: Boolean = false, id: String = "clip-${n++}") =
        HistoryClip(id, kind, "IMG_0412.HEIC", null, 0, 2_000_000, "Temporary copy expired", false, missing, false,
            fromDevice = if (received != null) "iPhone 17" else null, receivedFile = received)

    @Test fun receivedNotDownloadedShowsThePreviewAndNeverReadsTheFile() {
        // Case: a photo copied on "iPhone 17", not downloaded; its 240×180 preview came with it. Row (160 px) and large view (1200 px).
        // Expected: the row is the preview at 160×120, the large view the preview at 240×180; the file is never asked for.
        val p = pictures(); val s = Sources("preview:240x180".toByteArray(), file("file:4032x3024"))
        val c = clip()
        assertEquals(Pic("preview", 160, 120), p.get(c, 160, Use.ROW, s))
        assertEquals(Pic("preview", 240, 180), p.get(c, 1200, Use.LARGE, s))
        assertEquals(0, s.fileCalls)
        assertEquals(2, s.previewCalls)
    }

    @Test fun aPreviewThatComesAfterTheClipIsPickedUpAfterARefresh() {
        // Case: a received photo whose preview has not arrived (the sender attaches it right after the clip); a History
        // refresh follows when it arrives (refreshes 4 → 5), the row still has no picture.
        // Expected: first load null (the file is not here, so it is not asked); the reload key changed with the refresh;
        // the second load is the preview at 160×120 (no sticky miss). The preview was asked twice, the file never.
        val p = pictures(); val s = Sources()
        val c = clip()
        assertNull(p.get(c, 160, Use.ROW, s))
        assertNotEquals(ClipPictures.reloadKey(c, 4, hasPicture = false), ClipPictures.reloadKey(c, 5, hasPicture = false))
        s.preview = "preview:240x180".toByteArray()
        assertEquals(Pic("preview", 160, 120), p.get(c, 160, Use.ROW, s))
        assertEquals(2, s.previewCalls)
        assertEquals(0, s.fileCalls)
    }

    @Test fun afterTheDownloadTheLargeViewUsesTheFileAndTheRowKeepsAPicture() {
        // Case: a received 1600×1200 photo with a 240×180 preview, loaded while not here, then wanted (download running),
        // then downloaded.
        // Expected: before: large = preview 240×180 and the key does not change while downloading; after: the key
        // changed, large = the file at 1200×900, the row = the preview at 160×120 (still a picture).
        val p = pictures(); val s = Sources("preview:240x180".toByteArray(), file("file:1600x1200"))
        val before = clip(received = notHere, id = "c1")
        assertEquals(Pic("preview", 240, 180), p.get(before, 1200, Use.LARGE, s))
        val downloading = before.copy(receivedFile = wanted)
        assertEquals(ClipPictures.reloadKey(before, 1, true), ClipPictures.reloadKey(downloading, 1, true))
        assertEquals(Pic("preview", 240, 180), p.get(downloading, 1200, Use.LARGE, s))
        assertEquals(0, s.fileCalls)
        val after = before.copy(receivedFile = here)
        assertNotEquals(ClipPictures.reloadKey(before, 1, true), ClipPictures.reloadKey(after, 1, true))
        assertEquals(Pic("file", 1200, 900), p.get(after, 1200, Use.LARGE, s))
        assertEquals(Pic("preview", 160, 120), p.get(after, 160, Use.ROW, s))
        assertEquals(1, s.fileCalls)
    }

    @Test fun downloadedWithoutAPreviewTheRowComesFromTheFile() {
        // Case: a received 800×600 photo, downloaded, no preview ever came. Row at 160 px.
        // Expected: the row is the file at 160×120; the preview was asked first (once), then the file (once).
        val p = pictures(); val s = Sources(null, file("file:800x600"))
        assertEquals(Pic("file", 160, 120), p.get(clip(received = here), 160, Use.ROW, s))
        assertEquals(1, s.previewCalls)
        assertEquals(1, s.fileCalls)
    }

    @Test fun badPreviewBytesFallBackToTheFileWhenItIsHereAndToNothingWhenNot() {
        // Case: preview bytes that don't decode ("garbage"). (1) received, downloaded 800×600 file, row and large;
        // (2) received, not downloaded, row; (3) an empty preview, not downloaded.
        // Expected: (1) row = file 160×120, large = file 800×600; (2) null and the file not asked; (3) null.
        val p = pictures(); val s = Sources("garbage".toByteArray(), file("file:800x600"))
        assertEquals(Pic("file", 160, 120), p.get(clip(received = here), 160, Use.ROW, s))
        assertEquals(Pic("file", 800, 600), p.get(clip(received = here), 1200, Use.LARGE, s))
        assertEquals(2, s.fileCalls)
        assertNull(p.get(clip(received = notHere), 160, Use.ROW, s))
        assertEquals(2, s.fileCalls)
        assertNull(p.get(clip(received = notHere), 160, Use.ROW, Sources(ByteArray(0), file("file:800x600"))))
    }

    @Test fun aLocalClipThatCannotBeDrawnIsRememberedAsAMiss() {
        // Case: an image copied here (no receivedFile) whose file does not decode and that has no preview; loaded three
        // times; before the third the preview arrives (attached right after the clip on this device).
        // Expected: null, null; the file was read once (the miss is remembered); the third load is the preview 160×120
        // (the cheap preview is still asked each time: 3 calls).
        val p = pictures(); val s = Sources(null, file("not a picture", "scan.png"))
        val c = clip(received = null)
        assertNull(p.get(c, 160, Use.ROW, s))
        assertNull(p.get(c, 160, Use.ROW, s))
        assertEquals(1, s.fileCalls)
        s.preview = "preview:240x180".toByteArray()
        assertEquals(Pic("preview", 160, 120), p.get(c, 160, Use.ROW, s))
        assertEquals(1, s.fileCalls)
        assertEquals(3, s.previewCalls)
    }

    @Test fun aLocalPhotoUsesThePreviewForTheRowAndTheFileForTheLargeView() {
        // Case: a 2000×1000 photo copied here with its 240×120 preview; row 160 px, large 1200 px; then cached() for both.
        // Expected: row = preview 160×80, large = file 1200×600; cached() returns the same two pictures.
        val p = pictures(); val s = Sources("preview:240x120".toByteArray(), file("file:2000x1000"))
        val c = clip(received = null)
        assertEquals(Pic("preview", 160, 80), p.get(c, 160, Use.ROW, s))
        assertEquals(Pic("file", 1200, 600), p.get(c, 1200, Use.LARGE, s))
        assertEquals(Pic("preview", 160, 80), p.cached(c, 160, Use.ROW))
        assertEquals(Pic("file", 1200, 600), p.cached(c, 1200, Use.LARGE))
    }

    @Test fun textAndMissingClipsAskNoSource() {
        // Case: text, link and code clips; an image whose original is missing (local and received, downloaded).
        // Expected: null for all; neither source asked; cached() null.
        val p = pictures(); val s = Sources("preview:240x180".toByteArray(), file("file:800x600"))
        for (k in listOf(FavoriteKind.TEXT, FavoriteKind.LINK, FavoriteKind.CODE)) assertNull(p.get(clip(k, received = null), 160, Use.ROW, s))
        assertNull(p.get(clip(received = null, missing = true), 160, Use.ROW, s))
        assertNull(p.get(clip(received = here, missing = true), 1200, Use.LARGE, s))
        assertNull(p.cached(clip(received = null, missing = true), 160, Use.ROW))
        assertEquals(0, s.previewCalls)
        assertEquals(0, s.fileCalls)
    }

    @Test fun aClipWhoseOriginalGoesMissingLosesItsPicture() {
        // Case: a local photo shown from its preview; then its original goes missing (same id, sourceMissing = true).
        // Expected: the reload key changed; the next load is null (the kind tile), and cached() is null too.
        val p = pictures(); val s = Sources("preview:240x180".toByteArray(), file("file:800x600"))
        val c = clip(received = null, id = "m1")
        assertEquals(Pic("preview", 160, 120), p.get(c, 160, Use.ROW, s))
        val gone = c.copy(sourceMissing = true)
        assertNotEquals(ClipPictures.reloadKey(c, 7, true), ClipPictures.reloadKey(gone, 7, true))
        assertNull(p.get(gone, 160, Use.ROW, s))
        assertNull(p.cached(gone, 160, Use.ROW))
    }

    @Test fun videoAndPdfClipsUseThePreviewAndNeverDecodeTheFile() {
        // Case: a received video and a received PDF, both downloaded (their files are here), with 240×135 / 170×240
        // previews; row and large. Then a downloaded video without a preview.
        // Expected: video row 160×90, large 240×135; PDF row 113×160, large 170×240; the file is never asked (only
        // images are drawn from the file); the video without a preview is null, the file still not asked.
        val p = pictures()
        val v = Sources("preview:240x135".toByteArray(), file("file:1920x1080", "clip.mp4"))
        val video = clip(FavoriteKind.VIDEO, received = here)
        assertEquals(Pic("preview", 160, 90), p.get(video, 160, Use.ROW, v))
        assertEquals(Pic("preview", 240, 135), p.get(video, 1200, Use.LARGE, v))
        val d = Sources("preview:170x240".toByteArray(), file("file:1700x2400", "menu.pdf"))
        val pdf = clip(FavoriteKind.FILE, received = here)
        assertEquals(Pic("preview", 113, 160), p.get(pdf, 160, Use.ROW, d))
        assertEquals(Pic("preview", 170, 240), p.get(pdf, 1200, Use.LARGE, d))
        val none = Sources(null, file("file:1920x1080", "clip.mp4"))
        assertNull(p.get(clip(FavoriteKind.VIDEO, received = here), 160, Use.ROW, none))
        assertEquals(0, v.fileCalls + d.fileCalls + none.fileCalls)
    }

    @Test fun aFailingSourceCountsAsNoPicture() {
        // Case: the preview source throws (core closed) and the file source throws, for a downloaded photo.
        // Expected: null, no exception.
        val p = pictures()
        val r = runBlocking { p.load(clip(received = here), 160, Use.ROW, { throw CoreError.Other("closed") }, { throw CoreError.NotFound() }) }
        assertNull(r)
    }

    @Test fun theReloadKeyChangesOnlyWhenItShould() {
        // Case: reloadKey of one received photo: refreshes 1 → 2 without a picture; with a picture; download finished;
        // original missing; a text clip across refreshes.
        // Expected exact keys: "c|false|false|1", "c|false|false|2"; "c|false|false" with a picture (both refreshes);
        // "c|false|true|2" after download; "c|true|true" when missing; text "t|false|true" for any refresh.
        val c = clip(received = notHere, id = "c")
        assertEquals("c|false|false|1", ClipPictures.reloadKey(c, 1, hasPicture = false))
        assertEquals("c|false|false|2", ClipPictures.reloadKey(c, 2, hasPicture = false))
        assertEquals("c|false|false", ClipPictures.reloadKey(c, 1, hasPicture = true))
        assertEquals("c|false|false", ClipPictures.reloadKey(c, 2, hasPicture = true))
        assertEquals("c|false|true|2", ClipPictures.reloadKey(c.copy(receivedFile = here), 2, hasPicture = false))
        assertEquals("c|true|true", ClipPictures.reloadKey(c.copy(receivedFile = here, sourceMissing = true), 2, hasPicture = false))
        val t = clip(FavoriteKind.TEXT, received = null, id = "t")
        assertEquals("t|false|true", ClipPictures.reloadKey(t, 1, hasPicture = false))
        assertEquals("t|false|true", ClipPictures.reloadKey(t, 9, hasPicture = false))
    }
}
