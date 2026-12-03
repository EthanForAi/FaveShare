package com.localpocket.core

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.mapNotNull
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import java.io.File
import java.nio.file.Files
import java.util.Collections
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotNull
import kotlin.test.assertTrue

/**
 * "Send to …" (docs/protocol-send.md) through RustFaveCore with two (or three) REAL Rust cores
 * on this Mac (JNA, temp folders, testMode). Never touches the user's data.
 */
class RealCoreSendTest {
    private val dirs = ArrayList<File>()
    private val cores = ArrayList<RustFaveCore>()

    private fun tempDir(name: String): File = Files.createTempDirectory("lp-send-$name-").toFile().also { dirs.add(it) }

    private fun start(name: String, kind: DeviceKind): RustFaveCore {
        val profile = if (kind == DeviceKind.ANDROID) RustFaveCore.Profile.PHONE else RustFaveCore.Profile.DESKTOP
        return RustFaveCore.start(tempDir(name), name, kind, MemorySecretStore(), profile, RustFaveCore.Options(networkAllowed = true, testMode = true))
            .also { cores.add(it) }
    }

    @AfterTest
    fun tearDown() = runBlocking {
        for (c in cores) runCatching { c.shutdown() }
        dirs.forEach { it.deleteRecursively() }
    }

    private suspend fun waitUntil(what: String, seconds: Long = 20, check: suspend () -> Boolean) {
        val deadline = System.currentTimeMillis() + seconds * 1000
        while (!check()) {
            if (System.currentTimeMillis() > deadline) throw AssertionError("timed out waiting for $what")
            delay(50)
        }
    }

    private suspend fun peerOf(c: RustFaveCore): PeerEndpoint {
        val info = assertNotNull(c.discoveryInfo())
        val t = info.txt
        return PeerEndpoint("127.0.0.1", info.port, t["n"] ?: "", DeviceKind.entries.firstOrNull { it.wireName == t["k"] } ?: DeviceKind.OTHER,
            t["c"], t["g"], info.instanceName, t["i"] == "1", t["s"], t["j"] == "1")
    }

    private suspend fun <T : Any> RustFaveCore.next(seconds: Long = 20, start: suspend () -> Unit, pick: suspend (CoreEvent) -> T?): T = coroutineScope {
        val got = async(Dispatchers.Default) { withTimeout(seconds * 1000) { events().mapNotNull(pick).first() } }
        delay(200)
        start()
        got.await()
    }

    /** Ann's PC (Windows) and Ann's Pixel (Android): one person, both online. */
    private suspend fun pair(): Pair<RustFaveCore, RustFaveCore> {
        val pc = start("Ann's PC", DeviceKind.WINDOWS)
        val phone = start("Ann's Pixel", DeviceKind.ANDROID)
        pc.createGroup(GroupSecret.random(), "Ann")
        pc.peersChanged(listOf(peerOf(phone)))
        waitUntil("phone nearby") { pc.nearbyDevices().isNotEmpty() }
        val near = pc.nearbyDevices().single()
        val got = phone.next(start = { pc.invite(near.id, mine = true) }) { (it as? CoreEvent.InviteReceived) }
        phone.answerInvite(got.invite.id, true, null)
        phone.peersChanged(listOf(peerOf(pc)))
        waitUntil("both online") { pc.syncStatus().onlinePeers == 1 && phone.syncStatus().onlinePeers == 1 }
        // What DNS-SD would show now that the phone is in the group (its TXT carries the group tag).
        pc.peersChanged(listOf(peerOf(phone)))
        return pc to phone
    }

    private fun picture(name: String, size: Int): File =
        File(tempDir("src"), name).apply { writeBytes(ByteArray(size) { (it % 251).toByte() }) }

