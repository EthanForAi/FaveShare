package com.localpocket.windows

import com.localpocket.core.*
import com.localpocket.windows.model.SidebarItem
import com.localpocket.windows.platform.*
import kotlinx.coroutines.*
import java.io.BufferedReader
import java.io.File
import java.io.InputStreamReader
import java.nio.file.Files
import java.util.concurrent.TimeUnit
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * The desktop app's models over the REAL core (macOS dylib, temp data dirs, testMode), and a
 * cross-device run against a Mac-side headless peer (`core/crates/lp-cli`, the `lp` binary,
 * its own temp dir). Never touches the user's FaveShare data.
 */
class RealCoreIntegrationTest {
    private val dirs = ArrayList<File>()
    private val cores = ArrayList<RustFaveCore>()
    private val procs = ArrayList<Process>()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    private fun tempDir(name: String) = Files.createTempDirectory("fs-win-$name-").toFile().also { dirs.add(it) }

    private fun startCore(name: String, kind: DeviceKind = DeviceKind.WINDOWS): RustFaveCore =
        RustFaveCore.start(tempDir(name), name, kind, MemorySecretStore(), options = RustFaveCore.Options(networkAllowed = true, testMode = true)).also { cores.add(it) }

    private fun appFor(core: RustFaveCore): AppEnv {
        CoreText.translator = { it }
        WinText.installAdapters("en")
        return AppEnv(core, Services.fakes(), AppPrefs(null), scope, core.dataDir).also { it.start(startSync = false) }
    }

    @AfterTest fun tearDown() = runBlocking {
        for (p in procs) { runCatching { p.outputStream.close() }; if (!p.waitFor(5, TimeUnit.SECONDS)) p.destroyForcibly() }
        for (c in cores) runCatching { withTimeoutOrNull(5000) { c.shutdown() } }
        scope.cancel()
        dirs.forEach { it.deleteRecursively() }
    }

    private suspend fun waitUntil(what: String, seconds: Long = 30, check: suspend () -> Boolean) {
        val deadline = System.currentTimeMillis() + seconds * 1000
        while (!runCatching { check() }.getOrDefault(false)) {
            if (System.currentTimeMillis() > deadline) throw AssertionError("timed out waiting for $what")
            delay(100)
        }
    }

    // MARK: lp-cli peer

    private val repo = File(System.getProperty("lp.repoRoot") ?: "../..").canonicalFile
    private val lpBin: File by lazy {
        val bin = File(repo, if (Os.isWindows) "core/target/debug/lp.exe" else "core/target/debug/lp")
        if (!bin.isFile) {
            val p = ProcessBuilder("bash", "-lc", "source scripts/env.sh && cd core && cargo build -p lp-cli").directory(repo).inheritIO().start()
            check(p.waitFor(600, TimeUnit.SECONDS) && p.exitValue() == 0) { "cargo build -p lp-cli failed" }
        }
        bin
    }

    private fun lp(dir: File, vararg args: String): String {
        val p = ProcessBuilder(listOf(lpBin.path, "--dir", dir.path, "--json") + args).redirectErrorStream(false).start()
        val out = p.inputStream.bufferedReader().readText()
        val err = p.errorStream.bufferedReader().readText()
        check(p.waitFor(60, TimeUnit.SECONDS)) { "lp ${args.toList()} hung" }
        check(p.exitValue() == 0) { "lp ${args.toList()} failed: $err" }
        return out.trim()
    }

    /** Starts `lp serve` dialing [peer]; returns its listening port. Runs until the test ends (stdin closes). */
    private fun lpServe(dir: File, peer: String): Int {
        val p = ProcessBuilder(lpBin.path, "--dir", dir.path, "--json", "serve", "--peer", peer, "--until-stdin-closes").start()
        procs.add(p)
        val reader = BufferedReader(InputStreamReader(p.inputStream))
        val first = reader.readLine() ?: error("lp serve exited: " + p.errorStream.bufferedReader().readText())
        Thread { runCatching { while (reader.readLine() != null) {} } }.apply { isDaemon = true; start() }
        Thread { runCatching { p.errorStream.bufferedReader().readText() } }.apply { isDaemon = true; start() }
        val port = Regex("\"listening\":(\\d+)").find(first) ?: error("lp serve: the first line is not the listening line: $first")
        return port.groupValues[1].toInt()
    }

    private fun ids(json: String): Set<String> = Regex("\"id\":\"([0-9a-f]+)\"").findAll(json).map { it.groupValues[1] }.toSet()
    private fun field(json: String, name: String): String? = Regex("\"$name\":(\"((?:[^\"\\\\]|\\\\.)*)\"|null|true|false|-?\\d+)").find(json)?.let { m -> m.groups[2]?.value ?: m.groupValues[1] }

