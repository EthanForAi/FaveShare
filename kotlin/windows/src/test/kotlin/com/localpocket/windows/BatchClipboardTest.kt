package com.localpocket.windows

import com.localpocket.core.*
import com.localpocket.shared.fake.FakeCore
import com.localpocket.windows.platform.ClipFormats
import com.localpocket.windows.platform.ClipWrite
import com.localpocket.windows.platform.ClipboardMonitor
import com.localpocket.windows.platform.DropFiles
import com.localpocket.windows.platform.FakeSnapshot
import com.localpocket.windows.platform.MemoryClipboard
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
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * Several items sent to the PC go on the clipboard as one batch (docs/batch-clipboard.md): every file
 * in one CF_HDROP, files only, names unique; the core is told which clipboard change is its own and
 * when the clipboard changes after it; History's Copy of a sent file uses a batch too.
 */
class BatchClipboardTest {
    private val dir: File = Files.createTempDirectory("batch-win").toFile()

    private fun file(name: String, bytes: ByteArray): File =
        File(File(dir, java.util.UUID.randomUUID().toString()).apply { mkdirs() }, name).apply { writeBytes(bytes) }

    private fun png(name: String): File = File(File(dir, java.util.UUID.randomUUID().toString()).apply { mkdirs() }, name).also { f ->
        ImageIO.write(BufferedImage(6, 4, BufferedImage.TYPE_INT_RGB), "png", f)
    }

    private fun app(): Pair<TestApp, FakeCore> {
        val phone = FakeCore("Ann's iPhone", DeviceKind.IPHONE, seed = false)
        val pc = FakeCore("Ann's PC", DeviceKind.WINDOWS, seed = false)
        FakeCore.link(phone, pc)
        return TestApp(pc) to phone
    }

    private fun waitFor(what: String, ms: Long = 5000, check: () -> Boolean) = runBlocking {
        val end = System.currentTimeMillis() + ms
        while (!runCatching(check).getOrDefault(false)) {
            if (System.currentTimeMillis() > end) throw AssertionError("timed out: $what")
            delay(20)
        }
    }

    private fun send(app: TestApp, phone: FakeCore, items: List<SendItem>): SendOutcome {
        Thread.sleep(150) // the app's event collector is subscribed
        return runBlocking { phone.sendItems(app.core.deviceId, items) }
    }

    /** 2 photos + 3 documents + 1 video, and a note. */
    private fun sixAndANote(): List<SendItem> = listOf(
        SendItem(FavoriteKind.IMAGE, name = "Beach.png", mime = "image/png", path = png("Beach.png").path),
        SendItem(FavoriteKind.IMAGE, name = "Kids.png", mime = "image/png", path = png("Kids.png").path),
        SendItem(FavoriteKind.FILE, name = "Lease.pdf", path = file("Lease.pdf", "%PDF".toByteArray()).path),
        SendItem(FavoriteKind.FILE, name = "预算 表.xlsx", path = file("预算 表.xlsx", "xlsx".toByteArray()).path),
        SendItem(FavoriteKind.FILE, name = "Notes.txt", path = file("Notes.txt", "notes".toByteArray()).path),
        SendItem(FavoriteKind.VIDEO, name = "Party.mp4", path = file("Party.mp4", ByteArray(60_000) { 7 }).path),
        SendItem(FavoriteKind.TEXT, text = "Dinner at 7"),
    )

