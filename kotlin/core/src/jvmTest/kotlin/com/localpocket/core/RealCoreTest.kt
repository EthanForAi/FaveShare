package com.localpocket.core

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.mapNotNull
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.take
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.yield
import java.io.File
import java.nio.file.Files
import java.nio.file.Paths
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * Starts the REAL Rust core (macOS dylib through JNA and the generated bindings) in temp data
 * folders with `testMode = true`. Never touches the user's FaveShare data.
 */
class RealCoreTest {
    private val dirs = ArrayList<File>()
    private val cores = ArrayList<RustFaveCore>()

    private fun tempDir(name: String): File =
        Files.createTempDirectory("lp-kotlin-$name-").toFile().also { dirs.add(it) }

    private fun start(name: String, kind: DeviceKind = DeviceKind.WINDOWS, dir: File = tempDir(name)): RustFaveCore =
        RustFaveCore.start(dir, name, kind, MemorySecretStore(), options = RustFaveCore.Options(networkAllowed = true, testMode = true))
            .also { cores.add(it) }

    @AfterTest
    fun tearDown() = runBlocking {
        for (c in cores) runCatching { c.shutdown() }
        dirs.forEach { it.deleteRecursively() }
    }

    private suspend fun waitUntil(what: String, seconds: Long = 15, check: suspend () -> Boolean) {
        val deadline = System.currentTimeMillis() + seconds * 1000
        while (!check()) {
            if (System.currentTimeMillis() > deadline) throw AssertionError("timed out waiting for $what")
            delay(50)
        }
    }

    @Test
    fun versionsComeFromTheCore() {
        // Case: ask the bindings for the core and protocol versions.
        // Expected: core version "0.1.0" (workspace version) and wire protocol 2 (design D10).
        assertEquals("0.1.0", RustFaveCore.coreVersion())
        assertEquals(2, RustFaveCore.protocolVersion())
    }

    @Test
    fun startCreatesTheDataFolderAndReportsTheDevice() = runBlocking {
        // Case: start a core named "Studio PC" (Windows) in a folder that does not exist yet.
        // Expected: the folder exists with db/library.sqlite in it; deviceName "Studio PC"; the
        // device id is 32 lowercase hex characters; no group; sync phase NO_GROUP with 0 peers.
        val dir = File(tempDir("start"), "nested/LocalPocket")
        val c = start("Studio PC", dir = dir)
        assertTrue(File(dir, "db/library.sqlite").isFile, "db/library.sqlite in ${dir.list()?.toList()}")
        assertEquals("Studio PC", c.deviceName)
        assertTrue(Regex("[0-9a-f]{32}").matches(c.deviceId), c.deviceId)
        val g = c.groupState()
        assertEquals(false, g.hasGroup)
        assertEquals(1, g.members.size)
        assertEquals(true, g.members[0].isThisDevice)
        assertEquals(DeviceKind.WINDOWS, g.members[0].kind)
        assertEquals(SyncStatus(SyncPhase.NO_GROUP, 0, 0, 0), c.syncStatus())
    }

