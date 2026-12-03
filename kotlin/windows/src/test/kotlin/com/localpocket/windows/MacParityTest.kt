package com.localpocket.windows

import androidx.compose.ui.input.key.Key
import androidx.compose.ui.test.*
import com.localpocket.core.*
import com.localpocket.windows.model.SidebarItem
import com.localpocket.windows.model.Toasts
import com.localpocket.windows.platform.ClipFormats
import com.localpocket.windows.platform.FakeSnapshot
import com.localpocket.windows.platform.FlashTarget
import com.localpocket.windows.platform.NoAttention
import com.localpocket.windows.platform.Os
import com.localpocket.windows.platform.TaskbarFlash
import com.localpocket.windows.ui.detailDragTransferable
import com.localpocket.windows.ui.favoriteDragTransferable
import org.junit.jupiter.api.Assumptions.assumeFalse
import java.awt.datatransfer.DataFlavor
import java.awt.image.BufferedImage
import java.io.ByteArrayOutputStream
import java.io.File
import javax.imageio.ImageIO
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * Windows behaves like the Mac app: the Go shortcuts (Ctrl+1…4 = ⌘1…4), Save Clipboard to
 * Favorites (Ctrl+Shift+S = ⇧⌘S) from any screen, dragging the detail preview out, and asking for
 * attention (taskbar flash = Dock bounce) when an invitation or join request arrives.
 */
@OptIn(ExperimentalTestApi::class)
class MacParityTest {

    private fun trip(app: TestApp) = core { app.core.collections() }.first { it.name == "Trip to Lisbon" }.id

    /** Every screen of the main window (the sidebar is on all of them). */
    private fun screens(app: TestApp) = listOf(
        SidebarItem.All, SidebarItem.Unsorted, SidebarItem.Collection(trip(app)),
        SidebarItem.History, SidebarItem.Trash, SidebarItem.Devices, SidebarItem.Settings,
    )

    /** Ctrl(+Shift)+[key] with the keyboard focus in the window (on a sidebar row, there on every screen). */
    private fun ComposeUiTest.ctrl(key: Key, shift: Boolean = false) {
        onNodeWithTag("sidebar.All").requestFocus()
        onNodeWithTag("sidebar.All").performKeyInput {
            withKeyDown(Key.CtrlLeft) { if (shift) withKeyDown(Key.ShiftLeft) { pressKey(key) } else pressKey(key) }
        }
        waitForIdle()
    }

    private fun ComposeUiTest.goTo(app: TestApp, item: SidebarItem) {
        runOnIdle { app.env.library.select(item) }
        waitFor { app.env.library.sidebar == item }
        // Favorites screens load their list and select the first row on their own; let that finish.
        if (item.showsFavorites) waitFor { app.env.library.items.isNotEmpty() && app.env.library.detail?.id in app.env.library.selection }
        waitForIdle()
    }

    /** A [w]×30 picture of noise (so each one has its own size: FakeCore treats same name + size as already saved). */
    private fun png(w: Int): ByteArray {
        val img = BufferedImage(w, 30, BufferedImage.TYPE_INT_RGB)
        val rnd = java.util.Random(w.toLong())
        for (x in 0 until w) for (y in 0 until 30) img.setRGB(x, y, rnd.nextInt(0xFFFFFF))
        return ByteArrayOutputStream().also { ImageIO.write(img, "png", it) }.toByteArray()
    }

    // MARK: Go shortcuts

    @Test fun goShortcutsMatchTheMacFromEveryScreen() = runComposeUiTest {
        // Case: from each of the 7 screens (All, Unsorted, a collection, History, Recently deleted, Devices, Settings)
        // press Ctrl+1, Ctrl+2, Ctrl+3 and Ctrl+4 (the Mac's Go menu ⌘1…⌘4).
        // Expected: Ctrl+1 → All Favorites, Ctrl+2 → History, Ctrl+3 → Recently deleted (Trash), Ctrl+4 → Devices, every time.
        val app = TestApp(); show(app)
        waitForText("Wi-Fi at grandma's")
        val go = listOf(Key.One to SidebarItem.All, Key.Two to SidebarItem.History, Key.Three to SidebarItem.Trash, Key.Four to SidebarItem.Devices)
        for (start in screens(app)) for ((key, target) in go) {
            goTo(app, start)
            ctrl(key)
            waitFor { app.env.library.sidebar == target }
            assertEquals(target, app.env.library.sidebar, "Ctrl+$key from $start")
        }
        // And each screen really shows: Recently deleted's empty state after Ctrl+3, Devices after Ctrl+4.
        ctrl(Key.Three); waitForText("Nothing deleted")
        ctrl(Key.Four); waitForText("My devices")
    }