    @Test fun sixMixedFilesAreOnePasteOfFilesOnly() {
        // Case: 2 photos + 3 documents + 1 video + 1 note from the iPhone; setting on.
        // Expected: toast "7 items from Ann's iPhone · copied, ready to paste"; exactly one clipboard write
        // holding one ClipWrite.Files with the 6 files in the order sent (real names, the sent bytes) and the
        // batch marker, no image data or text; the core got the batch of 6 and the clipboard's number right after the write;
        // the watcher's poll records nothing and does not report our own write as a change (so it can't race
        // the write's report), the batch stays on the clipboard; History has 7 rows.
        val (app, phone) = app()
        val items = sixAndANote()
        assertEquals(SendOutcome.Sent(7, 0), send(app, phone, items))
        waitFor("toast") { app.env.toasts.log.contains("7 items from Ann's iPhone · copied, ready to paste") }
        val w = app.clipboard.written.single()
        assertEquals(2, w.size)
        assertEquals(ClipWrite.BatchMark, w[1])
        val paths = assertIs<ClipWrite.Files>(w[0]).paths
        assertEquals(listOf("Beach.png", "Kids.png", "Lease.pdf", "预算 表.xlsx", "Notes.txt", "Party.mp4"), paths.map { File(it).name })
        for ((p, i) in paths.zip(items)) assertTrue(File(i.path!!).readBytes().contentEquals(File(p).readBytes()), p)
        assertTrue(app.fake.clipboardLog.contains("batch 6"), "${app.fake.clipboardLog}")
        assertTrue(app.fake.clipboardLog.contains("written ${app.clipboard.seq}"), "${app.fake.clipboardLog}")
        assertEquals(emptyList(), runBlocking { app.env.clipboard.poll() })
        Thread.sleep(100)
        assertFalse(app.fake.clipboardLog.any { it.startsWith("changed") }, "${app.fake.clipboardLog}")
        assertEquals(false, app.fake.clipboardBatch?.replaced)
        waitFor("history") { app.env.history.clips.size == 7 }
        assertEquals(7, runBlocking { app.core.history("") }.size)
    }

    @Test fun theDropListHoldsEveryPathInOrder() {
        // Case: the CF_HDROP bytes built for 50 paths with spaces and Chinese characters.
        // Expected: parsing them gives the same 50 paths in the same order.
        val paths = (1..50).map { "C:\\Users\\Ann\\AppData\\Local\\FaveShare\\named\\batch-1\\家庭 照片 $it.jpg" }
        assertEquals(paths, DropFiles.parse(DropFiles.build(paths)))
    }

    @Test fun theNextCopyTellsTheCoreTheBatchLeftTheClipboard() {
        // Case: a batch of two files is on the clipboard; another app copies text; the watcher polls.
        // Expected: the core hears the new number (different from the write's) and marks the batch replaced;
        // the files are still there right away (the core deletes them 15 min later).
        val (app, phone) = app()
        send(app, phone, listOf(SendItem(FavoriteKind.FILE, name = "A.pdf", path = file("A.pdf", byteArrayOf(1)).path),
            SendItem(FavoriteKind.FILE, name = "B.pdf", path = file("B.pdf", byteArrayOf(2)).path)))
        waitFor("batch") { app.fake.clipboardBatch?.change != null }
        val files = app.fake.clipboardBatch!!.files
        app.clipboard.copy(FakeSnapshot(setOf(ClipFormats.TEXT), text = "copied elsewhere"))
        runBlocking { app.env.clipboard.poll() }
        waitFor("replaced") { app.fake.clipboardBatch?.replaced == true }
        assertTrue(app.fake.clipboardLog.contains("changed ${app.clipboard.seq}"))
        assertTrue(files.all { File(it.path).isFile })
    }

    @Test fun aChangeIsReportedWhileHistoryIsPausedAndAtStart() {
        // Case: a watcher with History off; it starts (reports the current number), then another app copies.
        // Expected: onChange gets the start number and the new one; nothing is recorded.
        val mem = MemoryClipboard()
        mem.copy(FakeSnapshot(setOf(ClipFormats.TEXT), text = "before"))
        val seen = ArrayList<Long>()
        val recorded = ArrayList<NewClip>()
        val mon = ClipboardMonitor(mem, { Settings(historyEnabled = false) }, { recorded.add(it) }, intervalMs = 10_000, tempDirs = emptyList(), onChange = { seen.add(it) })
        val scope = kotlinx.coroutines.CoroutineScope(kotlinx.coroutines.Dispatchers.Default)
        mon.start(scope)
        mem.copy(FakeSnapshot(setOf(ClipFormats.TEXT), text = "while paused"))
        runBlocking { mon.poll() }
        mon.stop()
        assertEquals(listOf(1L, 2L), seen)
        assertEquals(emptyList(), recorded)
    }