    @Test
    fun favoritesCreateListSearchUpdateDeleteRestore() = runBlocking {
        // Case: create two notes and a link; list; search; rename one; pin one; delete one;
        // restore it; purge another.
        // Expected: the untitled note gets the core's default title (its first line); the list
        // is newest first with the pinned one on top; "harbor" finds exactly the harbor note;
        // KindFilter.LINKS finds only the link; the rename shows in list and detail; deleted
        // favorites leave the list and appear in trash with 30 days left; restore brings it
        // back; purge removes it from trash for good.
        val c = start("Lib")
        val a = c.createText(null, "Harbor walk on Sunday\nbring the camera", FavoriteKind.TEXT, null)
        val b = c.createText("Groceries", "milk, eggs", FavoriteKind.TEXT, null)
        val l = c.createText(null, "https://example.com/recipe", FavoriteKind.LINK, null)
        val all = c.favorites(FavoriteQuery())
        assertEquals(listOf(l, b, a), all.map { it.id })
        val first = all.first { it.id == a }
        assertEquals("Harbor walk on Sunday", first.title)
        assertEquals("Harbor walk on Sunday bring the camera", first.subtitle)
        assertEquals(FavoriteKind.TEXT, first.kind)
        assertEquals(DeliveryState.ONLY_HERE, first.delivery)
        assertEquals(AssetLocalState.NONE, first.localState)

        assertEquals(listOf(a), c.favorites(FavoriteQuery(text = "harbor")).map { it.id })
        assertEquals(listOf(l), c.favorites(FavoriteQuery(kind = KindFilter.LINKS)).map { it.id })

        c.update(a, "Harbor walk", null, "notes here")
        c.setPinned(b, true)
        c.setTags(a, listOf(" #walks ", "walks", "family"))
        val d = c.favorite(a)
        assertEquals("Harbor walk", d.summary.title)
        assertEquals("notes here", d.notes)
        assertEquals(listOf("family", "walks"), d.tags) // cleaned, de-duplicated, sorted by the core
        assertEquals("Harbor walk on Sunday\nbring the camera", d.body)
        assertEquals("Lib", d.originDeviceName)
        assertEquals(listOf(b, l, a), c.favorites(FavoriteQuery()).map { it.id })

        c.delete(listOf(a))
        assertEquals(listOf(b, l), c.favorites(FavoriteQuery()).map { it.id })
        val t = c.trash()
        assertEquals(listOf(a), t.map { it.id })
        assertEquals("Harbor walk", t[0].title)
        assertEquals(30, t[0].daysLeft)
        c.restore(listOf(a))
        assertEquals(emptyList(), c.trash())
        assertEquals(setOf(a, b, l), c.favorites(FavoriteQuery()).map { it.id }.toSet())

        c.delete(listOf(l))
        c.purge(listOf(l))
        assertEquals(emptyList(), c.trash())
        assertEquals(LibraryCounts(2, 2, emptyMap(), 0, 0), c.counts())
    }

    @Test
    fun importFileKeepsTheNameAndFindsDuplicates() = runBlocking {
        // Case: import "Report 2026.pdf" (5 000 bytes), then import the same bytes again.
        // Expected: kind FILE, title "Report 2026.pdf", byteSize 5000, local; subtitle
        // "PDF · 5 KB"; the file path is named/<id>/Report 2026.pdf with the same bytes; the
        // second import is a new favorite whose alreadyIn says "Unsorted" (the first copy).
        val c = start("Files")
        val src = File(tempDir("src"), "Report 2026.pdf")
        val bytes = ByteArray(5000) { (it % 251).toByte() }
        src.writeBytes(bytes)
        val r = c.importFile(src.path, null, null)
        assertNull(r.alreadyIn)
        val s = c.favorites(FavoriteQuery()).single()
        assertEquals(r.favoriteId, s.id)
        assertEquals(FavoriteKind.FILE, s.kind)
        assertEquals("Report 2026.pdf", s.title)
        assertEquals(5000L, s.byteSize)
        assertEquals(AssetLocalState.LOCAL, s.localState)
        assertEquals("PDF · 5 KB", s.subtitle)
        val path = assertNotNull(c.filePath(r.favoriteId))
        // Compared by path components: the core uses the platform separator (\ on Windows).
        assertTrue(Paths.get(path).endsWith(Paths.get("named", r.favoriteId, "Report 2026.pdf")), path)
        assertTrue(bytes.contentEquals(File(path).readBytes()))
        assertEquals(path, c.favorite(r.favoriteId).filePath)
        val again = c.importFile(src.path, null, null)
        assertEquals("Unsorted", again.alreadyIn)
        assertTrue(again.favoriteId != r.favoriteId)
    }

    @Test
    fun historyRecordListPinClear() = runBlocking {
        // Case: record "hello" twice, then a link; pin the link; clear history; remove the link.
        // Expected: the second "hello" is a repeat (null id); the list is newest first with
        // "Text · 5 characters" and "Text · 19 bytes" as stored-as lines; clearing keeps only
        // the pinned link; removing it empties History.
        val c = start("Hist")
        val h = assertNotNull(c.recordClip(NewClip(NewClip.Content.Text("hello"), "Notes")))
        assertNull(c.recordClip(NewClip(NewClip.Content.Text("hello"), "Notes")))
        val link = assertNotNull(c.recordClip(NewClip(NewClip.Content.Link("https://example.org"), null)))
        val list = c.history("")
        assertEquals(listOf(link, h), list.map { it.id })
        assertEquals("Text · 19 bytes", list[0].storedAs)
        assertEquals(FavoriteKind.LINK, list[0].kind)
        assertEquals("Text · 5 characters", list[1].storedAs)
        assertEquals("Notes", list[1].sourceApp)
        assertEquals(listOf(h), c.history("hel").map { it.id })
        assertEquals(ClipContent.Text("hello"), c.clipContent(h))
        c.setClipPinned(link, true)
        c.clearHistory()
        assertEquals(listOf(link), c.history("").map { it.id })
        assertEquals(true, c.history("")[0].pinned)
        val saved = c.favoriteFromHistory(link)
        assertEquals(true, c.history("")[0].favorited)
        assertEquals("https://example.org", c.favorite(saved.favoriteId).body)
        c.removeClips(listOf(link))
        assertEquals(emptyList(), c.history(""))
    }

