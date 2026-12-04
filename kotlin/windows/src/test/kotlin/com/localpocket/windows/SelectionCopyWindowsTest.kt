package com.localpocket.windows

import androidx.compose.ui.input.key.Key
import androidx.compose.ui.test.*
import com.localpocket.core.*
import com.localpocket.shared.fake.FakeCore
import com.localpocket.windows.model.SidebarItem
import com.localpocket.windows.platform.ClipWrite
import com.localpocket.windows.ui.FavoriteMenu
import com.localpocket.windows.ui.MenuEntry
import com.localpocket.windows.ui.historyMenu
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import java.awt.image.BufferedImage
import java.io.File
import java.nio.file.Files
import javax.imageio.ImageIO
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertIs
import kotlin.test.assertTrue

/**
 * Ctrl+C / Copy on a selection of several items (ClipCopyPlan), History and Favorites, on Windows: texts
 * joined in list order, files in one CF_HDROP, one picture with its image data, mixed → files only,
 * not-downloaded and missing ones skipped ("…on this PC."), FaveShare's own write (never recorded again),
 * the clipboard batch, a phone copy older than the user's copy never replacing it, Ctrl+C in the list vs the
 * search field, Ctrl+A, the multi-select panel and menus.
 */
@OptIn(ExperimentalTestApi::class)
class SelectionCopyWindowsTest {
    private val dir: File = Files.createTempDirectory("copy-win").toFile()

    private fun file(name: String, bytes: ByteArray): File =
        File(File(dir, java.util.UUID.randomUUID().toString()).apply { mkdirs() }, name).apply { writeBytes(bytes) }

    private fun png(name: String): File = File(File(dir, java.util.UUID.randomUUID().toString()).apply { mkdirs() }, name).also { f ->
        ImageIO.write(BufferedImage(6, 4, BufferedImage.TYPE_INT_RGB), "png", f)
    }

    private fun waitFor(what: String, ms: Long = 5000, check: () -> Boolean) = runBlocking {
        val end = System.currentTimeMillis() + ms
        while (!runCatching(check).getOrDefault(false)) {
            if (System.currentTimeMillis() > end) throw AssertionError("timed out: $what")
            delay(20)
        }
    }

    /** A PC linked with my iPhone; History starts empty. */
    private fun app(): Pair<TestApp, FakeCore> {
        val phone = FakeCore("Ann's iPhone", DeviceKind.IPHONE, seed = false)
        val pc = FakeCore("Ann's PC", DeviceKind.WINDOWS, seed = false)
        FakeCore.link(phone, pc)
        return TestApp(pc).also { Thread.sleep(150) } to phone
    }

    private fun record(app: TestApp, c: NewClip.Content): String = core { app.core.recordClip(NewClip(c, "Notepad")) }!!.also { Thread.sleep(3) }

    /** Files sent from the iPhone (here, under their real names); the arrival's own clipboard write is cleared from [TestApp.clipboard]. */
    private fun sendFiles(app: TestApp, phone: FakeCore, vararg items: SendItem): List<String> {
        val before = core { app.core.history("") }.size
        assertEquals(SendOutcome.Sent(items.size, 0), core { phone.sendItems(app.core.deviceId, items.toList()) })
        waitFor("arrived") { core { app.core.history("") }.size == before + items.size }
        waitFor("arrival toast") { app.env.toasts.log.any { it.contains("from Ann's iPhone") } }
        core { app.env.history.refresh() }
        app.clipboard.written.clear()
        app.env.toasts.log.clear()
        return items.map { i -> app.env.history.clips.first { it.text == i.name }.id }
    }

    private fun lastWrite(app: TestApp) = app.clipboard.written.last()
    private fun labels(items: List<MenuEntry>) = items.map { (it as? MenuEntry.Item)?.label ?: (it as? MenuEntry.Sub)?.label ?: "—" }

    // Text