    @Test fun onePictureAloneKeepsItsImageData() {
        // Case: exactly one PNG. Expected: one write: the file "Cat.png" (from a one-file batch) and the image.
        val (app, phone) = app()
        send(app, phone, listOf(SendItem(FavoriteKind.IMAGE, name = "Cat.png", mime = "image/png", path = png("Cat.png").path)))
        waitFor("toast") { app.env.toasts.log.contains("Photo from Ann's iPhone · copied, ready to paste") }
        val w = app.clipboard.written.single()
        assertEquals(listOf("Cat.png"), assertIs<ClipWrite.Files>(w[0]).paths.map { File(it).name })
        assertIs<ClipWrite.Image>(w[1])
        assertTrue(app.fake.clipboardLog.contains("batch 1"))
    }

    @Test fun fiftyFilesPasteTogether() {
        // Case: 50 files "Doc 1.txt" … "Doc 50.txt". Expected: one write of 50 paths in order; toast "50 items…".
        val (app, phone) = app()
        send(app, phone, (1..50).map { SendItem(FavoriteKind.FILE, name = "Doc $it.txt", path = file("Doc $it.txt", "d$it".toByteArray()).path) })
        waitFor("toast", 10_000) { app.env.toasts.log.contains("50 items from Ann's iPhone · copied, ready to paste") }
        assertEquals((1..50).map { "Doc $it.txt" }, assertIs<ClipWrite.Files>(app.clipboard.written.single()[0]).paths.map { File(it).name })
    }

    @Test fun duplicateNamesGetANumber() {
        // Case: two different photos called "IMG_0001.JPG" and "Scan.pdf" twice.
        // Expected: "IMG_0001.JPG", "IMG_0001 2.JPG", "Scan.pdf", "Scan 2.pdf", each with its own bytes.
        val (app, phone) = app()
        send(app, phone, listOf(
            SendItem(FavoriteKind.IMAGE, name = "IMG_0001.JPG", path = file("IMG_0001.JPG", "one".toByteArray()).path),
            SendItem(FavoriteKind.IMAGE, name = "IMG_0001.JPG", path = file("IMG_0001.JPG", "two".toByteArray()).path),
            SendItem(FavoriteKind.FILE, name = "Scan.pdf", path = file("Scan.pdf", "s1".toByteArray()).path),
            SendItem(FavoriteKind.FILE, name = "Scan.pdf", path = file("Scan.pdf", "s2".toByteArray()).path)))
        waitFor("toast") { app.env.toasts.log.contains("4 items from Ann's iPhone · copied, ready to paste") }
        val paths = assertIs<ClipWrite.Files>(app.clipboard.written.single()[0]).paths
        assertEquals(listOf("IMG_0001.JPG", "IMG_0001 2.JPG", "Scan.pdf", "Scan 2.pdf"), paths.map { File(it).name })
        assertEquals("two", File(paths[1]).readText())
        assertEquals("s2", File(paths[3]).readText())
    }

    @Test fun settingOffMakesNoBatch() {
        // Case: the setting is off; two files are sent.
        // Expected: no write, no batch asked for; toast "2 items from Ann's iPhone are in History".
        val (app, phone) = app()
        runBlocking { app.core.updateSettings(app.core.settings().copy(sentToClipboard = false)) }
        send(app, phone, listOf(SendItem(FavoriteKind.FILE, name = "A.pdf", path = file("A.pdf", byteArrayOf(1)).path),
            SendItem(FavoriteKind.FILE, name = "B.pdf", path = file("B.pdf", byteArrayOf(2)).path)))
        waitFor("toast") { app.env.toasts.log.contains("2 items from Ann's iPhone are in History") }
        assertEquals(emptyList(), app.clipboard.written)
        assertFalse(app.fake.clipboardLog.any { it.startsWith("batch") })
        assertNull(app.fake.clipboardBatch)
    }