    @Test
    fun collectionsOnlyMeAndTeamAndDelete() = runBlocking {
        // Case: create "Recipes" and a child "Cakes"; move a note into Cakes; make Recipes a
        // Team collection; rename it; delete it keeping its contents.
        // Expected: new collections are Only me (team false); Team covers the child too; the
        // counts show 0 in Recipes and 1 in Cakes; the rename shows; after deleting (contents kept) there are no
        // collections and the note is back in Unsorted.
        val c = start("Coll")
        val r = c.createCollection("Recipes", null)
        val k = c.createCollection("Cakes", r)
        val n = c.createText(null, "Lemon cake", FavoriteKind.TEXT, null)
        c.move(listOf(n), k)
        var cs = c.collections().associateBy { it.id }
        assertEquals(false, cs.getValue(r).team)
        assertEquals(r, cs.getValue(k).parentId)
        assertEquals(1, cs.getValue(k).count)
        c.setCollectionTeam(r, true)
        cs = c.collections().associateBy { it.id }
        assertEquals(true, cs.getValue(r).team)
        assertEquals(true, cs.getValue(k).team)
        assertEquals(mapOf(r to 0, k to 1), c.counts().byCollection)
        assertEquals(listOf(n), c.favorites(FavoriteQuery(collectionId = k)).map { it.id })
        assertEquals(true, c.favorite(n).team)
        c.renameCollection(r, "Baking")
        assertEquals("Baking", c.collections().first { it.id == r }.name)
        c.deleteCollection(r, deleteContents = false)
        assertEquals(emptyList(), c.collections())
        assertEquals(null, c.favorite(n).summary.collectionId)
        assertEquals(listOf(n), c.favorites(FavoriteQuery(unsortedOnly = true)).map { it.id })
    }

    @Test
    fun settingsRoundTrip() = runBlocking {
        // Case: read the defaults, write changed settings, read them back, restart the core on
        // the same folder and read again.
        // Expected: the desktop defaults equal Settings() except nothing; the written values
        // come back exactly, also after the restart.
        val dir = tempDir("settings")
        val c = start("Set", dir = dir)
        assertEquals(Settings(), c.settings())
        val s = Settings(
            historyEnabled = false, historyRetentionDays = 7, historyCacheLimitMB = 1024, skipConcealed = false,
            excludedApps = listOf("keepass.exe", "com.example.vault"), phoneAutoDownloadMB = 100, checkClipboardOnOpen = false,
            syncPaused = true, clipboardSync = false, clipFileMinutes = 60,
        )
        c.updateSettings(s)
        assertEquals(s, c.settings())
        c.shutdown()
        cores.remove(c)
        val again = start("Set", dir = dir)
        assertEquals(s, again.settings())
    }

    @Test
    fun eventsArriveAsAFlow() = runBlocking {
        // Case: collect events, then create a note and record a clip.
        // Expected: LibraryChanged arrives after the note and HistoryChanged after the clip,
        // within 5 s each.
        val c = start("Ev")
        val lib = async(Dispatchers.Default) { withTimeout(5000) { c.events().filter { it == CoreEvent.LibraryChanged }.first() } }
        val hist = async(Dispatchers.Default) { withTimeout(5000) { c.events().filter { it == CoreEvent.HistoryChanged }.first() } }
        delay(200) // both collectors subscribed
        c.createText(null, "event test", FavoriteKind.TEXT, null)
        c.recordClip(NewClip(NewClip.Content.Text("clip"), null))
        assertEquals(CoreEvent.LibraryChanged, lib.await())
        assertEquals(CoreEvent.HistoryChanged, hist.await())
    }