    // MARK: Tests

    @Test fun appModelsOverTheRealCore() = runBlocking {
        // Case: the Windows LibraryModel / HistoryModel / DevicesModel / SettingsModel driving a real core: create a note and a link,
        // import a file under a Windows-hostile name, pin, tag, move to a new collection, delete with undo, purge, record and star a clip,
        // let the import's thumbnail job run for a PNG, create a group, change settings.
        // Expected: every change visible through the core with the Mac's toasts; the file keeps its name for drag-out; the PNG gets a thumbnail.
        val core = startCore("Ann's PC")
        val env = appFor(core)
        val lib = env.library
        val note = lib.createText("", "School pickup Tuesdays 15:30", null)!!
        assertEquals(FavoriteKind.TEXT, core.favorite(note).summary.kind)
        assertEquals("Saved to Favorites", env.toasts.log.last())
        val link = lib.createText("Lemon cake", "https://example.com/lemon", null)!!
        assertEquals(FavoriteKind.LINK, core.favorite(link).summary.kind)
        val dir = tempDir("files")
        val img = File(dir, "photo of the cat.png").apply { writeBytes(Dib.png(java.awt.image.BufferedImage(64, 48, java.awt.image.BufferedImage.TYPE_INT_RGB))) }
        lib.importFiles(listOf(img))
        val imgId = lib.detail!!.id
        assertEquals("photo of the cat.png", File(core.filePath(imgId)!!).name)
        // The import kicked the thumbnail job: a JPEG preview is stored, and a second run finds nothing left to do.
        waitUntil("thumbnail") { core.favorite(imgId).summary.thumbnailPath != null }
        assertTrue(File(core.favorite(imgId).summary.thumbnailPath!!).length() > 0)
        assertEquals(0, env.thumbnails!!.runOnce())
        lib.togglePin(note)
        assertTrue(core.favorite(note).summary.pinned)
        lib.setTags(note, listOf("#kids", "school", "Kids"))
        assertEquals(listOf("kids", "school"), core.favorite(note).tags.sorted())
        lib.beginCreateCollection(); lib.collectionEditor = lib.collectionEditor!!.copy(name = "Family"); lib.commitCollectionEditor()
        val family = core.collections().first { it.name == "Family" }
        lib.move(listOf(note), family.id)
        assertEquals(family.id, core.favorite(note).summary.collectionId)
        assertEquals("Moved to “Family”", env.toasts.log.last())
        lib.requestDelete(listOf(link)); lib.confirmDelete()
        assertTrue(core.trash().any { it.id == link })
        env.toasts.performUndo()
        assertTrue(core.trash().none { it.id == link })
        lib.requestDelete(listOf(link)); lib.confirmDelete(); lib.requestPurge(listOf(link)); lib.confirmPurge()
        assertTrue(core.trash().none { it.id == link })
        assertEquals("Deleted permanently", env.toasts.log.last())
        // History: the watcher's record path and star
        env.history.record(NewClip(NewClip.Content.Text("Dentist Tuesday 9:00"), "Outlook"))
        env.history.refresh()
        val clip = env.history.clips.first()
        assertEquals("Outlook", clip.sourceApp)
        env.history.star(clip)
        assertTrue(core.favorites(FavoriteQuery("Dentist")).isNotEmpty())
        // Group and settings
        assertNull(env.devices.createGroup("Ann"))
        assertTrue(core.groupState().hasGroup)
        assertEquals(32, core.revealPassword()?.length) // random, internal: nobody types it
        env.settings.refresh()
        env.settings.update { it.copy(historyRetentionDays = 90, clipboardSync = false) }
        assertEquals(90, core.settings().historyRetentionDays)
        assertFalse(core.settings().clipboardSync)
        env.stop()
    }

