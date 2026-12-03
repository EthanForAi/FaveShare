package com.localpocket.shared

import com.localpocket.core.*
import com.localpocket.shared.fake.FakeCore
import com.localpocket.shared.state.ClipPictures
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import java.io.File
import java.nio.file.Files
import kotlin.test.AfterTest
import kotlin.test.BeforeTest
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertIs
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * FakeCore's clipboard sharing between two of my devices, checked against the real core
 * (lp-store clips.rs and clip_auto.rs, lp-ffi node.rs clip_content / history): received clips carry
 * fromDevice and receivedFile, have no content until downloaded, download by themselves when they
 * qualify, and show the sender's preview, also one attached after the clip.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class FakeCoreClipsTest {
    private var clock = 1_000_000L
    private lateinit var mac: FakeCore
    private lateinit var phone: FakeCore
    private val tmp: File = Files.createTempDirectory("fake-clips").toFile()
    private val png = byteArrayOf(0x89.toByte(), 'P'.code.toByte(), 'N'.code.toByte(), 'G'.code.toByte(), 1, 2, 3, 4)
    private val jpeg = byteArrayOf(0xFF.toByte(), 0xD8.toByte(), 9, 9, 9)

    @BeforeTest fun setUp() {
        CoreText.translator = { it }
        mac = FakeCore("MacBook Air", DeviceKind.MAC, seed = false, now = { clock })
        phone = FakeCore("Pixel 9", DeviceKind.ANDROID, seed = false, now = { clock })
        FakeCore.link(mac, phone)
    }
    @AfterTest fun cleanUp() { tmp.deleteRecursively() }

    /** The phone's "Download automatically": 0 = Never (only a tap downloads), -1 = Always. */
    private suspend fun phoneLimit(mb: Int) = phone.updateSettings(phone.settings().copy(phoneAutoDownloadMB = mb))

    @Test fun aPictureCopiedOnTheMacArrivesWithoutItsFileThenThePreviewThenTheFile() = runTest {
        // Case: the phone's "Download automatically" is Never; the Mac records image data at t=1,000,000 ms and
        // attaches a preview right after; the phone downloads it at t=1,060,000 ms. Clip setting: 30 minutes.
        // Expected: on the phone, the same id from "MacBook Air", receivedFile(requested=false, downloaded=false,
        // expires 2,800,000), stored as "Temporary copy expired", no source app; clipContent Unavailable; no preview
        // until the Mac attaches it, then exactly the Mac's bytes and a HistoryChanged on the phone. After the
        // download: receivedFile(true, true, 2,860,000) and clipContent a file holding the PNG bytes. On the Mac the
        // clip stays local (no fromDevice) and its content is the cached copy with the same bytes.
        val events = mutableListOf<CoreEvent>()
        phoneLimit(0)
        backgroundScope.launch(Dispatchers.Unconfined) { phone.events().collect { events.add(it) } }
        runCurrent()
        val id = mac.recordClip(NewClip(NewClip.Content.ImageData(png, "image/png"), "Preview"))!!
        val r = phone.history("").single()
        assertEquals(id, r.id)
        assertEquals(FavoriteKind.IMAGE, r.kind)
        assertEquals("MacBook Air", r.fromDevice)
        assertEquals(ReceivedFile(requested = false, downloaded = false, expiresAtMs = 2_800_000), r.receivedFile)
        assertEquals("Temporary copy expired", r.storedAs)
        assertNull(r.sourceApp)
        assertEquals(ClipContent.Unavailable, phone.clipContent(id))
        assertNull(phone.clipThumbnail(id))

        events.clear()
        mac.setClipThumbnail(id, jpeg)
        assertContentEquals(jpeg, phone.clipThumbnail(id))
        assertEquals(listOf<CoreEvent>(CoreEvent.HistoryChanged), events)

        clock = 1_060_000
        phone.downloadClip(id)
        val d = phone.history("").single()
        assertEquals(ReceivedFile(requested = true, downloaded = true, expiresAtMs = 2_860_000), d.receivedFile)
        val f = assertIs<ClipContent.File>(phone.clipContent(id))
        assertContentEquals(png, File(f.path).readBytes())

        val local = mac.history("").single()
        assertNull(local.fromDevice); assertNull(local.receivedFile)
        assertContentEquals(png, File(assertIs<ClipContent.File>(mac.clipContent(id)).path).readBytes())
    }

    @Test fun copiedTextArrivesLikeALocalCopy() = runTest {
        // Case: the Mac records the text "Gate code 4821#".
        // Expected: the phone has it from "MacBook Air" with no receivedFile and its text as content; downloadClip
        // on it fails as Invalid (not a file from another device).
        val id = mac.recordClip(NewClip(NewClip.Content.Text("Gate code 4821#"), "Notes"))!!
        val r = phone.history("").single()
        assertEquals("MacBook Air", r.fromDevice)
        assertNull(r.receivedFile)
        assertEquals(ClipContent.Text("Gate code 4821#"), phone.clipContent(id))
        assertFailsWith<CoreError.Invalid> { phone.downloadClip(id) }
    }

    @Test fun whileThePhoneIsAwayTheClipAndItsPreviewWaitAndADownloadWaitsForTheMac() = runTest {
        // Case: the phone's "Download automatically" is Never and its network is off; the Mac copies a file "menu.pdf"
        // and attaches a preview; the network comes back. Then the Mac goes offline and the phone taps download; the
        // Mac comes back.
        // Expected: nothing on the phone while away; after: the PDF with the preview; the download stays
        // requested (not downloaded, content Unavailable) while the Mac is away and is downloaded once it is back.
        val pdf = File(tmp, "menu.pdf").apply { writeBytes(byteArrayOf(1, 2, 3)) }
        phoneLimit(0)
        phone.setNetworkAllowed(false)
        val id = mac.recordClip(NewClip(NewClip.Content.File(pdf.path, false), null))!!
        mac.setClipThumbnail(id, jpeg)
        assertEquals(0, phone.history("").size)
        phone.setNetworkAllowed(true)
        val r = phone.history("").single()
        assertEquals(FavoriteKind.FILE, r.kind)
        assertEquals("menu.pdf", r.text)
        assertContentEquals(jpeg, phone.clipThumbnail(id))

        mac.setNetworkAllowed(false)
        phone.downloadClip(id)
        assertEquals(ReceivedFile(requested = true, downloaded = false, expiresAtMs = 2_800_000), phone.history("").single().receivedFile)
        assertEquals(ClipContent.Unavailable, phone.clipContent(id))
        mac.setNetworkAllowed(true)
        assertEquals(true, phone.history("").single().receivedFile?.downloaded)
        assertContentEquals(byteArrayOf(1, 2, 3), File(assertIs<ClipContent.File>(phone.clipContent(id)).path).readBytes())
    }

    @Test fun nothingIsSharedWhenClipboardSharingIsOffOrForANameOnlyFile() = runTest {
        // Case: (1) the phone turns clipboard sharing off and the Mac copies text; (2) sharing on again, the Mac copies a
        // file whose content could not be read (name only).
        // Expected: the phone's History stays empty in both cases.
        phone.updateSettings(phone.settings().copy(clipboardSync = false))
        mac.recordClip(NewClip(NewClip.Content.Text("not shared"), null))
        assertEquals(0, phone.history("").size)
        phone.updateSettings(phone.settings().copy(clipboardSync = true))
        mac.recordClip(NewClip(NewClip.Content.File(File(tmp, "locked.docx").path, true), null))
        assertEquals(0, phone.history("").size)
    }

    @Test fun aLocalFileClipShowsTheOriginalUntilItIsGoneAndRemovingNeverDeletesIt() = runTest {
        // Case: a local photo file copied on the Mac; read its content; delete the original; read again. Then a second
        // photo copied and the clip removed; then image data copied and history cleared.
        // Expected: first content is the original's path; after deleting it: Unavailable and the clip is marked
        // source missing ("Reference — source missing"). Removing the second clip leaves its original on disk; clearing
        // history deletes the cached copy of the image data.
        val photo = File(tmp, "beach.jpg").apply { writeBytes(jpeg) }
        val id = mac.recordClip(NewClip(NewClip.Content.File(photo.path, false), null))!!
        assertEquals(ClipContent.File(photo.path), mac.clipContent(id))
        photo.delete()
        assertEquals(ClipContent.Unavailable, mac.clipContent(id))
        val c = mac.history("").first { it.id == id }
        assertTrue(c.sourceMissing)
        assertEquals("Reference — source missing", c.storedAs)

        val keep = File(tmp, "keep.png").apply { writeBytes(png) }
        val id2 = mac.recordClip(NewClip(NewClip.Content.File(keep.path, false), null))!!
        mac.removeClips(listOf(id2))
        assertTrue(keep.isFile)

        val id3 = mac.recordClip(NewClip(NewClip.Content.ImageData(png, "image/png"), null))!!
        val cached = File(assertIs<ClipContent.File>(mac.clipContent(id3)).path)
        assertTrue(cached.isFile)
        mac.clearHistory()
        assertEquals(false, cached.exists())
    }

    @Test fun clipPicturesOnTheReceivingDeviceFollowTheFakeCore() = runTest {
        // Case: end to end with ClipPictures on the phone ("Download automatically" Never): the Mac copies a photo (file "file:800x600"); the phone's row
        // loads before the preview came, then after (preview "preview:240x180"); then the phone downloads it and the
        // large view loads.
        // Expected: row null, then the preview at 160×120; large after download = the file at 800×600.
        val photo = File(tmp, "photo.png").apply { writeText("file:800x600") }
        fun parse(s: String, prefix: String, max: Int): Triple<String, Int, Int>? {
            val m = Regex("^$prefix:(\\d+)x(\\d+)$").find(s) ?: return null
            val w = m.groupValues[1].toInt(); val h = m.groupValues[2].toInt(); val k = minOf(1.0, max.toDouble() / maxOf(w, h))
            return Triple(prefix, (w * k).toInt(), (h * k).toInt())
        }
        val pics = ClipPictures({ b, m -> parse(String(b), "preview", m) }, { p, m -> parse(File(p).readText(), "file", m) }, io = Dispatchers.Unconfined)
        phoneLimit(0)
        val id = mac.recordClip(NewClip(NewClip.Content.File(photo.path, false), null))!!
        val row = ClipPictures.Use.ROW
        assertNull(pics.load(phone, phone.history("").single(), 160, row))
        mac.setClipThumbnail(id, "preview:240x180".toByteArray())
        assertEquals(Triple("preview", 160, 120), pics.load(phone, phone.history("").single(), 160, row))
        phone.downloadClip(id)
        assertEquals(Triple("file", 800, 600), pics.load(phone, phone.history("").single(), 1200, ClipPictures.Use.LARGE))
    }

    // Downloading by itself (like lp-store clip_auto.rs)

    @Test fun aPictureFromTheMacDownloadsByItselfOnThePhoneAndTheMacGetsThePhonesFile() = runTest {
        // Case: default settings (phone: "Download automatically" Always); the Mac records image data at t=1,000,000
        // ms; then the phone copies a file "ticket.pdf" (4 bytes).
        // Expected: on the phone, no tap: receivedFile(true, true, 2,800,000) and content a file with the PNG bytes;
        // on the Mac, the phone's PDF arrives downloaded with its exact bytes.
        val id = mac.recordClip(NewClip(NewClip.Content.ImageData(png, "image/png"), null))!!
        val r = phone.history("").single()
        assertEquals(ReceivedFile(requested = true, downloaded = true, expiresAtMs = 2_800_000), r.receivedFile)
        assertContentEquals(png, File(assertIs<ClipContent.File>(phone.clipContent(id)).path).readBytes())
        val pdf = File(tmp, "ticket.pdf").apply { writeBytes(byteArrayOf(4, 3, 2, 1)) }
        val id2 = phone.recordClip(NewClip(NewClip.Content.File(pdf.path, false), null))!!
        val onMac = mac.history("").first { it.id == id2 }
        assertEquals(true, onMac.receivedFile?.downloaded)
        assertContentEquals(byteArrayOf(4, 3, 2, 1), File(assertIs<ClipContent.File>(mac.clipContent(id2)).path).readBytes())
    }

    @Test fun thePhoneSettingHoldsBackBiggerFilesUntilItIsRaised() = runTest {
        // Case: the phone's "Download automatically" is 5 MB; the Mac copies files of 5 MiB and 5 MiB + 1 byte; then the
        // phone picks 20 MB; then it picks 5 MB again.
        // Expected: the 5 MiB file downloads by itself, the bigger one waits (requested false, content Unavailable);
        // right after picking 20 MB it is downloaded too; going back to 5 MB keeps both downloaded.
        phoneLimit(5)
        val mib = 1_048_576
        val small = File(tmp, "small.bin").apply { writeBytes(ByteArray(5 * mib)) }
        val big = File(tmp, "big.bin").apply { writeBytes(ByteArray(5 * mib + 1)) }
        val a = mac.recordClip(NewClip(NewClip.Content.File(small.path, false), null))!!
        val b = mac.recordClip(NewClip(NewClip.Content.File(big.path, false), null))!!
        fun state(id: String) = runCatching { kotlinx.coroutines.runBlocking { phone.history("").first { it.id == id }.receivedFile } }.getOrNull()
        assertEquals(true, state(a)?.downloaded)
        assertEquals(false, state(b)?.requested)
        assertEquals(ClipContent.Unavailable, phone.clipContent(b))
        phoneLimit(20)
        assertEquals(true, state(b)?.downloaded)
        phoneLimit(5)
        assertEquals(listOf(true, true), listOf(state(a)?.downloaded, state(b)?.downloaded))
    }

    @Test fun aNeverPhoneWaitsForATapButAMacIgnoresThePhoneSetting() = runTest {
        // Case: both devices store "Download automatically" Never; the Mac copies image data; the phone copies image data.
        // Expected: on the phone the Mac's picture waits (requested false); on the Mac the phone's picture is downloaded
        // (computers ignore the phone setting).
        phoneLimit(0)
        mac.updateSettings(mac.settings().copy(phoneAutoDownloadMB = 0))
        val fromMac = mac.recordClip(NewClip(NewClip.Content.ImageData(png, "image/png"), null))!!
        val fromPhone = phone.recordClip(NewClip(NewClip.Content.ImageData(jpeg, "image/jpeg"), null))!!
        assertEquals(false, phone.history("").first { it.id == fromMac }.receivedFile?.requested)
        assertEquals(true, mac.history("").first { it.id == fromPhone }.receivedFile?.downloaded)
    }

    @Test fun whileTheMacIsAwayTheAutomaticDownloadWaitsThenFinishes() = runTest {
        // Case: the phone's network is off; the Mac copies "menu.pdf"; the network comes back while the Mac's is off;
        // then the Mac's comes back.
        // Expected: nothing while the phone is away; once both are reachable the PDF is listed and downloaded with
        // the exact bytes, without a tap.
        val pdf = File(tmp, "menu.pdf").apply { writeBytes(byteArrayOf(7, 7, 7)) }
        phone.setNetworkAllowed(false)
        val id = mac.recordClip(NewClip(NewClip.Content.File(pdf.path, false), null))!!
        assertEquals(0, phone.history("").size)
        phone.setNetworkAllowed(true)
        assertEquals(true, phone.history("").single().receivedFile?.downloaded)
        assertContentEquals(byteArrayOf(7, 7, 7), File(assertIs<ClipContent.File>(phone.clipContent(id)).path).readBytes())
    }

    @Test fun nothingDownloadsByItselfOutsideTheWindow() = runTest {
        // Case: the phone's "Download automatically" is Never; the Mac copies a picture; the clock moves 30 min + 1 ms;
        // then the phone picks Always.
        // Expected: the expired picture is never requested, even after picking Always; a tap is NotFound.
        phoneLimit(0)
        val id = mac.recordClip(NewClip(NewClip.Content.ImageData(png, "image/png"), null))!!
        clock += 30 * 60_000 + 1
        phoneLimit(-1)
        assertEquals(ReceivedFile(requested = false, downloaded = false, expiresAtMs = 2_800_000), phone.history("").single().receivedFile)
        assertFailsWith<CoreError.NotFound> { phone.downloadClip(id) }
    }
}