    @Test
    fun androidSendsAPictureAndALinkToTheWindowsPcAndThePcSendsTextBack() = runBlocking {
        // Case: Ann's Pixel lists its targets and sends a 600 000-byte picture (with a preview)
        // and a link to Ann's PC, with a progress callback; the PC then sends a note back.
        // Expected: the phone's only target is the PC (WINDOWS, online, name "Ann's PC"); the
        // outcome is Sent(2, 0); progress ends at (600000, 600000) and never goes down; the PC
        // hears SentItemsArrived(phone id, "Ann's Pixel", 2 clip ids, picture first); its History
        // shows both as sent, "From" Ann's Pixel; the picture is downloaded with no expiry
        // (expiresAtMs 0), keeps its name, preview and bytes (clipContent → File); the link is
        // text. Back: the phone's target is the PC's id; Sent(1, 0); the phone hears the
        // arrival and its History has the note as sent from "Ann's PC" with no receivedFile.
        val (pc, phone) = pair()
        val targets = phone.sendTargets()
        assertEquals(1, targets.size)
        assertEquals(pc.deviceId, targets[0].deviceId)
        assertEquals("Ann's PC", targets[0].name)
        assertEquals(DeviceKind.WINDOWS, targets[0].kind)
        assertEquals(true, targets[0].online)

        val pic = picture("Screenshot_20261130.png", 600_000)
        val thumb = byteArrayOf(0xFF.toByte(), 0xD8.toByte(), 0xFF.toByte(), 0xD9.toByte())
        val ticks = Collections.synchronizedList(ArrayList<Pair<Long, Long>>())
        lateinit var out: SendOutcome
        val arrival = pc.next(start = {
            out = phone.sendItems(pc.deviceId, listOf(
                SendItem(FavoriteKind.IMAGE, name = pic.name, mime = "image/png", path = pic.path, thumb = thumb),
                SendItem(FavoriteKind.LINK, text = "https://example.com/recipe"),
            )) { d, t -> ticks.add(d to t) }
        }) { it as? CoreEvent.SentItemsArrived }
        assertEquals(SendOutcome.Sent(2, 0), out)
        assertEquals(600_000L to 600_000L, ticks.last())
        assertTrue(ticks.zipWithNext().all { (a, b) -> b.first >= a.first }, "progress never goes down: $ticks")
        assertEquals(phone.deviceId, arrival.fromDeviceId)
        assertEquals("Ann's Pixel", arrival.fromName)
        assertEquals(2, arrival.clipIds.size)

        val h = pc.history("")
        val img = h.single { it.id == arrival.clipIds[0] }
        assertEquals(FavoriteKind.IMAGE, img.kind)
        assertEquals("Screenshot_20261130.png", img.text)
        assertEquals(true, img.sent)
        assertEquals("Ann's Pixel", img.fromDevice)
        assertEquals(ReceivedFile(requested = true, downloaded = true, expiresAtMs = 0), img.receivedFile?.copy(requested = true))
        assertEquals(true, img.receivedFile?.downloaded)
        assertEquals(0L, img.receivedFile?.expiresAtMs)
        assertTrue(thumb.contentEquals(pc.clipThumbnail(img.id)))
        val content = pc.clipContent(img.id) as ClipContent.File
        assertTrue(content.path.endsWith("Screenshot_20261130.png"), content.path)
        assertTrue(pic.readBytes().contentEquals(File(content.path).readBytes()))
        val link = h.single { it.id == arrival.clipIds[1] }
        assertEquals(FavoriteKind.LINK, link.kind)
        assertEquals("https://example.com/recipe", link.text)
        assertEquals(true, link.sent)
        assertEquals(ClipContent.Text("https://example.com/recipe"), pc.clipContent(link.id))

        // Back the other way: Windows → Android.
        assertEquals(listOf(phone.deviceId), pc.sendTargets().map { it.deviceId })
        assertEquals(DeviceKind.ANDROID, pc.sendTargets().single().kind)
        lateinit var back: SendOutcome
        val home = phone.next(start = { back = pc.sendItems(phone.deviceId, listOf(SendItem(FavoriteKind.TEXT, text = "Dinner at 7"))) }) { it as? CoreEvent.SentItemsArrived }
        assertEquals(SendOutcome.Sent(1, 0), back)
        assertEquals("Ann's PC", home.fromName)
        val note = phone.history("").single { it.id == home.clipIds.single() }
        assertEquals("Dinner at 7", note.text)
        assertEquals(true, note.sent)
        assertEquals("Ann's PC", note.fromDevice)
        assertEquals(null, note.receivedFile)
    }

    @Test
    fun saveToFavoritesFromASentPicture() = runBlocking {
        // Case: the phone sends "Beach.jpg" to the PC; the PC saves that History entry to Favorites.
        // Expected: the favorite is an IMAGE titled "Beach.jpg" whose file has the same bytes; the
        // History entry is marked favorited.
        val (pc, phone) = pair()
        val pic = picture("Beach.jpg", 40_000)
        val arrival = pc.next(start = { phone.sendItems(pc.deviceId, listOf(SendItem(FavoriteKind.IMAGE, name = "Beach.jpg", mime = "image/jpeg", path = pic.path))) }) { it as? CoreEvent.SentItemsArrived }
        val saved = pc.favoriteFromHistory(arrival.clipIds.single())
        val fav = pc.favorite(saved.favoriteId)
        assertEquals(FavoriteKind.IMAGE, fav.summary.kind)
        assertEquals("Beach.jpg", fav.summary.title)
        assertTrue(pic.readBytes().contentEquals(File(assertNotNull(pc.filePath(saved.favoriteId))).readBytes()))
        waitUntil("favorited") { pc.history("").single { it.id == arrival.clipIds.single() }.favorited }
    }