    @Test
    fun errorsMapToCoreErrors() = runBlocking {
        // Case: an unknown favorite id; a blank note; a blank link; a password of 5
        // characters; leaving without a group; joining a port nobody listens on; a collection
        // with an empty name.
        // Expected: NotFound; Invalid("Write something first."); Invalid("Add a link first.");
        // Invalid("Use at least 10 characters."); NoGroup; Other("Couldn't reach that device…");
        // Invalid("Give the collection a name.").
        val c = start("Err")
        assertFailsWith<CoreError.NotFound> { c.favorite("0".repeat(32)) }
        assertEquals("Write something first.", assertFailsWith<CoreError.Invalid> { c.createText(null, "  ", FavoriteKind.TEXT, null) }.message)
        assertEquals("Add a link first.", assertFailsWith<CoreError.Invalid> { c.createText(null, "", FavoriteKind.LINK, null) }.message)
        assertEquals("Use at least 10 characters.", assertFailsWith<CoreError.Invalid> { c.createGroup("short") }.message)
        assertFailsWith<CoreError.NoGroup> { c.leaveGroup() }
        val closed = java.net.ServerSocket(0).use { it.localPort }
        val e = assertFailsWith<CoreError.Other> {
            c.join(PeerEndpoint("127.0.0.1", closed, "x", DeviceKind.MAC, null, null), "harbor-maple-71", JoinAs.NewPerson(null))
        }
        assertEquals("Couldn't reach that device. Make sure it is on the same Wi-Fi and FaveShare is open on it.", e.message)
        assertEquals("Give the collection a name.", assertFailsWith<CoreError.Invalid> { c.createCollection("  ", null) }.message)
    }

    @Test
    fun portableFileNameHelpersFromTheCore() {
        // Case: export_file_name for "CON.txt", "a:b?.pdf " and an empty name; link_or_copy_file.
        // Expected: "_CON.txt", "a-b-.pdf", the fallback "id1"; the copy has the same bytes.
        assertEquals("_CON.txt", com.localpocket.core.ffi.exportFileName("CON.txt", "x"))
        assertEquals("a-b-.pdf", com.localpocket.core.ffi.exportFileName("a:b?.pdf ", "x"))
        assertEquals("id1", com.localpocket.core.ffi.exportFileName("", "id1"))
        val d = tempDir("link")
        val src = File(d, "s").apply { writeText("abc") }
        val linked = com.localpocket.core.ffi.linkOrCopyFile(src.path, File(d, "t.txt").path)
        assertEquals(true, linked)
        assertEquals("abc", File(d, "t.txt").readText())
    }

    /** What DNS-SD would report for [c] (the core's own TXT, as Android NSD / Windows JmDNS publish it), on loopback. */
    private suspend fun peerOf(c: RustFaveCore): PeerEndpoint {
        val info = assertNotNull(c.discoveryInfo())
        val t = info.txt
        return PeerEndpoint("127.0.0.1", info.port, t["n"] ?: "", DeviceKind.entries.firstOrNull { it.wireName == t["k"] } ?: DeviceKind.OTHER,
            t["c"], t["g"], info.instanceName, t["i"] == "1", t["s"], t["j"] == "1")
    }

    private suspend fun <T : Any> RustFaveCore.next(seconds: Long = 15, start: suspend () -> Unit, pick: suspend (CoreEvent) -> T?): T = coroutineScope {
        val got = async(Dispatchers.Default) { withTimeout(seconds * 1000) { events().mapNotNull(pick).first() } }
        delay(200)
        start()
        got.await()
    }