    @Test fun severalTextsAreJoinedOnePerLineInListOrder() {
        // Case: History (newest first): link "https://a.example/x", code "git pull", text "milk and eggs"; all three copied,
        // ids in another order.
        // Expected: one write exactly [Text("https://a.example/x\ngit pull\nmilk and eggs")]; marked own write; toast "Copied 3 items.".
        val (app, _) = app()
        val t = record(app, NewClip.Content.Text("milk and eggs"))
        val c = record(app, NewClip.Content.Code("git pull"))
        val l = record(app, NewClip.Content.Link("https://a.example/x"))
        core { app.env.history.refresh() }
        assertEquals(listOf(l, c, t), app.env.history.visibleClips.map { it.id })
        core { app.env.history.copy(listOf(t, l, c)) }
        assertEquals(listOf(listOf<ClipWrite>(ClipWrite.Text("https://a.example/x\ngit pull\nmilk and eggs"))), app.clipboard.written)
        assertTrue(app.clipboard.holdsOwnWrite())
        assertEquals("Copied 3 items.", app.env.toasts.log.last())
    }

    @Test fun oneTextLinkOrCodeUsesTheSingleCopy() {
        // Case: one item at a time: text "milk", link "https://a.example/x", code "git pull".
        // Expected: writes [Text("milk")], [Text("https://a.example/x")], [Text("git pull")]; toast "Copied. Paste it anywhere.".
        val (app, _) = app()
        val t = record(app, NewClip.Content.Text("milk"))
        val l = record(app, NewClip.Content.Link("https://a.example/x"))
        val c = record(app, NewClip.Content.Code("git pull"))
        core { app.env.history.refresh() }
        for (id in listOf(t, l, c)) core { app.env.history.copy(listOf(id)) }
        assertEquals(listOf(listOf<ClipWrite>(ClipWrite.Text("milk")), listOf(ClipWrite.Text("https://a.example/x")), listOf(ClipWrite.Text("git pull"))), app.clipboard.written)
        assertEquals("Copied. Paste it anywhere.", app.env.toasts.log.last())
    }

    @Test fun noSelectionCopiesNothing() {
        // Case: a clip in History; copy with an empty selection and with an id no longer shown.
        // Expected: no clipboard write, no toast.
        val (app, _) = app()
        record(app, NewClip.Content.Text("milk"))
        core { app.env.history.refresh() }
        app.env.toasts.log.clear()
        core { app.env.history.copy(emptyList()) }
        core { app.env.history.copy(listOf("gone")) }
        assertEquals(0, app.clipboard.written.size)
        assertEquals(emptyList(), app.env.toasts.log.toList())
    }

    // Files

    @Test fun oneReceivedPictureGoesAsFileAndImageData() {
        // Case: "Beach.png" sent from the iPhone; copied alone.
        // Expected: one write: Files(["Beach.png"]) + Image(png) + BatchMark; the core made "batch 1" and heard the write's
        // number; toast "Copied “Beach.png”. Paste it anywhere.".
        val (app, phone) = app()
        val (beach) = sendFiles(app, phone, SendItem(FavoriteKind.IMAGE, name = "Beach.png", mime = "image/png", path = png("Beach.png").path))
        app.fake.clipboardLog.clear()
        core { app.env.history.copy(listOf(beach)) }
        val w = lastWrite(app)
        assertEquals(listOf("Beach.png"), assertIs<ClipWrite.Files>(w[0]).paths.map { File(it).name })
        assertIs<ClipWrite.Image>(w[1])
        assertEquals(ClipWrite.BatchMark, w[2])
        assertEquals(3, w.size)
        assertEquals(listOf("batch 1", "written ${app.clipboard.seq}"), app.fake.clipboardLog.toList())
        assertEquals("Copied “Beach.png”. Paste it anywhere.", app.env.toasts.log.last())
    }