    @Test fun newShortcutsMatchTheMac() = runComposeUiTest {
        // Case: Ctrl+N from History, from the Trip to Lisbon collection and from Devices; Ctrl+Shift+N from History.
        // Expected: like ⌘N, History and Devices switch to All and the collection stays, with the New favorite sheet each time;
        // like ⇧⌘N, Ctrl+Shift+N switches to All and opens the collection editor (new, no name).
        val app = TestApp(); show(app)
        waitForText("Wi-Fi at grandma's")
        val lib = app.env.library
        for ((start, expected) in listOf(SidebarItem.History to SidebarItem.All, SidebarItem.Collection(trip(app)) to SidebarItem.Collection(trip(app)),
                SidebarItem.Devices to SidebarItem.All)) {
            goTo(app, start)
            ctrl(Key.N)
            waitForTag("newFavorite")
            assertEquals(expected, lib.sidebar, "Ctrl+N from $start")
            assertTrue(lib.showNewFavorite)
            runOnIdle { lib.showNewFavorite = false }
            waitGone("newFavorite")
        }
        goTo(app, SidebarItem.History)
        ctrl(Key.N, shift = true)
        waitForTag("collectionEditor")
        assertEquals(SidebarItem.All, lib.sidebar)
        assertNull(lib.collectionEditor!!.collectionId)
        assertEquals("", lib.collectionEditor!!.name)
    }

    // MARK: Save Clipboard to Favorites (Ctrl+Shift+S)

    @Test fun saveClipboardShortcutFromEveryScreen() = runComposeUiTest {
        // Case: on All, History, Devices and Recently deleted, another app copied (1) text, (2) a link, (3) a picture
        // (PNG only, like a screenshot), (4) a file from File Explorer; press Ctrl+Shift+S each time.
        // Expected: one new favorite each time, selected, toast "Saved to Favorites": TEXT with that text, LINK with the URL,
        // IMAGE "Pasted image <time>.png", FILE named like the file. Text and links go to All (like the Mac's createText);
        // pictures and files are saved where you are (the Mac's importFiles doesn't switch screens), so History,
        // Devices and Recently deleted stay.
        val app = TestApp(); show(app)
        waitForText("Wi-Fi at grandma's")
        val lib = app.env.library
        var n = 0
        for (start in listOf(SidebarItem.All, SidebarItem.History, SidebarItem.Devices, SidebarItem.Trash)) {
            n++
            val text = "Pick up dry cleaning Friday $n"
            val link = "https://school.example/term-$n"
            val file = File(app.dataDir, "packing-list-$n.txt").apply { writeText("Socks, $n hats") }
            val cases = listOf(
                Triple(FakeSnapshot(setOf(ClipFormats.TEXT), text = text), FavoriteKind.TEXT, true),
                Triple(FakeSnapshot(setOf(ClipFormats.TEXT), text = link), FavoriteKind.LINK, true),
                Triple(FakeSnapshot(setOf(ClipFormats.PNG), png = png(40 + 10 * n)), FavoriteKind.IMAGE, false),
                Triple(FakeSnapshot(setOf(ClipFormats.HDROP), files = listOf(file.path)), FavoriteKind.FILE, false),
            )
            for ((snap, kind, toAll) in cases) {
                goTo(app, start)
                val before = core { app.core.favorites(FavoriteQuery("", limit = 500)) }.map { it.id }.toSet()
                val toastsBefore = app.env.toasts.log.count { it == "Saved to Favorites" }
                app.clipboard.copy(snap)
                ctrl(Key.S, shift = true)
                waitFor { core { app.core.favorites(FavoriteQuery("", limit = 500)) }.size == before.size + 1 }
                val added = core { app.core.favorites(FavoriteQuery("", limit = 500)) }.single { it.id !in before }
                assertEquals(kind, added.kind, "$kind from $start")
                waitFor { lib.detail?.id == added.id }
                assertEquals(setOf(added.id), lib.selection)
                when (kind) {
                    FavoriteKind.TEXT -> assertEquals(text, lib.detail!!.body)
                    FavoriteKind.LINK -> assertEquals(link, lib.detail!!.body)
                    FavoriteKind.IMAGE -> assertTrue(Regex("Pasted image .+\\.png").matches(added.title), added.title)
                    else -> assertEquals("packing-list-$n.txt", added.title)
                }
                assertEquals(if (toAll && !start.showsFavorites) SidebarItem.All else start, lib.sidebar, "$kind from $start")
                runCatching { waitFor { app.env.toasts.log.count { it == "Saved to Favorites" } == toastsBefore + 1 } }
                assertEquals(toastsBefore + 1, app.env.toasts.log.count { it == "Saved to Favorites" }, "$kind from $start: ${app.env.toasts.log.takeLast(3)}")
            }
        }
    }