    @Test
    fun addMyDeviceByNearbyInvitationAndSyncBothWays() = runBlocking {
        // Case: a Windows core creates a group (random internal password, as the apps do); an
        // Android core (no group) is seen nearby; the PC invites it as "Add my device"; the phone
        // accepts; each saves a note.
        // Expected: the phone is listed nearby; the invitation reaches it marked mine with the same
        // number; after Accept both list both members (WINDOWS and ANDROID, one person); each note
        // arrives on the other device within 20 s; ItemArrived fires on the receiving side; nobody
        // can read the password (it was never typed).
        val a = start("Ann's PC", DeviceKind.WINDOWS)
        val b = start("Ann's Pixel", DeviceKind.ANDROID)
        a.createGroup(GroupSecret.random(), "Ann")
        assertEquals("_localpocket._tcp", a.discoveryInfo()!!.serviceType)
        assertEquals("1", a.discoveryInfo()!!.txt["j"], "in a group: takes Ask to join requests")
        val pb = peerOf(b)
        a.peersChanged(listOf(pb))
        waitUntil("phone nearby") { a.nearbyDevices().isNotEmpty() }
        val near = a.nearbyDevices().single()
        assertEquals(false, near.canAskToJoin)
        lateinit var out: OutgoingInvite
        val received = b.next(start = { out = a.invite(near.id, mine = true) }) { (it as? CoreEvent.InviteReceived) }
        assertEquals(true, received.invite.mine)
        assertEquals(out.number, received.invite.number)
        assertEquals(received.invite, b.pendingInvite())
        b.answerInvite(received.invite.id, true, null)
        b.peersChanged(listOf(peerOf(a)))
        waitUntil("both online", 20) { a.syncStatus().onlinePeers == 1 && b.syncStatus().onlinePeers == 1 }
        for (g in listOf(a.groupState(), b.groupState())) {
            assertEquals(true, g.hasGroup)
            assertEquals(setOf(DeviceKind.WINDOWS, DeviceKind.ANDROID), g.members.map { it.kind }.toSet())
            assertEquals(1, g.people.size)
        }
        assertNull(b.revealPassword())

        val arrived = async(Dispatchers.Default) {
            withTimeout(20_000) { b.events().filter { it is CoreEvent.ItemArrived }.first() as CoreEvent.ItemArrived }
        }
        delay(200)
        val fromA = a.createText("From the PC", "sent from Windows", FavoriteKind.TEXT, null)
        waitUntil("note reaches the phone", 20) { b.favorites(FavoriteQuery()).any { it.id == fromA } }
        assertEquals("sent from Windows", b.favorite(fromA).body)
        assertEquals("From the PC", arrived.await().title)
        val fromB = b.createText("From the phone", "sent from Android", FavoriteKind.TEXT, null)
        waitUntil("note reaches the PC", 20) { a.favorites(FavoriteQuery()).any { it.id == fromB } }
        assertEquals("sent from Android", a.favorite(fromB).body)
        assertEquals(setOf(fromA, fromB), b.favorites(FavoriteQuery()).map { it.id }.toSet())
    }