    @Test fun severalFilesAreOneFileListInListOrderWithoutImageData() {
        // Case: own file "Lease.pdf" copied in Explorer, then "Kids.png" and "Budget.xlsx" sent from the iPhone; all three copied.
        // Expected: one write exactly [Files([Budget.xlsx, Kids.png, Lease.pdf] in list order), BatchMark], no Image, no Text; the
        // received two are one batch ("batch 2") whose number the core heard; own write; toast "Copied 3 items.".
        val (app, phone) = app()
        val lease = file("Lease.pdf", "%PDF".toByteArray())
        record(app, NewClip.Content.File(lease.path, nameOnly = false))
        val ids = sendFiles(app, phone, SendItem(FavoriteKind.IMAGE, name = "Kids.png", mime = "image/png", path = png("Kids.png").path),
            SendItem(FavoriteKind.FILE, name = "Budget.xlsx", path = file("Budget.xlsx", "x".toByteArray()).path))
        app.fake.clipboardLog.clear()
        val order = app.env.history.visibleClips.map { it.text }
        core { app.env.history.copy(app.env.history.clips.map { it.id }) }
        val w = lastWrite(app)
        assertEquals(2, w.size)
        assertEquals(order.map { it }, assertIs<ClipWrite.Files>(w[0]).paths.map { File(it).name })
        assertEquals(setOf("Lease.pdf", "Kids.png", "Budget.xlsx"), order.toSet())
        assertEquals(ClipWrite.BatchMark, w[1])
        assertEquals(listOf("batch 2", "written ${app.clipboard.seq}"), app.fake.clipboardLog.toList())
        assertEquals(2, ids.size)
        assertTrue(app.clipboard.holdsOwnWrite())
        assertEquals("Copied 3 items.", app.env.toasts.log.last())
    }

    @Test fun mixedTextAndFilesCopiesTheFilesOnly() {
        // Case: text "Dinner at 7", "Menu.pdf" sent from the iPhone, link "https://a.example/m"; all copied.
        // Expected: one write [Files(["Menu.pdf"]), BatchMark], no text; toast "Copied the files. Text isn't copied with them: copy it on its own.".
        val (app, phone) = app()
        record(app, NewClip.Content.Text("Dinner at 7"))
        sendFiles(app, phone, SendItem(FavoriteKind.FILE, name = "Menu.pdf", path = file("Menu.pdf", "%PDF".toByteArray()).path))
        record(app, NewClip.Content.Link("https://a.example/m"))
        core { app.env.history.refresh() }
        core { app.env.history.copy(app.env.history.clips.map { it.id }) }
        val w = lastWrite(app)
        assertEquals(listOf("Menu.pdf"), assertIs<ClipWrite.Files>(w[0]).paths.map { File(it).name })
        assertEquals(listOf<ClipWrite>(ClipWrite.BatchMark), w.drop(1))
        assertEquals("Copied the files. Text isn't copied with them: copy it on its own.", app.env.toasts.log.last())
    }

    @Test fun notDownloadedAndNameOnlyAreSkippedAndThePcSaysSo() {
        // Case: a picture copied on "MacBook Air" not downloaded (auto-download cap lowered to 1 byte), a name-only file
        // "Secret.key", texts "a" and "b"; all four copied. Then only the picture and the name-only file.
        // Expected: write [Text("b\na")]; toast "Copied 2 of 4. The others aren't on this PC."; then no write and
        // "None of these are on this PC.".
        val (app, _) = app()
        val mac = FakeCore("MacBook Air", DeviceKind.MAC, seed = false)
        FakeCore.link(mac, app.fake)
        app.fake.clipAutoDownloadMaxBytes = 1
        core { mac.recordClip(NewClip(NewClip.Content.ImageData(byteArrayOf(1, 2), "image/png"), null)) }
        waitFor("received") { core { app.core.history("") }.any { it.fromDevice == "MacBook Air" } }
        record(app, NewClip.Content.File(File(dir, "Secret.key").path, nameOnly = true))
        record(app, NewClip.Content.Text("a"))
        record(app, NewClip.Content.Text("b"))
        core { app.env.history.refresh() }
        assertEquals(4, app.env.history.clips.size)
        val writes = app.clipboard.written.size
        core { app.env.history.copy(app.env.history.clips.map { it.id }) }
        assertEquals(listOf<ClipWrite>(ClipWrite.Text("b\na")), lastWrite(app))
        assertEquals("Copied 2 of 4. The others aren't on this PC.", app.env.toasts.log.last())
        val notHere = app.env.history.clips.filter { !it.kind.isTextual }.map { it.id }
        core { app.env.history.copy(notHere) }
        assertEquals(writes + 1, app.clipboard.written.size)
        assertEquals("None of these are on this PC.", app.env.toasts.log.last())
    }

