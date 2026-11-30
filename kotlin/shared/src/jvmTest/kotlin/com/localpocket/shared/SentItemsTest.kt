package com.localpocket.shared

import com.localpocket.core.*
import com.localpocket.shared.fake.FakeCore
import com.localpocket.shared.state.SentItems
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.filterIsInstance
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import java.io.File
import java.nio.file.Files
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertIs
import kotlin.test.assertTrue

/** "Send to …" in FakeCore (lp-node send.rs rules) and the receiving side's rule and words (protocol-send §8). */
class SentItemsTest {
    private val dir: File = Files.createTempDirectory("sent-items").toFile()
    private fun file(name: String, size: Int = 1000) = File(dir, name).apply { writeBytes(ByteArray(size) { (it % 7).toByte() }) }

    private fun pair(): Pair<FakeCore, FakeCore> {
        val phone = FakeCore("Ann's Pixel", DeviceKind.ANDROID, seed = false)
        val pc = FakeCore("Ann's PC", DeviceKind.WINDOWS, seed = false)
        FakeCore.link(phone, pc)
        return phone to pc
    }

    private suspend fun FakeCore.sendAndWait(to: FakeCore, items: List<SendItem>, progress: ((Long, Long) -> Unit)? = null): Pair<SendOutcome, CoreEvent.SentItemsArrived> = kotlinx.coroutines.coroutineScope {
        val ev = async(Dispatchers.Default) { withTimeout(5000) { to.events().filterIsInstance<CoreEvent.SentItemsArrived>().first() } }
        delay(50)
        val out = sendItems(to.deviceId, items, progress)
        out to ev.await()
    }

    // MARK: FakeCore sending

    @Test fun targetsAreMyOtherDeviceOnlyComputersFirst() = runBlocking {
        // Case: Ann's Pixel linked with Ann's PC, plus a teammate (Cy) with a Mac; then the PC's network goes off.
        // Expected: the phone's targets are only Ann's PC (WINDOWS, online); the teammate's Mac never appears;
        // with the PC off the network it stays listed but not online (no "Nearby").
        val (phone, pc) = pair()
        phone.addTeammate("Cy", "Cy's Mac" to DeviceKind.MAC)
        assertEquals(listOf(SendTarget(pc.deviceId, "Ann's PC", DeviceKind.WINDOWS, online = true)), phone.sendTargets())
        pc.setNetworkAllowed(false)
        assertEquals(listOf(SendTarget(pc.deviceId, "Ann's PC", DeviceKind.WINDOWS, online = false)), phone.sendTargets())
    }

    @Test fun noGroupOrRemovedMeansNoTargets() = runBlocking {
        // Case: a phone with no group; then a linked phone removed by the PC.
        // Expected: no targets in both cases; sending from the removed phone throws NotMember.
        assertEquals(emptyList(), FakeCore("Solo", DeviceKind.ANDROID, seed = false, hasGroup = false).sendTargets())
        val (phone, pc) = pair()
        pc.removeMember(phone.deviceId)
        assertEquals(emptyList(), phone.sendTargets())
        assertFailsWith<CoreError.NotMember> { phone.sendItems(pc.deviceId, listOf(SendItem(FavoriteKind.TEXT, text = "hi"))) }
        Unit
    }

    @Test fun sendAPictureAndALinkArrivesAsSentHistoryWithoutExpiry() = runBlocking {
        // Case: the phone sends "Beach.jpg" (3000 bytes, with a preview) and a link, with a progress callback.
        // Expected: Sent(2, 0); progress ends (3000, 3000); the PC hears SentItemsArrived(phone id, "Ann's Pixel",
        // [picture, link]); both History entries are sent, "From" Ann's Pixel; the picture is downloaded with
        // expiresAtMs 0, keeps its name, preview and bytes; the link is text; the phone's own History is untouched.
        val (phone, pc) = pair()
        val pic = file("Beach.jpg", 3000)
        val ticks = ArrayList<Pair<Long, Long>>()
        val (out, ev) = phone.sendAndWait(pc, listOf(
            SendItem(FavoriteKind.IMAGE, name = "Beach.jpg", mime = "image/jpeg", path = pic.path, thumb = byteArrayOf(1, 2)),
            SendItem(FavoriteKind.LINK, text = "https://example.com"),
        )) { d, t -> ticks.add(d to t) }
        assertEquals(SendOutcome.Sent(2, 0), out)
        assertEquals(3000L to 3000L, ticks.last())
        assertEquals(phone.deviceId, ev.fromDeviceId)
        assertEquals("Ann's Pixel", ev.fromName)
        val h = pc.history("").associateBy { it.id }
        val img = h.getValue(ev.clipIds[0])
        assertEquals(FavoriteKind.IMAGE, img.kind)
        assertEquals("Beach.jpg", img.text)
        assertEquals(true, img.sent)
        assertEquals("Ann's Pixel", img.fromDevice)
        assertEquals(ReceivedFile(requested = true, downloaded = true, expiresAtMs = 0), img.receivedFile)
        assertTrue(byteArrayOf(1, 2).contentEquals(pc.clipThumbnail(img.id)))
        val content = assertIs<ClipContent.File>(pc.clipContent(img.id))
        assertTrue(pic.readBytes().contentEquals(File(content.path).readBytes()))
        val link = h.getValue(ev.clipIds[1])
        assertEquals(FavoriteKind.LINK, link.kind)
        assertEquals(true, link.sent)
        assertEquals(null, link.receivedFile)
        assertEquals(emptyList(), phone.history(""))
    }