    @Test fun saveClipboardShortcutWithAnEmptyClipboard() = runComposeUiTest {
        // Case: Ctrl+Shift+S on All, History, Devices and Recently deleted with nothing on the clipboard, then with only
        // spaces and line breaks copied.
        // Expected: toast "The clipboard is empty." each time (8 in all); no favorite added; the screen and selection unchanged.
        val app = TestApp(); show(app)
        waitForText("Wi-Fi at grandma's")
        val lib = app.env.library
        val count = core { app.core.favorites(FavoriteQuery("", limit = 500)) }.size
        var expectedToasts = 0
        for (snap in listOf(null, FakeSnapshot(setOf(ClipFormats.TEXT), text = "  \n\t "))) {
            app.clipboard.current = snap
            for (start in listOf(SidebarItem.All, SidebarItem.History, SidebarItem.Devices, SidebarItem.Trash)) {
                goTo(app, start)
                val selection = lib.selection
                ctrl(Key.S, shift = true)
                expectedToasts++
                waitFor { app.env.toasts.log.count { it == "The clipboard is empty." } == expectedToasts }
                assertEquals(start, lib.sidebar)
                assertEquals(selection, lib.selection)
            }
        }
        assertEquals(8, app.env.toasts.log.count { it == "The clipboard is empty." })
        assertEquals(count, core { app.core.favorites(FavoriteQuery("", limit = 500)) }.size)
    }

    @Test fun ctrlVStaysAFavoritesOnlyPaste() = runComposeUiTest {
        // Case: text on the clipboard; Ctrl+V on History (where Ctrl+V isn't Save Clipboard), then Ctrl+Shift+S there.
        // Expected: Ctrl+V adds nothing and stays on History; Ctrl+Shift+S saves it (one new TEXT favorite, now on All).
        val app = TestApp(); show(app)
        waitForText("Wi-Fi at grandma's")
        val count = core { app.core.favorites(FavoriteQuery("", limit = 500)) }.size
        app.clipboard.copy(FakeSnapshot(setOf(ClipFormats.TEXT), text = "Dentist Thursday 9:00"))
        goTo(app, SidebarItem.History)
        ctrl(Key.V)
        assertEquals(SidebarItem.History, app.env.library.sidebar)
        assertEquals(count, core { app.core.favorites(FavoriteQuery("", limit = 500)) }.size)
        ctrl(Key.S, shift = true)
        waitFor { app.env.library.detail?.body == "Dentist Thursday 9:00" }
        assertEquals(count + 1, core { app.core.favorites(FavoriteQuery("", limit = 500)) }.size)
        assertEquals(SidebarItem.All, app.env.library.sidebar)
    }

    // MARK: Dragging the detail preview out