    // The watcher, the batch, the phone

    @Test fun ourCopyIsNotRecordedAgainAndATextCopyEndsAFileBatch() {
        // Case: two files sent from the iPhone copied (a batch); the watcher polls; then two texts copied; the watcher polls.
        // Expected: the first poll records nothing and reports no change (our batch); after the text copy the poll records
        // nothing, the core hears "changed <n>" and the batch is replaced; History still has 4 rows.
        val (app, phone) = app()
        val files = sendFiles(app, phone, SendItem(FavoriteKind.FILE, name = "A.pdf", path = file("A.pdf", byteArrayOf(1)).path),
            SendItem(FavoriteKind.FILE, name = "B.pdf", path = file("B.pdf", byteArrayOf(2)).path))
        val texts = listOf(record(app, NewClip.Content.Text("x")), record(app, NewClip.Content.Text("y")))
        core { app.env.history.refresh() }
        core { app.env.history.copy(files) }
        assertEquals(emptyList(), core { app.env.clipboard.poll() })
        assertEquals(false, app.fake.clipboardBatch?.replaced)
        assertEquals(app.clipboard.seq, app.fake.clipboardBatch?.change)
        core { app.env.history.copy(texts) }
        assertEquals(listOf<ClipWrite>(ClipWrite.Text("y\nx")), lastWrite(app))
        assertEquals(emptyList(), core { app.env.clipboard.poll() })
        waitFor("changed") { app.fake.clipboardLog.contains("changed ${app.clipboard.seq}") }
        assertEquals(true, app.fake.clipboardBatch?.replaced)
        assertEquals(4, core { app.core.history("") }.size)
    }

    @Test fun anOlderPhoneCopyNeverReplacesTheUsersCopy() {
        // Case: History has "a" and "b"; a text copied on "Ann's Pixel" at T; at T + 20 ms the user copies both; History
        // changes. Then a phone copy made after the user's copy arrives.
        // Expected: the older phone copy is not taken (localChangeMs = the user's copy time > T) and the last write stays
        // [Text("b\na")]; the newer one lands [Text("newer phone text")]; items sent here never count as the user's copy.
        val (app, _) = app()
        record(app, NewClip.Content.Text("a"))
        record(app, NewClip.Content.Text("b"))
        Thread.sleep(150)
        core { app.env.history.refresh() }
        assertEquals(0L, app.env.lastUserCopyMs)
        val t = System.currentTimeMillis()
        app.fake.phoneClipAnswer = HistoryClip("p1", FavoriteKind.TEXT, "older phone text", null, t, 16, "", false, false, false, fromDevice = "Ann's Pixel")
        Thread.sleep(20)
        core { app.env.history.copy(app.env.history.clips.map { it.id }) }
        assertTrue(app.env.lastUserCopyMs > t)
        assertEquals(app.env.lastUserCopyMs, app.env.localChangeMs)
        app.fake.simulateHistoryChanged()
        waitFor("asked") { app.fake.phoneClipAsks.isNotEmpty() && app.fake.phoneClipAsks.last() == app.env.lastUserCopyMs }
        Thread.sleep(100)
        assertEquals(emptyList(), app.fake.phoneClipsTaken.toList())
        assertEquals(listOf<ClipWrite>(ClipWrite.Text("b\na")), lastWrite(app))
        Thread.sleep(20)
        app.fake.phoneClipAnswer = HistoryClip("p2", FavoriteKind.TEXT, "newer phone text", null, System.currentTimeMillis(), 16, "", false, false, false, fromDevice = "Ann's Pixel")
        app.fake.simulateHistoryChanged()
        waitFor("landed") { lastWrite(app) == listOf<ClipWrite>(ClipWrite.Text("newer phone text")) }
        assertEquals(listOf("p2"), app.fake.phoneClipsTaken.toList())
    }

    @Test fun itemsSentHereAreNotTheUsersCopy() {
        // Case: two files sent from the iPhone land on the clipboard by themselves.
        // Expected: lastUserCopyMs stays 0.
        val (app, phone) = app()
        sendFiles(app, phone, SendItem(FavoriteKind.FILE, name = "A.pdf", path = file("A.pdf", byteArrayOf(1)).path),
            SendItem(FavoriteKind.FILE, name = "B.pdf", path = file("B.pdf", byteArrayOf(2)).path))
        assertEquals(0L, app.env.lastUserCopyMs)
    }