    @Test fun refusalsAndErrors() = runBlocking {
        // Case: (1) the PC has History off; (2) the file was deleted before sending; (3) the phone is off Wi-Fi;
        // (4) an unknown target id; (5) an empty send.
        // Expected: (1) Refused(HISTORY_OFF) and nothing in the PC's History; (2) SourceMissing; (3) NetworkNotAllowed;
        // (4) NotFound; (5) Invalid.
        val (phone, pc) = pair()
        pc.updateSettings(pc.settings().copy(historyEnabled = false))
        assertEquals(SendOutcome.Refused(SendRefusal.HISTORY_OFF), phone.sendItems(pc.deviceId, listOf(SendItem(FavoriteKind.TEXT, text = "x"))))
        assertEquals(emptyList(), pc.history(""))
        pc.updateSettings(pc.settings().copy(historyEnabled = true))
        val gone = file("gone.png").also { it.delete() }
        assertFailsWith<CoreError.SourceMissing> { phone.sendItems(pc.deviceId, listOf(SendItem(FavoriteKind.IMAGE, path = gone.path))) }
        assertFailsWith<CoreError.NotFound> { phone.sendItems("nobody", listOf(SendItem(FavoriteKind.TEXT, text = "x"))) }
        assertFailsWith<CoreError.Invalid> { phone.sendItems(pc.deviceId, emptyList()) }
        phone.setNetworkAllowed(false)
        assertFailsWith<CoreError.NetworkNotAllowed> { phone.sendItems(pc.deviceId, listOf(SendItem(FavoriteKind.TEXT, text = "x"))) }
        Unit
    }

    @Test fun sentItemsAreNotPassedOnAndFollowHistoryLimits() = runBlocking {
        // Case: the PC (clipboard sharing on) gets a note sent from the phone; then Save to Favorites from it,
        // then Clear History on the PC.
        // Expected: the note is not offered back to the phone (its History stays empty); Save to Favorites makes a
        // TEXT favorite with the note; Clear removes the sent entry like any other.
        val (phone, pc) = pair()
        val (_, ev) = phone.sendAndWait(pc, listOf(SendItem(FavoriteKind.TEXT, text = "Dinner at 7")))
        assertEquals(emptyList(), phone.history(""))
        val saved = pc.favoriteFromHistory(ev.clipIds.single())
        assertEquals("Dinner at 7", pc.favorite(saved.favoriteId).body)
        assertEquals(true, pc.history("").single().favorited)
        pc.clearHistory()
        assertEquals(emptyList(), pc.history(""))
    }

    @Test fun saveToFavoritesFromASentFile() = runBlocking {
        // Case: the phone sends "Report.pdf"; the PC saves it to Favorites.
        // Expected: a FILE favorite titled "Report.pdf", stored here.
        val (phone, pc) = pair()
        val (_, ev) = phone.sendAndWait(pc, listOf(SendItem(FavoriteKind.FILE, name = "Report.pdf", path = file("Report.pdf").path)))
        val s = pc.favorite(pc.favoriteFromHistory(ev.clipIds.single()).favoriteId).summary
        assertEquals(FavoriteKind.FILE, s.kind)
        assertEquals("Report.pdf", s.title)
        assertEquals(AssetLocalState.LOCAL, s.localState)
    }

    @Test fun settingDefaultsOn() = runBlocking {
        // Case: a fresh fake's settings, then turning the switch off.
        // Expected: sentToClipboard true by default; false after the update.
        val c = FakeCore("PC", DeviceKind.WINDOWS, seed = false)
        assertEquals(true, c.settings().sentToClipboard)
        c.updateSettings(c.settings().copy(sentToClipboard = false))
        assertEquals(false, c.settings().sentToClipboard)
    }

    // MARK: The clipboard rule

    private suspend fun arrived(items: List<SendItem>): Pair<FakeCore, List<HistoryClip>> {
        val (phone, pc) = pair()
        val (_, ev) = phone.sendAndWait(pc, items)
        return pc to SentItems.load(pc, ev.clipIds)
    }