    @Test fun detailPreviewDragsTheFileOnlyWhenDownloaded() {
        // Case: "Flight tickets.pdf" (on this PC) in the detail panel; the same favorite as not downloaded (REMOTE), with and
        // without the list's cached path; a text favorite; and the list row's drag for the REMOTE file.
        // Expected: the downloaded file drags as exactly [its file]; not downloaded → no drag (null) even with a cached path;
        // the detail of a text favorite drags nothing from the preview path (textual previews keep text selection, the list
        // row drags the text); the list row for the REMOTE file without a cached path → null.
        val app = TestApp()
        val lib = app.env.library
        val pdf = core { app.core.favorites(FavoriteQuery("Flight")) }.single()
        val d = core { app.core.favorite(pdf.id) }
        assertEquals(AssetLocalState.LOCAL, d.summary.localState)
        val path = assertNotNull(d.filePath)

        val tr = assertNotNull(detailDragTransferable(lib, d))
        assertTrue(tr.isDataFlavorSupported(DataFlavor.javaFileListFlavor))
        assertEquals(listOf(File(path)), tr.getTransferData(DataFlavor.javaFileListFlavor))

        val remote = d.copy(summary = d.summary.copy(localState = AssetLocalState.REMOTE))
        assertNull(detailDragTransferable(lib, remote))
        assertNull(favoriteDragTransferable(lib, remote.summary))
        core { lib.filePath(pdf.id) } // the list's prefetch fills the cache
        assertNull(detailDragTransferable(lib, remote))
        assertEquals(listOf(File(path)), detailDragTransferable(lib, d)!!.getTransferData(DataFlavor.javaFileListFlavor))

        val text = core { app.core.favorites(FavoriteQuery("School")) }.single()
        val listText = assertNotNull(favoriteDragTransferable(lib, text))
        assertEquals("Tuesdays 15:30, gate B", listText.getTransferData(DataFlavor.stringFlavor))
        assertFalse(listText.isDataFlavorSupported(DataFlavor.javaFileListFlavor))
    }

    @Test fun detailPreviewIsADragSourceForFiles() = runComposeUiTest {
        // Case: select "Flight tickets.pdf", then "Passport scan" (an image), then "School pickup" (text) in the list.
        // Expected: the file and image previews sit in the drag source ("detail.preview"); the text preview doesn't
        // (it stays selectable), but its body is shown.
        val app = TestApp(); show(app)
        waitForText("Flight tickets.pdf")
        onNodeWithTag("row.Flight tickets.pdf").performClick()
        waitFor { app.env.library.detail?.summary?.title == "Flight tickets.pdf" }
        waitForTag("detail.preview")
        onNodeWithTag("row.Passport scan").performClick()
        waitFor { app.env.library.detail?.summary?.title == "Passport scan" }
        waitForTag("detail.preview")
        onNodeWithTag("row.School pickup").performClick()
        waitFor { app.env.library.detail?.summary?.title == "School pickup" }
        waitGone("detail.preview")
        onNodeWithTag("detail.body").assertTextContains("Tuesdays 15:30, gate B")
    }

    // MARK: Attention for invitations and join requests

    @Test fun attentionOncePerInvitation() = runComposeUiTest {
        // Case: Wen's Mac invites this PC (core event); it closes; a second invitation handled directly; then other events
        // (an item arriving, the invitation closing, nearby changes).
        // Expected: the invitation prompt shows and attention is requested exactly once per invitation (1, then 2);
        // the other events request nothing (still 2).
        val app = TestApp(); show(app)
        waitForText("Wi-Fi at grandma's")
        assertEquals(0, app.attention.requests)
        val inv = app.fake.simulateIncomingInvite(from = "Wen's Mac", person = "Wen", mine = false)
        waitForTag("invitePrompt")
        waitFor { app.attention.requests == 1 }
        runOnIdle { app.env.handle(CoreEvent.InviteClosed(inv.id)) }
        waitGone("invitePrompt")
        runOnIdle { app.env.handle(CoreEvent.InviteReceived(inv.copy(id = inv.id + 1u))) }
        waitForTag("invitePrompt")
        assertEquals(2, app.attention.requests)
        runOnIdle {
            app.env.handle(CoreEvent.ItemArrived("x", "Lunch menu", "Wen's Mac"))
            app.env.handle(CoreEvent.InviteClosed(inv.id + 1u))
            app.env.handle(CoreEvent.NearbyChanged)
        }
        waitForIdle()
        assertEquals(2, app.attention.requests)
    }