    // Favorites

    @Test fun severalFavoritesTextJoinedFilesOnlyAndSingle() {
        // Case: sample favorites. (1) "Router admin" (code) and "Wi-Fi at grandma's" (pinned, listed first), ids reversed;
        // (2) "Wi-Fi…", "Passport scan" (image) and "Flight tickets.pdf"; (3) only "Lemon cake recipe" (link).
        // Expected: (1) [Text("Network: Garden-5G\nPassword: sunflower42\nssh admin@192.168.1.1")], "Copied 2 items.";
        // (2) one Files write with the two files in list order (passport.jpg, Flight tickets.pdf), no Image/Text, toast
        // "Copied the files. Text isn't copied with them: copy it on its own."; (3) [Text(url)], "Copied “Lemon cake recipe”. Paste it anywhere.";
        // each copy counts as the user's copy (lastUserCopyMs set).
        val app = TestApp(FakeCore("Ann's PC", DeviceKind.WINDOWS))
        val lib = app.env.library
        core { lib.reload() }
        fun id(title: String) = lib.items.first { it.title == title }.id
        assertTrue(core { lib.copy(listOf(id("Router admin"), id("Wi-Fi at grandma's"))) })
        assertEquals(listOf<ClipWrite>(ClipWrite.Text("Network: Garden-5G\nPassword: sunflower42\nssh admin@192.168.1.1")), lastWrite(app))
        assertEquals("Copied 2 items.", app.env.toasts.log.last())
        assertTrue(app.env.lastUserCopyMs > 0)
        val fileOrder = lib.items.filter { it.title == "Passport scan" || it.title == "Flight tickets.pdf" }.map { it.id }
        assertTrue(core { lib.copy(listOf(id("Flight tickets.pdf"), id("Wi-Fi at grandma's"), id("Passport scan"))) })
        val w = lastWrite(app)
        assertEquals(1, w.size)
        val names = assertIs<ClipWrite.Files>(w[0]).paths.map { File(it).name }
        assertEquals(fileOrder.map { fid -> core { app.core.favorite(fid) }.filePath!!.let { File(it).name } }, names)
        assertEquals(setOf("passport.jpg", "Flight tickets.pdf"), names.toSet())
        assertEquals("Copied the files. Text isn't copied with them: copy it on its own.", app.env.toasts.log.last())
        assertTrue(core { lib.copy(listOf(id("Lemon cake recipe"))) })
        assertEquals(listOf<ClipWrite>(ClipWrite.Text("https://example.com/lemon-cake")), lastWrite(app))
        assertEquals("Copied “Lemon cake recipe”. Paste it anywhere.", app.env.toasts.log.last())
    }

    @Test fun menusOfferCopyNItemsAndMarkTeamCollections() {
        // Case: History menu for one clip and for a selection of 2; Favorites "Move to" for two favorites.
        // Expected: one clip: starts with "Copy"; 2: "Copy 2 Items", "Save to collection", "—", "Remove 2 Items";
        // Move to: Unsorted, —, then every collection with Team ones as "Recipes · Team".
        val app = TestApp(FakeCore("Ann's PC", DeviceKind.WINDOWS, seed = false))
        app.fake.let { core { it.createCollection("Trip to Lisbon", null) } }
        val r = core { app.fake.createCollection("Recipes", null) }
        core { app.fake.setCollectionTeam(r, true) }
        record(app, NewClip.Content.Text("a"))
        record(app, NewClip.Content.Text("b"))
        core { app.env.history.refresh() }
        core { app.env.library.reload() }
        val clips = app.env.history.clips
        assertEquals("Copy", labels(historyMenu(app.env, clips.take(1))).first())
        assertEquals(listOf("Copy 2 Items", "Save to collection", "—", "Remove 2 Items"), labels(historyMenu(app.env, clips)))
        val move = FavoriteMenu(app.env, listOf("x", "y")).filterIsInstance<MenuEntry.Sub>().first { it.label == "Move to" }
        val expected = listOf("Unsorted", "—") + app.env.library.collections.map { if (it.team) it.name + " · Team" else it.name }
        assertEquals(expected, labels(move.items))
        assertTrue(labels(move.items).contains("Recipes · Team"))
        assertTrue(labels(move.items).contains("Trip to Lisbon"))
    }