    @Test fun twoDesktopCoresPairAndSyncThroughTheApp() = runBlocking {
        // Case: two Windows app instances on real cores (loopback): the first creates the group in Devices; the second accepts an
        // "Add my device" invitation; each saves a note; one makes an edit while the other is offline-edited (conflict) and resolves it.
        // Expected: both see both devices; notes arrive both ways; ItemArrived toast on the receiver; the conflict shows on the PC and resolving
        // keeps the chosen text on both.
        val a = startCore("Ann's PC"); val b = startCore("Ann's laptop")
        val ea = appFor(a); val eb = appFor(b)
        assertNull(ea.devices.createGroup("Ann"))
        // "Add my device": the PC sees the laptop nearby, invites it, the laptop's prompt accepts.
        fun peer(c: com.localpocket.core.FaveCore) = runBlocking {
            val i = c.discoveryInfo()!!
            com.localpocket.windows.platform.DiscoveryTxt.endpoint("127.0.0.1", i.port, i.txt, i.instanceName)
        }
        a.peersChanged(listOf(peer(b)))
        waitUntil("laptop nearby") { ea.devices.reloadNearby(); ea.devices.invitable.isNotEmpty() }
        ea.devices.invite(ea.devices.invitable.single(), mine = true)
        waitUntil("invitation shown on the laptop") { eb.devices.incomingInvite != null }
        assertEquals(ea.devices.outgoing!!.invite.number, eb.devices.incomingInvite!!.number)
        assertNull(eb.devices.answerInvite(eb.devices.incomingInvite!!, true, ""))
        b.peersChanged(listOf(peer(a)))
        waitUntil("online") { a.syncStatus().onlinePeers == 1 && b.syncStatus().onlinePeers == 1 }
        ea.status.refresh()
        assertEquals("Ann's laptop nearby", ea.status.pill.first)
        val n1 = ea.library.createText("", "From the PC", null)!!
        waitUntil("note on laptop") { b.favorites(FavoriteQuery()).any { it.id == n1 } }
        waitUntil("arrival toast") { eb.toasts.log.contains("“From the PC” arrived from Ann's PC") }
        val n2 = eb.library.createText("", "From the laptop", null)!!
        waitUntil("note on PC") { a.favorites(FavoriteQuery()).any { it.id == n2 } }
        // Conflict: both edit while apart
        a.setNetworkAllowed(false); b.setNetworkAllowed(false)
        a.update(n1, null, "PC version", null)
        b.update(n1, null, "Laptop version", null)
        a.setNetworkAllowed(true); b.setNetworkAllowed(true)
        a.syncNow(); b.syncNow()
        waitUntil("conflict", 40) { a.favorite(n1).conflict != null }
        ea.library.selectItems(setOf(n1)); ea.library.loadDetail()
        ea.library.resolveConflict(n1, if (a.favorite(n1).conflict!!.a.text == "Laptop version") ConflictChoice.A else ConflictChoice.B)
        waitUntil("resolved on both", 40) { a.favorite(n1).body == "Laptop version" && b.favorite(n1).body == "Laptop version" && b.favorite(n1).conflict == null }
        assertEquals("Kept the Ann's laptop version on all devices", ea.toasts.log.last())
        ea.stop(); eb.stop()
    }