    @Test fun historyCopyOfASentFileIsANewBatch() {
        // Case: a batch of two files arrives; then the user copies "B.pdf" again from History.
        // Expected: a second write with just B.pdf from a new one-file batch (the earlier one is replaced),
        // the core recorded that write; toast "Copied “B.pdf”. Paste it anywhere."
        val (app, phone) = app()
        send(app, phone, listOf(SendItem(FavoriteKind.FILE, name = "A.pdf", path = file("A.pdf", byteArrayOf(1)).path),
            SendItem(FavoriteKind.FILE, name = "B.pdf", path = file("B.pdf", byteArrayOf(2)).path)))
        waitFor("batch") { app.fake.clipboardBatch?.change != null }
        waitFor("history") { app.env.history.clips.size == 2 }
        val b = app.env.history.clips.first { it.text == "B.pdf" }
        runBlocking { app.env.history.copy(b) }
        assertEquals(2, app.clipboard.written.size)
        assertEquals(listOf("B.pdf"), assertIs<ClipWrite.Files>(app.clipboard.written.last()[0]).paths.map { File(it).name })
        assertEquals(1, app.fake.clipboardBatch?.files?.size)
        assertEquals(app.clipboard.seq, app.fake.clipboardBatch?.change)
        assertTrue(app.env.toasts.log.contains("Copied “B.pdf”. Paste it anywhere."))
    }

    @Test fun teammatesCannotSendSoNothingGoesOnTheClipboard() {
        // Case: a phone that is not linked as one of my devices (a teammate's, or no group) tries to send.
        // Expected: the send doesn't go through (the fake has no route to a device outside my devices; the
        // real receiver refuses with not_yours, lp-node tests/send.rs); nothing written, no batch.
        val stranger = FakeCore("Bob's Pixel", DeviceKind.ANDROID, seed = false)
        val app = TestApp(FakeCore("Ann's PC", DeviceKind.WINDOWS, seed = false))
        Thread.sleep(150)
        val out = runCatching { runBlocking { stranger.sendItems(app.core.deviceId, listOf(SendItem(FavoriteKind.FILE, name = "A.pdf", path = file("A.pdf", byteArrayOf(1)).path))) } }
        assertTrue(out.getOrNull() !is SendOutcome.Sent, "$out")
        Thread.sleep(200)
        assertEquals(emptyList(), app.clipboard.written)
        assertNull(app.fake.clipboardBatch)
    }

    // Sent one at a time (sends within a minute join the batch on the clipboard)

    private fun photo(name: String) = SendItem(FavoriteKind.IMAGE, name = name, mime = "image/png", path = png(name).path)
    private fun lastFiles(app: TestApp) = app.clipboard.written.last().filterIsInstance<ClipWrite.Files>().single().paths.map { File(it).name }