    @Test
    fun aMixedBatchGoesOnTheClipboardUnderItsRealNames() = runBlocking {
        // Case: the phone sends 2 photos + 3 documents + 1 video + a note to the PC (docs/batch-clipboard.md);
        // the PC asks for the files to put on its clipboard, reports its write (7), its own change (7), then
        // the user's next copy (8).
        // Expected: 6 files (the note left out) in the order sent, real names (two "IMG_0001.JPG" become
        // "IMG_0001.JPG" and "IMG_0001 2.JPG"), the sent bytes, all in one "batch-" folder; they stay after
        // both changes (deleted only 15 min after the next copy); the History rows are still downloaded.
        val (pc, phone) = pair()
        val names = listOf("IMG_0001.JPG", "IMG_0001.JPG", "Lease.pdf", "预算 表.xlsx", "Notes.txt", "Party.mp4")
        val kinds = listOf(FavoriteKind.IMAGE, FavoriteKind.IMAGE, FavoriteKind.FILE, FavoriteKind.FILE, FavoriteKind.FILE, FavoriteKind.VIDEO)
        val srcs = names.mapIndexed { i, n -> File(tempDir("b$i"), n).apply { writeBytes(ByteArray(1000 + i) { (it + i).toByte() }) } }
        val items = srcs.mapIndexed { i, f -> SendItem(kinds[i], name = f.name, path = f.path) } + SendItem(FavoriteKind.TEXT, text = "Dinner at 7")
        val arrival = pc.next(start = { assertEquals(SendOutcome.Sent(7, 0), phone.sendItems(pc.deviceId, items)) }) { it as? CoreEvent.SentItemsArrived }
        val files = pc.filesForClipboard(arrival.clipIds)
        assertEquals(listOf("IMG_0001.JPG", "IMG_0001 2.JPG", "Lease.pdf", "预算 表.xlsx", "Notes.txt", "Party.mp4"), files.map { File(it.path).name })
        assertEquals(arrival.clipIds.take(6), files.map { it.clipId })
        assertTrue(files.all { it.named })
        assertEquals(1, files.map { File(it.path).parentFile }.toSet().size)
        assertTrue(File(files[0].path).parentFile.name.startsWith("batch-"))
        files.forEachIndexed { i, f -> assertTrue(srcs[i].readBytes().contentEquals(File(f.path).readBytes()), f.path) }
        pc.clipboardWritten(7)
        pc.clipboardChanged(7)
        pc.clipboardChanged(8)
        assertTrue(files.all { File(it.path).isFile })
        val h = pc.history("").associateBy { it.id }
        assertTrue(arrival.clipIds.take(6).all { h.getValue(it).sent && h.getValue(it).receivedFile?.downloaded == true })
    }

    @Test
    fun photosSharedOneAtATimePasteTogether() = runBlocking {
        // Case: the phone shares one photo; the PC puts it on the clipboard (5); the phone shares a second photo
        // as its own send a moment later (docs/batch-clipboard.md §4a).
        // Expected: filesForSentClipboard for the second returns both, "Beach.jpg" then "Kids.jpg", in the first
        // one's folder; History's Copy (filesForClipboard) of the first is a folder of its own.
        val (pc, phone) = pair()
        val a = File(tempDir("one1"), "Beach.jpg").apply { writeBytes(ByteArray(1500) { 3 }) }
        val first = pc.next(start = { phone.sendItems(pc.deviceId, listOf(SendItem(FavoriteKind.IMAGE, name = a.name, path = a.path))) }) { it as? CoreEvent.SentItemsArrived }
        val one = pc.filesForSentClipboard(first.clipIds)
        assertEquals(listOf("Beach.jpg"), one.map { File(it.path).name })
        pc.clipboardWritten(5)
        val b = File(tempDir("one2"), "Kids.jpg").apply { writeBytes(ByteArray(1600) { 4 }) }
        val second = pc.next(start = { phone.sendItems(pc.deviceId, listOf(SendItem(FavoriteKind.IMAGE, name = b.name, path = b.path))) }) { it as? CoreEvent.SentItemsArrived }
        val both = pc.filesForSentClipboard(second.clipIds)
        assertEquals(listOf("Beach.jpg", "Kids.jpg"), both.map { File(it.path).name })
        assertEquals(first.clipIds + second.clipIds, both.map { it.clipId })
        assertEquals(setOf(File(one[0].path).parentFile), both.map { File(it.path).parentFile }.toSet())
        pc.clipboardWritten(6)
        val copy = pc.filesForClipboard(first.clipIds)
        assertEquals(listOf("Beach.jpg"), copy.map { File(it.path).name })
        assertTrue(File(copy[0].path).parentFile != File(one[0].path).parentFile)
    }