    @Test fun crossDeviceWithLpCliPeer() = runBlocking {
        // Case: the desktop app's core founds a group; a Mac-side headless peer (`lp`, temp dir) joins with the password and the
        // "Add my device" code and serves; a second `lp` peer joins as a new person ("Ben"). Then: a note and a file both ways,
        // a conflict, delete/restore, Only me vs Team collections, and clipboard sharing.
        // Expected: everything arrives both ways with the same content; the conflict resolves to the chosen text on both; deletes and
        // restores propagate; Ben gets only Team favorites; a copied clip reaches my own peer's History but not Ben's.
        val a = startCore("Ann's PC")
        val env = appFor(a)
        assertNull(env.devices.createGroup("Ann"))
        // `lp` (the core dev CLI) has no invitation commands: its peers join with the internal password, a core-level path.
        val pw = a.revealPassword()!!
        val port = a.discoveryInfo()!!.port
        val code = a.newDeviceCode()

        val mac = tempDir("lp-mac")
        lp(mac, "init", "--name", "Ann's Mac")
        assertEquals("true", field(lp(mac, "join", "127.0.0.1:$port", "--password", pw, "--code", code), "joined"))
        val macPort = lpServe(mac, "127.0.0.1:$port")
        a.addPeer("127.0.0.1", macPort)
        waitUntil("Mac online") { a.syncStatus().onlinePeers >= 1 }
        val g = a.groupState()
        assertEquals(setOf(DeviceKind.WINDOWS, DeviceKind.MAC), g.members.map { it.kind }.toSet())
        assertEquals(1, g.people.size)

        // Note PC → Mac
        val n1 = env.library.createText("Wi-Fi", "Garden-5G / sunflower42", null)!!
        waitUntil("note on Mac") { n1 in ids(lp(mac, "list")) }
        assertEquals("Garden-5G / sunflower42", field(lp(mac, "show", n1), "body"))
        // Note Mac → PC
        val m1 = field(lp(mac, "add-text", "Pick up at 15:30", "--title", "School"), "id")!!
        waitUntil("note on PC") { a.favorites(FavoriteQuery()).any { it.id == m1 } }
        assertEquals("Pick up at 15:30", a.favorite(m1).body)
        assertEquals("School", a.favorite(m1).summary.title)

        // File PC → Mac (full copy on a desktop peer)
        val files = tempDir("files")
        val pcFile = File(files, "Flight tickets.pdf").apply { writeBytes(ByteArray(300_000) { (it % 251).toByte() }) }
        env.library.importFiles(listOf(pcFile))
        val f1 = env.library.detail!!.id
        waitUntil("file on Mac", 60) { f1 in ids(lp(mac, "list")) && field(lp(mac, "show", f1), "local_state") == "local" }
        val macPath = field(lp(mac, "show", f1), "file_path")!!
        assertTrue(pcFile.readBytes().contentEquals(File(macPath).readBytes()))
        // File Mac → PC
        val macFile = File(files, "menu card.png").apply { writeBytes(Dib.png(java.awt.image.BufferedImage(40, 30, java.awt.image.BufferedImage.TYPE_INT_RGB))) }
        val f2 = field(lp(mac, "import", macFile.path), "id")!!
        waitUntil("file on PC", 60) { a.favorites(FavoriteQuery()).any { it.id == f2 } && a.filePath(f2) != null }
        assertTrue(macFile.readBytes().contentEquals(File(a.filePath(f2)!!).readBytes()))
        assertEquals("menu card.png", File(a.filePath(f2)!!).name)

        // Conflict: edit on both sides while the PC is off the network
        a.setNetworkAllowed(false)
        a.update(n1, null, "PC: Garden-5G / new-password", null)
        lp(mac, "edit", n1, "--body", "Mac: Garden-5G / other-password")
        delay(500)
        a.setNetworkAllowed(true)
        a.addPeer("127.0.0.1", macPort)
        a.syncNow()
        waitUntil("conflict on PC", 60) { a.favorite(n1).conflict != null }
        assertEquals(DeliveryState.CONFLICT, a.favorite(n1).summary.delivery)
        env.library.selectItems(setOf(n1)); env.library.loadDetail()
        val c = a.favorite(n1).conflict!!
        env.library.resolveConflict(n1, if (c.a.text.startsWith("Mac:")) ConflictChoice.A else ConflictChoice.B)
        waitUntil("resolved on Mac", 60) { field(lp(mac, "show", n1), "body") == "Mac: Garden-5G / other-password" && field(lp(mac, "show", n1), "conflicts") == "0" }
        assertEquals("Mac: Garden-5G / other-password", a.favorite(n1).body)

        // Delete and restore propagate
        env.library.requestDelete(listOf(m1)); env.library.confirmDelete()
        waitUntil("deleted on Mac") { m1 in ids(lp(mac, "trash")) }
        env.library.restore(listOf(m1))
        waitUntil("restored on Mac") { m1 !in ids(lp(mac, "trash")) && m1 in ids(lp(mac, "list")) }

        // Only me vs Team: Ben joins as a new person
        val ben = tempDir("lp-ben")
        lp(ben, "init", "--name", "Ben's Mac")
        assertEquals("true", field(lp(ben, "join", "127.0.0.1:$port", "--password", pw, "--name", "Ben"), "joined"))
        val benPort = lpServe(ben, "127.0.0.1:$port")
        a.addPeer("127.0.0.1", benPort)
        waitUntil("Ben online") { a.groupState().people.size == 2 && a.syncStatus().onlinePeers >= 2 }
        val teamId = a.createCollection("Recipes", null)
        a.setCollectionTeam(teamId, true)
        val privateId = a.createCollection("Passwords", null)
        val tNote = a.createText("Lemon cake", "flour, sugar, lemons", FavoriteKind.TEXT, teamId)
        val pNote = a.createText("Bank PIN", "do not share", FavoriteKind.TEXT, privateId)
        waitUntil("team note on Ben", 60) { tNote in ids(lp(ben, "list")) }
        waitUntil("both on my Mac", 60) { ids(lp(mac, "list")).containsAll(listOf(tNote, pNote)) }
        delay(2000)
        val benIds = ids(lp(ben, "list"))
        assertFalse(pNote in benIds, "Only me favorite leaked to a teammate")
        assertFalse(n1 in benIds, "Unsorted (Only me) favorite leaked to a teammate")
        assertTrue(a.favorite(tNote).team)

        // Clipboard sharing to my own devices only
        env.settings.refresh()
        assertTrue(env.settings.settings.clipboardSync)
        env.history.record(NewClip(NewClip.Content.Text("Gate code 4821#"), "Notepad"))
        waitUntil("clip on my Mac", 60) { lp(mac, "history", "list").contains("Gate code 4821#") }
        delay(2000)
        assertFalse(lp(ben, "history", "list").contains("Gate code 4821#"), "clipboard went to a teammate")
        env.stop()
    }
}