    @Test fun twoPhotosSentOneAtATimePasteTogether() {
        // Case: the phone shares one photo, then another a moment later (a share sheet that takes one photo
        // per share).
        // Expected: the first write is "Beach.png" with its image data; the second write holds both files
        // "Beach.png", "Kids.png" in that order, no image data (several files: files only), with the batch
        // marker; the core joined 1 to 2 and recorded the second write's number; the watcher reports
        // neither write as a change; toast "2 items from Ann's iPhone · copied, ready to paste".
        val (app, phone) = app()
        send(app, phone, listOf(photo("Beach.png")))
        waitFor("first") { app.env.toasts.log.contains("Photo from Ann's iPhone · copied, ready to paste") }
        assertIs<ClipWrite.Image>(app.clipboard.written.last()[1])
        runBlocking { app.env.clipboard.poll() }
        send(app, phone, listOf(photo("Kids.png")))
        waitFor("second") { app.env.toasts.log.contains("2 items from Ann's iPhone · copied, ready to paste") }
        assertEquals(listOf("Beach.png", "Kids.png"), lastFiles(app))
        assertFalse(app.clipboard.written.last().any { it is ClipWrite.Image })
        assertTrue(ClipWrite.BatchMark in app.clipboard.written.last())
        assertTrue(app.fake.clipboardLog.contains("joined 1 to 2"), "${app.fake.clipboardLog}")
        waitFor("written") { app.fake.clipboardBatch?.change == app.clipboard.seq }
        runBlocking { app.env.clipboard.poll() }
        Thread.sleep(100)
        assertFalse(app.fake.clipboardLog.any { it.startsWith("changed") }, "${app.fake.clipboardLog}")
        assertEquals(false, app.fake.clipboardBatch?.replaced)
    }

    @Test fun threeSendsAddUpAndSameNamesGetANumber() {
        // Case: one-photo shares "IMG_0001.png", "IMG_0001.png" (another photo), "Kids.png", then two documents.
        // Expected: the last write holds 5 files from one folder: "IMG_0001.png", "IMG_0001 2.png", "Kids.png",
        // "Lease.pdf", "Notes.txt"; toast "5 items from Ann's iPhone · copied, ready to paste".
        val (app, phone) = app()
        send(app, phone, listOf(photo("IMG_0001.png")))
        waitFor("1") { app.clipboard.written.size == 1 }
        send(app, phone, listOf(photo("IMG_0001.png")))
        waitFor("2") { app.clipboard.written.size == 2 }
        send(app, phone, listOf(photo("Kids.png")))
        waitFor("3") { app.clipboard.written.size == 3 }
        send(app, phone, listOf(SendItem(FavoriteKind.FILE, name = "Lease.pdf", path = file("Lease.pdf", "%PDF".toByteArray()).path),
            SendItem(FavoriteKind.FILE, name = "Notes.txt", path = file("Notes.txt", "n".toByteArray()).path)))
        waitFor("toast") { app.env.toasts.log.contains("5 items from Ann's iPhone · copied, ready to paste") }
        assertEquals(listOf("IMG_0001.png", "IMG_0001 2.png", "Kids.png", "Lease.pdf", "Notes.txt"), lastFiles(app))
        val paths = app.clipboard.written.last().filterIsInstance<ClipWrite.Files>().single().paths
        assertEquals(1, paths.map { File(it).parent }.toSet().size)
    }

    @Test fun aSendAfterTheMinuteStartsANewBatch() {
        // Case: the join window is over (shortened to 0 ms here) when the second photo arrives.
        // Expected: the second write holds only "Kids.png" with its image data; "batch 1" twice, no "joined";
        // both toasts "Photo from Ann's iPhone · copied, ready to paste".
        val (app, phone) = app()
        app.fake.clipboardJoinMs = 0
        send(app, phone, listOf(photo("Beach.png")))
        waitFor("1") { app.clipboard.written.size == 1 }
        send(app, phone, listOf(photo("Kids.png")))
        waitFor("2") { app.clipboard.written.size == 2 }
        assertEquals(listOf("Kids.png"), lastFiles(app))
        assertIs<ClipWrite.Image>(app.clipboard.written.last()[1])
        assertEquals(2, app.fake.clipboardLog.count { it == "batch 1" }, "${app.fake.clipboardLog}")
        assertFalse(app.fake.clipboardLog.any { it.startsWith("joined") })
        waitFor("toasts") { app.env.toasts.log.count { it == "Photo from Ann's iPhone · copied, ready to paste" } == 2 }
    }