    @Test
    fun askToJoinAsANewPersonSharesATeamCollectionThenRemoveThePerson() = runBlocking {
        // Case: Ann's PC is in a group; Ben's phone (no group) sees it and asks to join as "Ben";
        // the PC declines; Ben asks again at once (muted for 10 minutes). Cy's PC asks and
        // withdraws, asks again and the PC accepts. Ann makes "Family" a Team collection with a
        // note, plus an Only me note; finally the PC tries to remove Cy's device alone, then
        // removes Cy as a person.
        // Expected: the PC is listed with canAskToJoin; the prompt carries "Ben", ANDROID and the
        // same number; Declined twice with a single prompt; the withdrawn request closes on the PC
        // and answering it is NotFound; Accept → JoinRequestAnswered(JOINED) on the asker, two
        // people (Ann, Cy), team on both; only the Team note reaches the asker; removeMember of a
        // teammate's device is refused; removePerson leaves the PC with one person.
        val a = start("Ann's PC", DeviceKind.WINDOWS)
        val b = start("Ben's Pixel", DeviceKind.ANDROID)
        val c = start("Cy's PC", DeviceKind.WINDOWS)
        a.createGroup(GroupSecret.random(), "Ann")
        val pa = peerOf(a)
        assertTrue(pa.acceptsJoinRequests)
        b.peersChanged(listOf(pa)); c.peersChanged(listOf(pa))
        waitUntil("PC nearby") { b.nearbyDevices().isNotEmpty() && c.nearbyDevices().isNotEmpty() }
        val near = b.nearbyDevices().single()
        assertTrue(near.canAskToJoin)

        lateinit var asked: OutgoingJoinRequest
        val prompt = a.next(start = { asked = b.askToJoin(near.id, "Ben") }) { (it as? CoreEvent.JoinRequestReceived)?.request }
        assertEquals("Ben", prompt.fromName)
        assertEquals(DeviceKind.ANDROID, prompt.fromKind)
        assertEquals(asked.number, prompt.number)
        assertEquals(prompt, a.pendingJoinRequest())
        val declined = b.next(start = { a.answerJoinRequest(prompt.id, false) }) { (it as? CoreEvent.JoinRequestAnswered)?.takeIf { e -> e.id == asked.id } }
        assertEquals(InviteOutcome.DECLINED, declined.outcome)
        // The muted request is declined at once: the answer can arrive before askToJoin returns,
        // so the event waits for the request's id instead of reading an unset variable.
        val again = CompletableDeferred<OutgoingJoinRequest>()
        val muted = b.next(start = { again.complete(b.askToJoin(near.id, "Ben")) }) { (it as? CoreEvent.JoinRequestAnswered)?.takeIf { e -> e.id == again.await().id } }
        assertEquals(InviteOutcome.DECLINED, muted.outcome)
        assertNull(a.pendingJoinRequest())

        lateinit var cyAsk: OutgoingJoinRequest
        val cyPrompt = a.next(start = { cyAsk = c.askToJoin(c.nearbyDevices().single().id, "Cy") }) { (it as? CoreEvent.JoinRequestReceived)?.request }
        a.next(start = { c.cancelJoinRequest(cyAsk.id) }) { (it as? CoreEvent.JoinRequestClosed)?.takeIf { e -> e.id == cyPrompt.id } }
        assertFailsWith<CoreError.NotFound> { a.answerJoinRequest(cyPrompt.id, true) }

        lateinit var cy2: OutgoingJoinRequest
        val p2 = a.next(start = { cy2 = c.askToJoin(c.nearbyDevices().single().id, "Cy") }) { (it as? CoreEvent.JoinRequestReceived)?.request }
        val joined = c.next(start = { a.answerJoinRequest(p2.id, true) }) { (it as? CoreEvent.JoinRequestAnswered)?.takeIf { e -> e.id == cy2.id } }
        assertEquals(InviteOutcome.JOINED, joined.outcome)
        c.peersChanged(listOf(peerOf(a)))
        waitUntil("two people", 20) { a.groupState().people.size == 2 && c.groupState().people.size == 2 }
        val ga = a.groupState()
        assertEquals(true, ga.isTeam)
        assertEquals(listOf("Ann", "Cy"), ga.people.map { it.name })
        assertEquals(listOf("Cy", "Ann"), c.groupState().people.map { it.name })

        val fam = a.createCollection("Family", null)
        a.setCollectionTeam(fam, true)
        val shared = a.createText(null, "Dinner at 7", FavoriteKind.TEXT, fam)
        val private = a.createText(null, "Gift ideas for Cy", FavoriteKind.TEXT, null)
        waitUntil("team note reaches Cy", 20) { c.favorites(FavoriteQuery()).any { it.id == shared } }
        assertTrue(c.favorites(FavoriteQuery()).none { it.id == private })
        assertEquals(listOf("Family"), c.collections().map { it.name })

        val cyPerson = a.groupState().people.single { !it.isMe }
        assertFailsWith<CoreError.Invalid> { a.removeMember(cyPerson.devices.single().id) }
        a.removePerson(cyPerson.id)
        waitUntil("Cy removed") { a.groupState().people.size == 1 }
    }

    @Test
    fun saveEditKeepsWhatWasWrittenMeanwhile() = runBlocking {
        // Case: two edits begin with title "Pie", text "Bake at 180"; meanwhile both change to "Plum pie",
        //       "Bake at 170"; the first saves only a text, the second only a title.
        // Expected: a conflict on the text, "Bake at 175" / "Bake at 170"; after keeping the first, one on
        //       the title, "Apple pie" / "Plum pie", the text unchanged. An edit begun after that settles it.
        fun FavoriteDetail.sides() = conflict?.let { listOf(it.field, it.a.text, it.b.text) }
        val c = start("PC")
        val id = c.createText("Pie", "Bake at 180", FavoriteKind.TEXT, null)
        val start = c.favorite(id)
        c.update(id, "Plum pie", "Bake at 170", null)
        c.saveEdit(start, null, "Bake at 175", null)
        assertEquals(listOf("body", "Bake at 175", "Bake at 170"), c.favorite(id).sides())
        c.resolveConflict(id, ConflictChoice.A)
        c.saveEdit(start, "Apple pie", null, null)
        val d = c.favorite(id)
        assertEquals(listOf("title", "Apple pie", "Plum pie"), d.sides())
        assertEquals("Bake at 175", d.body)
        c.saveEdit(d, "Pies", null, null)
        assertEquals("Pies", c.favorite(id).summary.title)
        assertNull(c.favorite(id).conflict)
    }
}