    @Test fun onlyTextsAreJoinedWithANewline() = runBlocking {
        // Case: a note and a link sent together; a single link alone.
        // Expected: Text("Dinner at 7\nhttps://example.com", isLink = false); the single link: Text(url, isLink = true).
        val (pc, clips) = arrived(listOf(SendItem(FavoriteKind.TEXT, text = "Dinner at 7"), SendItem(FavoriteKind.LINK, text = "https://example.com")))
        assertEquals(SentItems.Plan.Text("Dinner at 7\nhttps://example.com", false), SentItems.plan(pc, clips))
        val (pc2, one) = arrived(listOf(SendItem(FavoriteKind.LINK, text = "https://example.com")))
        assertEquals(SentItems.Plan.Text("https://example.com", true), SentItems.plan(pc2, one))
    }

    @Test fun onePictureAloneIsThePicture() = runBlocking {
        // Case: exactly one picture.
        // Expected: Picture with the received file's path (same bytes), name "Cat.png" and its mime.
        val pic = file("Cat.png")
        val (pc, clips) = arrived(listOf(SendItem(FavoriteKind.IMAGE, name = "Cat.png", mime = "image/png", path = pic.path)))
        val p = assertIs<SentItems.Plan.Picture>(SentItems.plan(pc, clips))
        assertEquals("Cat.png", p.name)
        assertEquals("image/png", p.mime)
        assertTrue(pic.readBytes().contentEquals(File(p.path).readBytes()))
    }

    @Test fun anythingElseIsAllTheFilesWithoutTheTexts() = runBlocking {
        // Case: a picture plus a note; two pictures; a video alone.
        // Expected: Files with only the picture (the note is left out); Files with both pictures in order; Files with the video.
        val (pc, a) = arrived(listOf(SendItem(FavoriteKind.IMAGE, name = "A.png", path = file("A.png").path), SendItem(FavoriteKind.TEXT, text = "note")))
        assertEquals(listOf("A.png"), assertIs<SentItems.Plan.Files>(SentItems.plan(pc, a)).files.map { it.name })
        val (pc2, b) = arrived(listOf(SendItem(FavoriteKind.IMAGE, name = "A.png", path = file("A.png").path), SendItem(FavoriteKind.IMAGE, name = "B.png", path = file("B.png").path)))
        assertEquals(listOf("A.png", "B.png"), assertIs<SentItems.Plan.Files>(SentItems.plan(pc2, b)).files.map { it.name })
        val (pc3, v) = arrived(listOf(SendItem(FavoriteKind.VIDEO, name = "Clip.mp4", mime = "video/mp4", path = file("Clip.mp4").path)))
        assertEquals(listOf("Clip.mp4"), assertIs<SentItems.Plan.Files>(SentItems.plan(pc3, v)).files.map { it.name })
    }

    @Test fun removedEntriesAreSkippedAndNothingIsLeft() = runBlocking {
        // Case: a picture arrives and is removed from History before the clipboard is written; an empty list.
        // Expected: load() returns no clips; the plan is Nothing for both.
        val (phone, pc) = pair()
        val (_, ev) = phone.sendAndWait(pc, listOf(SendItem(FavoriteKind.IMAGE, name = "A.png", path = file("A.png").path)))
        pc.removeClips(ev.clipIds)
        assertEquals(emptyList(), SentItems.load(pc, ev.clipIds))
        assertEquals(SentItems.Plan.Nothing, SentItems.plan(pc, emptyList()))
    }

    // MARK: Toast words

    private fun clip(kind: FavoriteKind) = HistoryClip("id", kind, "x", null, 0, null, "", false, false, false, sent = true)
    private val t: (String) -> String = { it }
    private val f: (String, Array<Any>) -> String = { k, a -> CoreText.format(k, *a) }

    @Test fun toastWords() {
        // Case: one item of each kind copied; one photo with the setting off; three items copied and not copied.
        // Expected: "Photo/Video/File/Text/Link from Ann's Pixel · copied, ready to paste" (code → Text);
        // "Photo from Ann's Pixel is in History"; "3 items from Ann's Pixel · copied, ready to paste";
        // "3 items from Ann's Pixel are in History".
        val from = "Ann's Pixel"
        for ((k, w) in listOf(FavoriteKind.IMAGE to "Photo", FavoriteKind.VIDEO to "Video", FavoriteKind.FILE to "File",
            FavoriteKind.TEXT to "Text", FavoriteKind.CODE to "Text", FavoriteKind.LINK to "Link")) {
            assertEquals("$w from Ann's Pixel · copied, ready to paste", SentItems.toast(listOf(clip(k)), 1, from, true, t, f))
        }
        assertEquals("Photo from Ann's Pixel is in History", SentItems.toast(listOf(clip(FavoriteKind.IMAGE)), 1, from, false, t, f))
        val three = List(3) { clip(FavoriteKind.TEXT) }
        assertEquals("3 items from Ann's Pixel · copied, ready to paste", SentItems.toast(three, 3, from, true, t, f))
        assertEquals("3 items from Ann's Pixel are in History", SentItems.toast(three, 3, from, false, t, f))
    }
}
