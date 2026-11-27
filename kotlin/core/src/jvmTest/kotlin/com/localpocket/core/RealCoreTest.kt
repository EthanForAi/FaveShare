package com.localpocket.core

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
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
        assertTrue(path.endsWith("named/${r.favoriteId}/Report 2026.pdf"), path)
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

    @Test
    fun twoRealCoresJoinWithThePasswordAndSyncBothWays() = runBlocking {
        // Case: a Windows core founds a group with a password; an Android core (network
        // allowed) joins it over loopback with that password and the "Add my device" code;
        // each saves a note.
        // Expected: both list both members (kinds WINDOWS and ANDROID, one person); each note
        // arrives on the other device within 20 s with the same title and body; the founder
        // shows the password; ItemArrived fires on the receiving side.
        val pw = "harbor-maple-71"
        val a = start("Ann's PC", DeviceKind.WINDOWS)
        val b = start("Ann's Pixel", DeviceKind.ANDROID)
        a.createGroup(pw, "Ann")
        val port = assertNotNull(a.discoveryInfo()).port
        assertEquals("_localpocket._tcp", a.discoveryInfo()!!.serviceType)
        val code = a.newDeviceCode()
        b.join(PeerEndpoint("127.0.0.1", port, "Ann's PC", DeviceKind.WINDOWS, null, null), pw, JoinAs.MyDevice(code))
        waitUntil("both online") { a.syncStatus().onlinePeers == 1 && b.syncStatus().onlinePeers == 1 }

        for (g in listOf(a.groupState(), b.groupState())) {
            assertEquals(true, g.hasGroup)
            assertEquals(setOf(DeviceKind.WINDOWS, DeviceKind.ANDROID), g.members.map { it.kind }.toSet())
            assertEquals(1, g.people.size)
        }
        assertEquals(pw, a.revealPassword())

        val arrived = async(Dispatchers.Default) {
            withTimeout(20_000) { b.events().filter { it is CoreEvent.ItemArrived }.first() as CoreEvent.ItemArrived }
        }
        delay(200)
        val fromA = a.createText("From the PC", "sent from Windows", FavoriteKind.TEXT, null)
        waitUntil("note reaches the phone", 20) { b.favorites(FavoriteQuery()).any { it.id == fromA } }
        assertEquals("sent from Windows", b.favorite(fromA).body)
        assertEquals("From the PC", arrived.await().title)
        assertEquals(fromA, arrived.await().id)

        val fromB = b.createText("From the phone", "sent from Android", FavoriteKind.TEXT, null)
        waitUntil("note reaches the PC", 20) { a.favorites(FavoriteQuery()).any { it.id == fromB } }
        assertEquals("sent from Android", a.favorite(fromB).body)
        assertEquals("From the phone", a.favorite(fromB).summary.title)
        waitUntil("delivered") { a.favorite(fromA).summary.delivery == DeliveryState.SYNCED }
        assertEquals(setOf(fromA, fromB), a.favorites(FavoriteQuery()).map { it.id }.toSet())
        assertEquals(setOf(fromA, fromB), b.favorites(FavoriteQuery()).map { it.id }.toSet())
    }

    @Test
    fun aNewPersonJoinsWithThePasswordAndSharesATeamCollection() = runBlocking {
        // Case: Ann's PC founds a group; Ben's phone joins as a new person ("Ben") with the
        // password; Ann makes "Family" a Team collection and saves a note in it, and an Only me
        // note.
        // Expected: two people (Ann first on her side), the team flag on both; the Team note
        // reaches Ben, the Only me note does not.
        val pw = "harbor-maple-71"
        val a = start("Ann's PC", DeviceKind.WINDOWS)
        val b = start("Ben's Pixel", DeviceKind.ANDROID)
        a.createGroup(pw, "Ann")
        val port = assertNotNull(a.discoveryInfo()).port
        b.join(PeerEndpoint("127.0.0.1", port, "Ann's PC", DeviceKind.WINDOWS, null, null), pw, JoinAs.NewPerson("Ben"))
        waitUntil("both online") { a.syncStatus().onlinePeers == 1 && b.syncStatus().onlinePeers == 1 }
        waitUntil("two people") { a.groupState().people.size == 2 && b.groupState().people.size == 2 }
        val ga = a.groupState()
        assertEquals(true, ga.isTeam)
        assertEquals(listOf("Ann", "Ben"), ga.people.map { it.name })
        assertEquals(true, ga.people[0].isMe)
        assertEquals(listOf("Ben", "Ann"), b.groupState().people.map { it.name })

        val fam = a.createCollection("Family", null)
        a.setCollectionTeam(fam, true)
        val shared = a.createText(null, "Dinner at 7", FavoriteKind.TEXT, fam)
        val private = a.createText(null, "Gift ideas for Ben", FavoriteKind.TEXT, null)
        waitUntil("team note reaches Ben", 20) { b.favorites(FavoriteQuery()).any { it.id == shared } }
        assertEquals(listOf(shared), b.favorites(FavoriteQuery()).map { it.id })
        assertTrue(b.favorites(FavoriteQuery()).none { it.id == private })
        assertEquals(listOf("Family"), b.collections().map { it.name })
        assertEquals(true, b.collections()[0].team)
    }
}