    @Test fun aCopyInAnotherAppInBetweenStartsANewBatch() {
        // Case: one photo arrives, another app copies text (the watcher polls), the next photo arrives
        // within the minute.
        // Expected: the copy is reported and ends the first batch; the next write holds only "Kids.png".
        val (app, phone) = app()
        send(app, phone, listOf(photo("Beach.png")))
        waitFor("1") { app.fake.clipboardBatch?.change != null }
        app.clipboard.copy(FakeSnapshot(setOf(ClipFormats.TEXT), text = "copied elsewhere"))
        runBlocking { app.env.clipboard.poll() }
        waitFor("replaced") { app.fake.clipboardBatch?.replaced == true }
        send(app, phone, listOf(photo("Kids.png")))
        waitFor("2") { app.clipboard.written.size == 2 }
        assertEquals(listOf("Kids.png"), lastFiles(app))
        assertFalse(app.fake.clipboardLog.any { it.startsWith("joined") }, "${app.fake.clipboardLog}")
    }

    @Test fun aTextSentInBetweenEndsTheBatch() {
        // Case: a photo arrives, then a text sent from the phone (FaveShare writes the text, without the
        // batch marker), the watcher polls, then another photo within the minute.
        // Expected: the text write is reported as a change and ends the first batch; the last write holds
        // only "Kids.png".
        val (app, phone) = app()
        send(app, phone, listOf(photo("Beach.png")))
        waitFor("1") { app.fake.clipboardBatch?.change != null }
        send(app, phone, listOf(SendItem(FavoriteKind.TEXT, text = "Dinner at 7")))
        waitFor("text") { app.clipboard.written.size == 2 }
        assertEquals(listOf<ClipWrite>(ClipWrite.Text("Dinner at 7")), app.clipboard.written.last())
        runBlocking { app.env.clipboard.poll() }
        waitFor("replaced") { app.fake.clipboardBatch?.replaced == true }
        assertTrue(app.fake.clipboardLog.contains("changed ${app.clipboard.seq}"))
        send(app, phone, listOf(photo("Kids.png")))
        waitFor("3") { app.clipboard.written.size == 3 }
        assertEquals(listOf("Kids.png"), lastFiles(app))
    }

    @Test fun historyCopyNeverJoinsAndIsNeverJoined() {
        // Case: a photo arrives; within the minute the user copies it again from History; then another photo.
        // Expected: the History copy is a fresh one-file batch ("batch 1" twice); the next send doesn't join
        // it: the last write holds only "Kids.png"; no "joined".
        val (app, phone) = app()
        send(app, phone, listOf(photo("Beach.png")))
        waitFor("1") { app.fake.clipboardBatch?.change != null }
        waitFor("history") { app.env.history.clips.size == 1 }
        runBlocking { app.env.history.copy(app.env.history.clips.single()) }
        assertEquals(listOf("Beach.png"), lastFiles(app))
        assertEquals(2, app.fake.clipboardLog.count { it == "batch 1" }, "${app.fake.clipboardLog}")
        send(app, phone, listOf(photo("Kids.png")))
        waitFor("3") { app.clipboard.written.size == 3 }
        assertEquals(listOf("Kids.png"), lastFiles(app))
        assertFalse(app.fake.clipboardLog.any { it.startsWith("joined") }, "${app.fake.clipboardLog}")
    }

    @Test fun onlyBatchWritesCarryTheBatchMarker() {
        // Case: the in-memory clipboard gets a text write, then files with the batch marker, then a text again.
        // Expected: holdsOwnBatch is false, true, false.
        val mem = MemoryClipboard()
        mem.write(listOf(ClipWrite.Text("hello")))
        assertFalse(mem.holdsOwnBatch())
        mem.write(listOf(ClipWrite.Files(listOf("C:\\a.pdf")), ClipWrite.BatchMark))
        assertTrue(mem.holdsOwnBatch())
        mem.write(listOf(ClipWrite.Text("again")))
        assertFalse(mem.holdsOwnBatch())
    }
}