    @Test
    fun historyOffOnTheReceiverRefusesAndNothingArrives() = runBlocking {
        // Case: the PC turns History off; the phone sends a note.
        // Expected: Refused(HISTORY_OFF, 0); the PC's History stays empty.
        val (pc, phone) = pair()
        pc.updateSettings(pc.settings().copy(historyEnabled = false))
        assertEquals(SendOutcome.Refused(SendRefusal.HISTORY_OFF, 0), phone.sendItems(pc.deviceId, listOf(SendItem(FavoriteKind.TEXT, text = "hello"))))
        assertEquals(emptyList(), pc.history("").filter { it.sent })
    }

    @Test
    fun networkNotAllowedAndAMissingFileAreThrown() = runBlocking {
        // Case: the phone sends a file that was deleted; then the phone's network is not allowed
        // (mobile data) and it sends a note.
        // Expected: SourceMissing for the deleted file; NetworkNotAllowed for the note; the PC
        // got nothing.
        val (pc, phone) = pair()
        val gone = picture("gone.png", 100).also { it.delete() }
        assertFailsWith<CoreError.SourceMissing> { phone.sendItems(pc.deviceId, listOf(SendItem(FavoriteKind.IMAGE, name = "gone.png", path = gone.path))) }
        phone.setNetworkAllowed(false)
        assertFailsWith<CoreError.NetworkNotAllowed> { phone.sendItems(pc.deviceId, listOf(SendItem(FavoriteKind.TEXT, text = "hi"))) }
        assertEquals(emptyList(), pc.history("").filter { it.sent })
    }

    @Test
    fun settingsCarrySentToClipboard() = runBlocking {
        // Case: a fresh core's settings; turn sentToClipboard off; read back.
        // Expected: default true; false after the update; other settings untouched.
        val c = start("Solo", DeviceKind.WINDOWS)
        val s = c.settings()
        assertEquals(true, s.sentToClipboard)
        c.updateSettings(s.copy(sentToClipboard = false))
        assertEquals(s.copy(sentToClipboard = false), c.settings())
    }

    @Test
    fun aRemovedDeviceHasNoTargetsAndCannotSend() = runBlocking {
        // Case: the PC removes the phone from My devices.
        // Expected: the PC has no targets any more; the phone has no targets and sending throws
        // (NotMember or NoGroup: it is not in the group any more).
        val (pc, phone) = pair()
        phone.next(start = { pc.removeMember(phone.deviceId) }) { if (it == CoreEvent.RemovedFromGroup) Unit else null }
        waitUntil("PC lists no target") { pc.sendTargets().isEmpty() }
        assertEquals(emptyList(), phone.sendTargets())
        val e = assertFailsWith<CoreError> { phone.sendItems(pc.deviceId, listOf(SendItem(FavoriteKind.TEXT, text = "hi"))) }
        assertTrue(e is CoreError.NotMember || e is CoreError.NoGroup, e.toString())
    }

    @Test
    fun aTeammatesDeviceIsNeverATarget() = runBlocking {
        // Case: Cy's PC asks to join Ann's group as a new person and Ann's PC accepts.
        // Expected: Ann's Pixel still lists only Ann's PC; Ann's PC lists only the Pixel; Cy's PC
        // lists nothing (no other device of Cy's); sending from Cy's PC to Ann's PC throws NoGroup (Cy has no My devices group of his own).
        val (pc, phone) = pair()
        val cy = start("Cy's PC", DeviceKind.WINDOWS)
        cy.peersChanged(listOf(peerOf(pc)))
        waitUntil("Ann's PC nearby for Cy") { cy.nearbyDevices().any { it.canAskToJoin } }
        lateinit var ask: OutgoingJoinRequest
        val prompt = pc.next(start = { ask = cy.askToJoin(cy.nearbyDevices().first { it.canAskToJoin }.id, "Cy") }) { (it as? CoreEvent.JoinRequestReceived)?.request }
        cy.next(start = { pc.answerJoinRequest(prompt.id, true) }) { (it as? CoreEvent.JoinRequestAnswered)?.takeIf { e -> e.id == ask.id } }
        cy.peersChanged(listOf(peerOf(pc)))
        waitUntil("two people on the phone") { phone.groupState().people.size == 2 }
        assertEquals(listOf(pc.deviceId), phone.sendTargets().map { it.deviceId })
        assertEquals(listOf(phone.deviceId), pc.sendTargets().map { it.deviceId })
        assertEquals(emptyList(), cy.sendTargets())
        assertFailsWith<CoreError.NoGroup> { cy.sendItems(pc.deviceId, listOf(SendItem(FavoriteKind.TEXT, text = "hi"))) }
        Unit
    }
}