    // Keyboard and the multi-select panel (Compose UI)

    @Test fun ctrlCInTheListCopiesTheSelectionCtrlAAndThePanel() = runComposeUiTest {
        // Case: History with "Dentist Tuesday 9:00", the link and "git pull"; click "Dentist…", Ctrl+click the link, Ctrl+C on
        // the list; then Ctrl+A; the panel's Copy.
        // Expected: after Ctrl+C one new write [Text("https://school.example/menu\nDentist Tuesday 9:00")] and toast "Copied 2 items.";
        // Ctrl+A selects all 3 and the panel shows "3 selected"; its Copy writes all three in list order.
        val app = TestApp(FakeCore("Ann's PC", DeviceKind.WINDOWS, seed = false))
        record(app, NewClip.Content.Text("Dentist Tuesday 9:00"))
        record(app, NewClip.Content.Link("https://school.example/menu"))
        record(app, NewClip.Content.Code("git pull"))
        show(app)
        app.env.library.select(SidebarItem.History)
        waitForText("Dentist Tuesday 9:00")
        onNodeWithTag("clip.Dentist Tuesday 9:00").performClick()
        onNodeWithTag("clip.https://school.example/menu").performKeyInput { keyDown(Key.CtrlLeft) }
        onNodeWithTag("clip.https://school.example/menu").performMouseInput { click() }
        onNodeWithTag("clip.https://school.example/menu").performKeyInput { keyUp(Key.CtrlLeft) }
        waitFor { app.env.history.selection.size == 2 }
        waitForTag("history.bulkPanel")
        onNodeWithText("2 selected").assertExists()
        val before = app.clipboard.written.size
        onNodeWithTag("history.list").performKeyInput { withKeyDown(Key.CtrlLeft) { pressKey(Key.C) } }
        waitFor { app.clipboard.written.size == before + 1 }
        assertEquals(listOf<ClipWrite>(ClipWrite.Text("https://school.example/menu\nDentist Tuesday 9:00")), app.clipboard.written.last())
        waitToast(app, "Copied 2 items.")
        onNodeWithTag("history.list").performKeyInput { withKeyDown(Key.CtrlLeft) { pressKey(Key.A) } }
        waitFor { app.env.history.selection.size == 3 }
        waitForText("3 selected")
        onNodeWithTag("history.bulk.copy").performClick()
        waitFor { app.clipboard.written.size == before + 2 }
        assertEquals(listOf<ClipWrite>(ClipWrite.Text("git pull\nhttps://school.example/menu\nDentist Tuesday 9:00")), app.clipboard.written.last())
    }

    @Test fun ctrlCInTheSearchFieldIsNotTheListsCopy() = runComposeUiTest {
        // Case: two clips selected in History; the search field focused (typed "e", nothing selected in it); Ctrl+C there.
        // Expected: FaveShare writes nothing to the clipboard and shows no copy toast (the text field handles the key).
        val app = TestApp(FakeCore("Ann's PC", DeviceKind.WINDOWS, seed = false))
        record(app, NewClip.Content.Text("Dentist Tuesday 9:00"))
        record(app, NewClip.Content.Text("Swim class"))
        show(app)
        app.env.library.select(SidebarItem.History)
        waitForText("Swim class")
        app.env.history.selection = app.env.history.clips.map { it.id }.toSet()
        onNodeWithTag("history.search").performClick()
        onNodeWithTag("history.search").performTextInput("e")
        val before = app.clipboard.written.size
        app.env.toasts.log.clear()
        onNodeWithTag("history.search").performKeyInput { withKeyDown(Key.CtrlLeft) { pressKey(Key.C) } }
        waitForIdle()
        Thread.sleep(150)
        assertEquals(before, app.clipboard.written.size)
        assertTrue(app.env.toasts.log.none { it.startsWith("Copied") })
    }
}