    @Test fun deviceInAnotherGroupIsAWarning() = runComposeUiTest {
        // Case: PeerInOtherGroup("172.168.21.41:52346") — an address entered by hand reached a device of another group.
        // Expected: the warning toast "The device at 172.168.21.41 is in another group. Add it with Add my device."
        // (host only), as on the Mac; no invitation prompt, no attention request.
        val app = TestApp(); show(app)
        waitForText("Wi-Fi at grandma's")
        runOnIdle { app.env.handle(CoreEvent.PeerInOtherGroup("172.168.21.41:52346")) }
        waitForText("The device at 172.168.21.41 is in another group. Add it with Add my device.")
        assertEquals(Toasts.Style.WARNING, app.env.toasts.current?.style)
        assertEquals(0, app.attention.requests)
    }

    @Test fun attentionOncePerJoinRequest() = runComposeUiTest {
        // Case: Anna asks to join this PC's shared group (core event), declined; Ben asks; his request closes.
        // Expected: the join prompt each time and exactly one request per join request (1, then 2); closing adds none.
        val join = TestApp(); show(join)
        join.fake.simulateIncomingJoinRequest("Anna")
        waitForTag("joinRequest")
        waitFor { join.attention.requests == 1 }
        onNodeWithTag("joinRequest.decline").performClick()
        waitGone("joinRequest")
        join.fake.simulateIncomingJoinRequest("Ben", DeviceKind.ANDROID)
        waitForTag("joinRequest")
        waitFor { join.attention.requests == 2 }
        join.fake.simulateJoinRequestClosed()
        waitGone("joinRequest")
        assertEquals(2, join.attention.requests)
    }

    private class FakeTarget(var focused: Boolean) : FlashTarget {
        var flashes = 0
        override val isFocused get() = focused
        override fun flash() { flashes++ }
    }

    @Test fun taskbarFlashOnlyOnWindowsAndOnlyWhenNotFocused() {
        // Case: TaskbarFlash off Windows (window attached, not focused); on Windows without a window yet; on Windows with an
        // unfocused window (two requests), a focused one, and one whose flash throws.
        // Expected: off Windows nothing runs (no scheduled check, 0 flashes); no window → nothing; unfocused → 1 flash per
        // request (2); focused → 0; a failing flash is swallowed.
        var scheduled = 0
        val now: (() -> Unit) -> Unit = { scheduled++; it() }

        val off = TaskbarFlash(onWindows = false, later = now)
        val t1 = FakeTarget(focused = false); off.attach(t1)
        off.request()
        assertEquals(0, scheduled); assertEquals(0, t1.flashes)

        val noWindow = TaskbarFlash(onWindows = true, later = now)
        noWindow.request()
        assertEquals(0, scheduled)

        val win = TaskbarFlash(onWindows = true, later = now)
        val t2 = FakeTarget(focused = false); win.attach(t2)
        win.request(); win.request()
        assertEquals(2, t2.flashes)
        t2.focused = true
        win.request()
        assertEquals(2, t2.flashes)
        assertEquals(3, scheduled)

        val failing = TaskbarFlash(onWindows = true, later = now)
        failing.attach(object : FlashTarget { override val isFocused = false; override fun flash() = error("no HWND") })
        failing.request()
        assertEquals(4, scheduled)
    }

    @Test fun defaultTaskbarFlashIsANoOpOffWindows() {
        // Case: the app's own TaskbarFlash() (platform check, real Swing timer) on this Mac with an unfocused window attached;
        // and the services tests and dev runs use.
        // Expected: no flash after the timer would have fired (600 ms); Services.fakes() asks nobody (NoAttention).
        assumeFalse(Os.isWindows)
        val flash = TaskbarFlash()
        val t = FakeTarget(focused = false); flash.attach(t)
        flash.request()
        Thread.sleep(600)
        assertEquals(0, t.flashes)
        assertTrue(Services.fakes().attention is NoAttention)
    }
}
