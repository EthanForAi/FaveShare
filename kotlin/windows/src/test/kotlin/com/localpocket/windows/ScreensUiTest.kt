package com.localpocket.windows

import androidx.compose.ui.input.key.Key
import androidx.compose.ui.test.*
import com.localpocket.core.*
import com.localpocket.shared.fake.FakeCore
import com.localpocket.windows.model.SidebarItem
import com.localpocket.windows.platform.ClipFormats
import com.localpocket.windows.platform.ClipWrite
import com.localpocket.windows.platform.FakeSnapshot
import com.localpocket.windows.platform.HotKeyShortcut
import com.localpocket.windows.platform.NoHotKeyService
import com.localpocket.windows.ui.QuickPanelContent
import com.localpocket.windows.ui.SettingsScreen
import java.io.File
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** Compose desktop UI tests for every screen and flow, against FakeCore (design §7). */
@OptIn(ExperimentalTestApi::class)
class ScreensUiTest {

    // MARK: Main window and sidebar

    @Test fun sidebarSectionsAndCounts() = runComposeUiTest {
        // Case: the seeded library (6 favorites, collections Recipes (Team) and Trip to Lisbon) in a group.
        // Expected: sidebar shows Favorites/All 6, Only me and Team sections with their collections, Only on this PC, Sync; the list shows 6 rows.
        val app = TestApp(); show(app)
        waitForText("Wi-Fi at grandma's")
        onNodeWithTag("sidebar.All").assertExists()
        onNodeWithText("Only on this PC").assertExists()
        onNodeWithText("Only me").assertExists()
        onNodeWithTag("sidebar.Recipes").assertExists()
        onNodeWithTag("sidebar.Trip to Lisbon").assertExists()
        assertEquals(6, app.env.library.allCount)
        assertEquals(6, onAllNodes(tagPrefix("row.")).fetchSemanticsNodes().size)
        onNodeWithText("6 items").assertExists()
    }

    @Test fun sidebarNavigation() = runComposeUiTest {
        // Case: clicking History, Recently deleted, Devices, Settings and a collection in the sidebar.
        // Expected: each screen's title appears; the collection shows only its favorite.
        val app = TestApp(); show(app)
        waitForText("Wi-Fi at grandma's")
        onNodeWithTag("sidebar.History").performClick(); waitForText("History is empty")
        onNodeWithTag("sidebar.Recently deleted").performClick(); waitForText("Nothing deleted")
        onNodeWithTag("sidebar.Devices").performClick(); waitForText("My devices")
        onNodeWithTag("sidebar.Settings").performClick(); waitForText("Clipboard History")
        onNodeWithTag("sidebar.Trip to Lisbon").performClick(); waitForText("Flight tickets.pdf")
        waitFor { onAllNodes(tagPrefix("row.")).fetchSemanticsNodes().size == 1 }
    }

    @Test fun toolbarStatusAndQuickPanelButton() = runComposeUiTest {
        // Case: the toolbar band with no other device, and its quick panel button.
        // Expected: pill "No other devices yet"; the button shows Ctrl+Alt+V and opens the quick panel.
        val app = TestApp(); show(app)
        waitForText("No other devices yet")
        onNodeWithText("Ctrl+Alt+V").assertExists()
        onNodeWithTag("toolbar.quickPanel").performClick()
        assertTrue(app.env.quickPanelVisible)
    }

    // MARK: Favorites

    @Test fun searchAndTypeFilter() = runComposeUiTest {
        // Case: typing "lemon" in search, clearing it, then the Links chip.
        // Expected: only "Lemon cake recipe"; after clearing and choosing Links, still only that link.
        val app = TestApp(); show(app)
        waitForText("Wi-Fi at grandma's")
        onNodeWithTag("favorites.search").performTextInput("lemon")
        waitFor { app.env.library.items.map { it.title } == listOf("Lemon cake recipe") }
        onNodeWithContentDescription("Clear search").performClick()
        waitFor { app.env.library.items.size == 6 }
        onNodeWithTag("chip.LINKS").performClick()
        waitFor { app.env.library.items.map { it.title } == listOf("Lemon cake recipe") }
        onNodeWithTag("chip.TEXT").performClick()
        waitFor { app.env.library.items.map { it.title }.toSet() == setOf("Wi-Fi at grandma's", "School pickup", "Router admin") }
    }

    @Test fun selectingShowsDetail() = runComposeUiTest {
        // Case: clicking the "School pickup" row.
        // Expected: the detail panel shows its body, "Where it lives" and the Copy button.
        val app = TestApp(); show(app)
        waitForText("School pickup")
        onNodeWithTag("row.School pickup").performClick()
        waitFor { app.env.library.detail?.summary?.title == "School pickup" }
        onNodeWithTag("detail.body").assertTextContains("Tuesdays 15:30, gate B")
        onNodeWithText("Where it lives").assertExists()
        onNodeWithTag("detail.copy").assertExists()
    }

    @Test fun newFavoriteSheet() = runComposeUiTest {
        // Case: New → title + a link body → Save; then New with an empty body.
        // Expected: a LINK favorite "Bus timetable" is created and selected with toast "Saved to Favorites"... in a group without peers; empty body shows the error and keeps the sheet.
        val app = TestApp(); show(app)
        waitForText("Wi-Fi at grandma's")
        onNodeWithTag("favorites.new").performClick()
        waitForTag("newFavorite")
        onNodeWithTag("newFavorite.title").performTextInput("Bus timetable")
        onNodeWithTag("newFavorite.body").performTextInput("https://bus.example/42")
        onNodeWithText("Saved as a link").assertExists()
        onNodeWithTag("newFavorite.save").performClick()
        waitGone("newFavorite")
        waitFor { app.env.library.detail?.summary?.title == "Bus timetable" }
        assertEquals(FavoriteKind.LINK, app.env.library.detail!!.summary.kind)
        waitToast(app, "Saved to Favorites")
        onNodeWithTag("favorites.new").performClick()
        waitForTag("newFavorite")
        onNodeWithTag("newFavorite.save").performClick()
        waitForText("Add some text or a link first.")
        onNodeWithTag("newFavorite").assertExists()
    }

    @Test fun copyWritesTheClipboard() = runComposeUiTest {
        // Case: Copy in the detail panel of a text favorite, then double-click a row, then Ctrl+C on the list.
        // Expected: the body on the clipboard as our own write each time; toast "Copied “School pickup”. Paste it anywhere."
        val app = TestApp(); show(app)
        waitForText("School pickup")
        onNodeWithTag("row.School pickup").performClick()
        waitFor { app.env.library.detail?.summary?.title == "School pickup" }
        onNodeWithTag("detail.copy").performClick()
        waitFor { app.clipboard.written.size == 1 }
        assertEquals(listOf<ClipWrite>(ClipWrite.Text("Tuesdays 15:30, gate B")), app.clipboard.written[0])
        waitToast(app, "Copied “School pickup”. Paste it anywhere.")
        onNodeWithTag("row.Router admin").performMouseInput { doubleClick() }
        waitFor { app.clipboard.written.size == 2 }
        assertEquals(listOf<ClipWrite>(ClipWrite.Text("ssh admin@192.168.1.1")), app.clipboard.written[1])
        onNodeWithTag("favorites.list").performKeyInput { withKeyDown(Key.CtrlLeft) { pressKey(Key.C) } }
        waitFor { app.clipboard.written.size == 3 }
    }

    @Test fun pinAndEditAndTagsAndNotes() = runComposeUiTest {
        // Case: pin the selected favorite, edit its text, add tags "#kids, school", remove "kids", add a note.
        // Expected: pinned + toast; body saved + toast "Saved"; tags [school]; notes stored in the core.
        val app = TestApp(); show(app)
        waitForText("School pickup")
        onNodeWithTag("row.School pickup").performClick()
        waitFor { app.env.library.detail?.summary?.title == "School pickup" }
        val id = app.env.library.detail!!.id
        onNodeWithTag("detail.pin").performClick()
        waitFor { core { app.core.favorite(id) }.summary.pinned }
        waitToast(app, "Pinned to the top on all devices")
        onNodeWithTag("detail.edit").performClick()
        onNodeWithTag("detail.bodyEditor").performTextReplacement("Wednesdays 16:00, gate C")
        onNodeWithTag("detail.saveBody").performClick()
        waitFor { core { app.core.favorite(id) }.body == "Wednesdays 16:00, gate C" }
        waitToast(app, "Saved")
        onNodeWithTag("detail.addTag").performTextInput("#kids, school")
        onNodeWithTag("detail.addTag").performKeyInput { pressKey(Key.Enter) }
        waitFor { core { app.core.favorite(id) }.tags == listOf("kids", "school") }
        waitForTag("tag.remove.kids")
        onNodeWithTag("tag.remove.kids").performClick()
        waitFor { core { app.core.favorite(id) }.tags == listOf("school") }
        onNodeWithTag("detail.notes").performClick()
        onNodeWithTag("detail.notes").performTextInput("Bring the blue bag")
        onNodeWithTag("detail.addTag").performClick() // focus leaves Notes → saved
        waitFor { core { app.core.favorite(id) }.notes == "Bring the blue bag" }
    }

    @Test fun deleteConfirmUndo() = runComposeUiTest {
        // Case: Delete key on the selected favorite → confirm dialog → Delete; then Undo in the toast.
        // Expected: dialog titled “Delete “School pickup”?”; the item leaves the list and goes to Recently deleted; Undo restores it.
        val app = TestApp(); show(app)
        waitForText("School pickup")
        onNodeWithTag("row.School pickup").performClick()
        onNodeWithTag("favorites.list").performKeyInput { pressKey(Key.Delete) }
        waitForTag("confirm")
        onNodeWithText("Delete “School pickup”?").assertExists()
        onNodeWithTag("confirm.delete").performClick()
        waitFor { app.env.library.items.none { it.title == "School pickup" } }
        waitFor { app.env.library.trash.any { it.title == "School pickup" } }
        waitForTag("toast.undo")
        onNodeWithTag("toast.undo").performClick()
        waitFor { app.env.library.items.any { it.title == "School pickup" } }
    }

    @Test fun contextMenuMoveTo() = runComposeUiTest {
        // Case: right-click "School pickup" → Move to → Trip to Lisbon.
        // Expected: the favorite is in that collection; toast “Moved to “Trip to Lisbon””.
        val app = TestApp(); show(app)
        waitForText("School pickup")
        onNodeWithTag("row.School pickup").performMouseInput { rightClick() }
        waitForTag("menu.Move to")
        onNodeWithTag("menu.Move to").performClick()
        waitForTag("menu.Trip to Lisbon")
        onNodeWithTag("menu.Trip to Lisbon").performClick()
        waitToast(app, "Moved to “Trip to Lisbon”")
        val trip = core { app.core.collections() }.first { it.name == "Trip to Lisbon" }
        assertEquals(trip.id, core { app.core.favorites(FavoriteQuery("School pickup")) }.single().collectionId)
    }

    @Test fun multiSelectBulkPanel() = runComposeUiTest {
        // Case: click one row, Ctrl+click another, then Delete in the bulk panel.
        // Expected: "2 favorites selected"; confirm titled "Delete 2 favorites?"; both deleted.
        val app = TestApp(); show(app)
        waitForText("School pickup")
        onNodeWithTag("row.School pickup").performClick()
        onNodeWithTag("row.Router admin").performKeyInput { keyDown(Key.CtrlLeft) }
        onNodeWithTag("row.Router admin").performMouseInput { click() }
        onNodeWithTag("row.Router admin").performKeyInput { keyUp(Key.CtrlLeft) }
        waitForText("2 favorites selected")
        onNodeWithTag("bulk.delete").performClick()
        waitForText("Delete 2 favorites?")
        onNodeWithTag("confirm.delete").performClick()
        waitFor { app.env.library.trash.size == 2 }
    }

    @Test fun conflictKeepOne() = runComposeUiTest {
        // Case: a text favorite edited on two devices; the user keeps the other device's version.
        // Expected: the conflict card with both versions; after "Keep this one" for the iPhone, the body is the iPhone text and the card is gone.
        val app = TestApp()
        val id = core { app.core.favorites(FavoriteQuery("School pickup")) }.single().id
        app.fake.simulateConflict(id, "Ann's iPhone", "Thursdays 14:00")
        show(app)
        waitForText("School pickup")
        onNodeWithTag("row.School pickup").performClick()
        waitForTag("conflict")
        onNodeWithText("Edited on both devices").assertExists()
        onNodeWithTag("conflict.keep.Ann's iPhone").performClick()
        waitFor { core { app.core.favorite(id) }.body == "Thursdays 14:00" }
        waitGone("conflict")
        waitToast(app, "Kept the Ann's iPhone version on all devices")
    }

    @Test fun saveAsAndShowInFolder() = runComposeUiTest {
        // Case: "Save as…" on a note, with the Save dialog returning a file.
        // Expected: the dialog suggested "School pickup.txt"; the file holds the body; toast "Saved “picked.txt”".
        val app = TestApp()
        val target = File(app.dataDir, "picked.txt")
        app.desktop.saveTarget = target
        show(app)
        waitForText("School pickup")
        onNodeWithTag("row.School pickup").performClick()
        waitFor { app.env.library.detail?.summary?.title == "School pickup" }
        onNodeWithTag("detail.saveAs").performClick()
        waitFor { target.isFile }
        assertTrue(app.desktop.calls.contains("saveAs School pickup.txt"))
        assertEquals("Tuesdays 15:30, gate B", target.readText())
        waitToast(app, "Saved “picked.txt”")
    }

    @Test fun importFilesAndDuplicates() = runComposeUiTest {
        // Case: Add files picks a file (the Open dialog fake); then the same file again.
        // Expected: saved and selected with toast "Saved to Favorites"; the second time "Saved “<name>”. Already saved in “Unsorted”."; a folder is refused.
        val app = TestApp()
        val f = File(app.dataDir, "menu.pdf").apply { writeBytes(ByteArray(2048) { 7 }) }
        app.desktop.picks = listOf(f)
        show(app)
        waitForText("Wi-Fi at grandma's")
        onNodeWithTag("favorites.addFiles").performClick()
        waitFor { app.env.library.detail?.summary?.title == "menu.pdf" }
        waitToast(app, "Saved to Favorites")
        onNodeWithTag("favorites.addFiles").performClick()
        waitToast(app, "Saved “menu.pdf”. Already saved in “Unsorted”.")
        core { app.env.library.importFiles(listOf(app.dataDir)) }
        waitToast(app, "Folders can't be saved yet. Drop the files inside it.")
    }

    @Test fun pasteSavesClipboard() = runComposeUiTest {
        // Case: Ctrl+V in the Favorites screen with text another app copied.
        // Expected: a new TEXT favorite with that text, selected.
        val app = TestApp(); show(app)
        waitForText("Wi-Fi at grandma's")
        app.clipboard.copy(FakeSnapshot(setOf(ClipFormats.TEXT), text = "Pick up dry cleaning Friday"))
        onNodeWithTag("row.School pickup").performClick()
        onNodeWithTag("favorites.list").performKeyInput { withKeyDown(Key.CtrlLeft) { pressKey(Key.V) } }
        waitFor { app.env.library.detail?.body == "Pick up dry cleaning Friday" }
    }

    // MARK: Collections

    @Test fun createRenameShareDeleteCollection() = runComposeUiTest {
        // Case: New collection "Kids" → rename to "Kids & school" → share with team → make Only me (confirm) → delete (confirm, empty).
        // Expected: each step reflected in the core and the sidebar, with the Mac's toasts and confirmations.
        val app = TestApp(); show(app)
        waitForText("Wi-Fi at grandma's")
        onNodeWithTag("sidebar.newCollection").performClick()
        waitForTag("collectionEditor")
        onNodeWithTag("collectionEditor.name").performTextInput("Kids")
        onNodeWithTag("collectionEditor.save").performClick()
        waitToast(app, "Collection “Kids” created")
        waitFor { (app.env.library.sidebar as? SidebarItem.Collection) != null }
        val kids = core { app.core.collections() }.first { it.name == "Kids" }
        onNodeWithTag("sidebar.Kids").performMouseInput { rightClick() }
        waitForTag("menu.Rename…"); onNodeWithTag("menu.Rename…").performClick()
        waitForTag("collectionEditor")
        onNodeWithTag("collectionEditor.name").performTextReplacement("Kids & school")
        onNodeWithTag("collectionEditor.save").performClick()
        waitFor { core { app.core.collections() }.any { it.name == "Kids & school" } }
        waitForTag("collection.sharing"); onNodeWithTag("collection.sharing").performClick()
        waitForTag("collection.sharing.toggle"); onNodeWithTag("collection.sharing.toggle").performClick()
        waitFor { core { app.core.collections() }.first { it.id == kids.id }.team }
        waitToast(app, "“Kids & school” is shared with your team")
        onNodeWithTag("sidebar.Kids & school").performMouseInput { rightClick() }
        waitForTag("menu.Make Only me…"); onNodeWithTag("menu.Make Only me…").performClick()
        waitForText("Stop sharing “Kids & school” with your team?")
        onNodeWithTag("confirm.unshare").performClick()
        waitFor { !core { app.core.collections() }.first { it.id == kids.id }.team }
        onNodeWithTag("sidebar.Kids & school").performMouseInput { rightClick() }
        waitForTag("menu.Delete…"); onNodeWithTag("menu.Delete…").performClick()
        waitForText("It's empty. This removes it on all your devices.")
        onNodeWithTag("confirm.deleteCollection").performClick()
        waitFor { core { app.core.collections() }.none { it.id == kids.id } }
        waitToast(app, "Collection deleted")
        assertEquals(SidebarItem.All, app.env.library.sidebar)
    }

    @Test fun deleteCollectionWithContents() = runComposeUiTest {
        // Case: deleting "Trip to Lisbon" (1 favorite) choosing "Move them to Unsorted".
        // Expected: the question names 1 favorite; afterwards the favorite is in Unsorted and the collection is gone.
        val app = TestApp(); show(app)
        waitForText("Trip to Lisbon")
        onNodeWithTag("sidebar.Trip to Lisbon").performMouseInput { rightClick() }
        waitForTag("menu.Delete…"); onNodeWithTag("menu.Delete…").performClick()
        waitForText("What should happen to its 1 favorites? Deleted favorites go to Recently deleted on all your devices for 30 days.")
        onNodeWithTag("confirm.moveToUnsorted").performClick()
        waitToast(app, "Collection deleted. Its favorites moved to Unsorted.")
        assertNull(core { app.core.favorites(FavoriteQuery("Flight")) }.single().collectionId)
    }

    // MARK: History

    private fun seedHistory(app: TestApp) = core {
        app.core.recordClip(NewClip(NewClip.Content.Text("Dentist Tuesday 9:00"), "Outlook"))
        app.core.recordClip(NewClip(NewClip.Content.Link("https://school.example/menu"), "Edge"))
    }

    @Test fun historyListStarPinCopy() = runComposeUiTest {
        // Case: two clips; star the text clip, pin the link, copy the link from the side panel.
        // Expected: the star saves it to Favorites; the link is pinned (first); the link is on the clipboard; the privacy note shows until OK.
        val app = TestApp(); seedHistory(app); show(app)
        app.env.library.select(SidebarItem.History)
        waitForText("Dentist Tuesday 9:00")
        onNodeWithText("History stays on this PC.", substring = true).assertExists()
        onNodeWithTag("history.dismissNote").performClick()
        waitFor { onAllNodesWithText("History stays on this PC.", substring = true).fetchSemanticsNodes().isEmpty() }
        assertTrue(app.env.prefs.getBool(com.localpocket.windows.platform.AppPrefs.HISTORY_NOTE_DISMISSED, false))
        onNodeWithTag("star.Dentist Tuesday 9:00").performClick()
        waitFor { core { app.core.favorites(FavoriteQuery("Dentist")) }.size == 1 }
        onNodeWithTag("clip.https://school.example/menu").performMouseInput { rightClick() }
        waitForTag("menu.Pin"); onNodeWithTag("menu.Pin").performClick()
        waitFor { app.env.history.visibleClips.first().pinned }
        onNodeWithTag("clip.https://school.example/menu").performClick()
        onNodeWithTag("history.panel.copy").performClick()
        waitFor { app.clipboard.written.lastOrNull() == listOf<ClipWrite>(ClipWrite.Text("https://school.example/menu")) }
    }

    @Test fun historyPauseAndClear() = runComposeUiTest {
        // Case: Pause History, then Resume from the banner; Clear with confirmation keeps pinned clips.
        // Expected: settings.historyEnabled false then true; after Clear only the pinned clip remains.
        val app = TestApp(); seedHistory(app)
        val link = core { app.core.history("") }.first { it.kind == FavoriteKind.LINK }
        core { app.core.setClipPinned(link.id, true) }
        show(app)
        app.env.library.select(SidebarItem.History)
        waitForText("Dentist Tuesday 9:00")
        onNodeWithTag("history.pause").performClick()
        waitFor { !app.env.settings.settings.historyEnabled }
        waitForText("History is paused.", substring = true)
        onNodeWithTag("history.pause").performClick()
        waitFor { app.env.settings.settings.historyEnabled }
        onNodeWithTag("history.clear").performClick()
        waitForText("Clear History?")
        onNodeWithTag("confirm.clearHistory").performClick()
        waitFor { app.env.history.clips.map { it.id } == listOf(link.id) }
    }

    @Test fun historySearchAndChips() = runComposeUiTest {
        // Case: searching History for "dentist", then the Links chip with an empty search.
        // Expected: only the text clip; then only the link clip.
        val app = TestApp(); seedHistory(app); show(app)
        app.env.library.select(SidebarItem.History)
        waitForText("Dentist Tuesday 9:00")
        onNodeWithTag("history.search").performTextInput("dentist")
        waitFor { app.env.history.visibleClips.map { it.text } == listOf("Dentist Tuesday 9:00") }
        onNodeWithTag("history.search").performTextReplacement("")
        waitFor { app.env.history.clips.size == 2 }
        onNodeWithTag("historyChip.LINKS").performClick()
        waitFor { app.env.history.visibleClips.map { it.text } == listOf("https://school.example/menu") }
    }

    @Test fun historyPictureFromMyIphoneDownloadsByItself() = runComposeUiTest {
        // Case: default cap (200 MB); the PC shows History; FakeCore "iPhone 17" (linked, my device) copies a 1600×1200
        // PNG and never attaches a preview; nobody clicks.
        // Expected: the row has the picture drawn from the file (one image named "IMG_0003.png"), no Download button,
        // and the clip's stored line is "Here until <time>" (the panel shows the picture instead of that line).
        val app = TestApp(FakeCore("Ann's PC", DeviceKind.WINDOWS, seed = false))
        val phone = FakeCore("iPhone 17", DeviceKind.IPHONE, seed = false)
        FakeCore.link(phone, app.fake)
        val png = File(app.dataDir, "IMG_0003.png").apply {
            writeBytes(java.io.ByteArrayOutputStream().also { javax.imageio.ImageIO.write(java.awt.image.BufferedImage(1600, 1200, java.awt.image.BufferedImage.TYPE_INT_RGB), "png", it) }.toByteArray())
        }
        show(app)
        app.env.library.select(SidebarItem.History)
        core { phone.recordClip(NewClip(NewClip.Content.File(png.path, false), null)) }!!
        waitForTag("clip.IMG_0003.png")
        waitFor { app.env.history.clips.singleOrNull()?.receivedFile?.downloaded == true }
        val clip = core { app.core.history("") }.single()
        assertEquals("Here until ${com.localpocket.windows.model.Fmt.time(clip.receivedFile!!.expiresAtMs)}",
            com.localpocket.windows.model.HistoryModel.storedLine(clip))
        waitFor { onAllNodesWithContentDescription("IMG_0003.png").fetchSemanticsNodes().size == 1 }
        assertTrue(onAllNodesWithTag("history.download").fetchSemanticsNodes().isEmpty())
    }

    @Test fun historyPictureFromMyIphoneShowsWhenItsPreviewComesAfterTheClip() = runComposeUiTest {
        // Case: the PC's automatic-download cap is lowered to 1 byte (standing in for a file over 200 MB); FakeCore
        // "iPhone 17" (linked, my device) copies a 1600×1200 PNG; the PC shows History; then the iPhone attaches the
        // 240×180 preview (after the clip, as the apps do); then the PC downloads it.
        // Expected: first the row shows the kind tile (no image named "IMG_0001.png") and the side panel says
        // "Download until <time>" (never "Temporary copy expired"); after the preview the row has the picture (one image
        // named "IMG_0001.png") without any tap; after the download the row still has it.
        val app = TestApp(FakeCore("Ann's PC", DeviceKind.WINDOWS, seed = false).apply { clipAutoDownloadMaxBytes = 1 })
        val phone = FakeCore("iPhone 17", DeviceKind.IPHONE, seed = false)
        FakeCore.link(phone, app.fake)
        fun img(w: Int, h: Int, f: String) = java.io.ByteArrayOutputStream().also {
            javax.imageio.ImageIO.write(java.awt.image.BufferedImage(w, h, java.awt.image.BufferedImage.TYPE_INT_RGB), f, it) }.toByteArray()
        val png = File(app.dataDir, "IMG_0001.png").apply { writeBytes(img(1600, 1200, "png")) }
        val id = core { phone.recordClip(NewClip(NewClip.Content.File(png.path, false), null)) }!!
        show(app)
        app.env.library.select(SidebarItem.History)
        waitForTag("clip.IMG_0001.png")
        val exp = core { app.core.history("") }.single().receivedFile!!.expiresAtMs
        waitForText("Download until ${com.localpocket.windows.model.Fmt.time(exp)}")
        assertTrue(onAllNodesWithText("Temporary copy expired").fetchSemanticsNodes().isEmpty())
        assertTrue(onAllNodesWithContentDescription("IMG_0001.png").fetchSemanticsNodes().isEmpty())
        core { phone.setClipThumbnail(id, img(240, 180, "jpg")) }
        waitFor { onAllNodesWithContentDescription("IMG_0001.png").fetchSemanticsNodes().size == 1 }
        core { app.core.downloadClip(id) }
        waitFor { app.env.history.clips.single().receivedFile?.downloaded == true }
        waitForIdle()
        assertEquals(1, onAllNodesWithContentDescription("IMG_0001.png").fetchSemanticsNodes().size)
    }

    // MARK: Recently deleted

    @Test fun trashRestoreAndPurge() = runComposeUiTest {
        // Case: two deleted favorites: restore one, delete the other now (confirm), then the list is empty.
        // Expected: restored is back in the library; purged is gone for good; "Nothing deleted".
        val app = TestApp()
        val ids = core { app.core.favorites(FavoriteQuery()) }.filter { it.title in setOf("School pickup", "Router admin") }.map { it.id }
        core { app.core.delete(ids) }
        show(app)
        app.env.library.select(SidebarItem.Trash)
        waitForText("School pickup")
        onNodeWithTag("trash.restore.School pickup").performClick()
        waitFor { core { app.core.favorites(FavoriteQuery("School")) }.size == 1 }
        onNodeWithTag("trash.delete.Router admin").performClick()
        waitForText("Delete permanently?")
        onNodeWithTag("confirm.purge").performClick()
        waitForText("Nothing deleted")
        assertTrue(core { app.core.trash() }.isEmpty())
    }

    // MARK: Devices

    @Test fun devicesWithAPeer() = runComposeUiTest {
        // Case: this PC linked with Ann's iPhone (my device); look for password / Add a device / QR controls; remove the iPhone.
        // Expected: both cards ("This PC · 6 favorites", "Nearby · up to date"); no password, change-password or invite-code controls;
        // "Connect to a device by address…" is there; remove confirmation names the iPhone (no "change the password" line).
        val core = FakeCore("Ann's PC", DeviceKind.WINDOWS)
        val phone = FakeCore("Ann's iPhone", DeviceKind.IPHONE)
        FakeCore.link(core, phone)
        val app = TestApp(core); show(app)
        app.env.library.select(SidebarItem.Devices)
        waitForTag("member.Ann's iPhone")
        onNodeWithText("This PC · 6 favorites").assertExists()
        onNodeWithText("Nearby · up to date").assertExists()
        for (tag in listOf("devices.password.show", "devices.password.change", "devices.inviteMine", "devices.inviteFamily", "inviteSheet", "welcome.code"))
            assertTrue(onAllNodesWithTag(tag).fetchSemanticsNodes().isEmpty(), tag)
        onNodeWithTag("devices.connectToggle").performScrollTo().assertExists()
        onNodeWithTag("member.remove.Ann's iPhone").performScrollTo().performClick()
        waitForText("Remove the Ann's iPhone?")
        onNodeWithText("Sync stops right away. Favorites already on the iPhone stay there and cannot be erased from here.").assertExists()
        onNodeWithTag("confirm.removeMember").performClick()
        waitToast(app, "Ann's iPhone removed from your sync group")
    }

    @Test fun teammateIsRemovedOnlyAsAPerson() = runComposeUiTest {
        // Case: teammate Anna with two devices; her rows; "Remove Anna…" and confirm.
        // Expected: no per-device Remove on her rows; the confirmation names Anna; afterwards only this PC is listed.
        val core = FakeCore("Ann's PC", DeviceKind.WINDOWS)
        val anna = core.addTeammate("Anna", "Anna's iPhone" to DeviceKind.IPHONE, "Anna's MacBook" to DeviceKind.MAC)
        val app = TestApp(core); show(app)
        app.env.library.select(SidebarItem.Devices)
        waitForTag("member.Anna's iPhone")
        assertTrue(onAllNodesWithTag("member.remove.Anna's iPhone").fetchSemanticsNodes().isEmpty())
        assertTrue(onAllNodesWithTag("member.remove.Anna's MacBook").fetchSemanticsNodes().isEmpty())
        onNodeWithTag("devices.removePerson.${anna.personId}").performScrollTo().assertTextContains("Remove Anna…").performClick()
        waitForText("Remove Anna and all their devices?")
        onNodeWithText("All of their devices stop syncing with the group. What they already have stays on their devices.").assertExists()
        onNodeWithTag("confirm.removePerson").performClick()
        waitFor { app.env.devices.group.members.size == 1 }
    }

    @Test fun askToJoinFromDevicesAndAnswer() = runComposeUiTest {
        // Case: this PC (in a group) sees the MacBook (in another shared group) under Invite to shared group; Ask to join;
        // the MacBook declines; Done.
        // Expected: the MacBook row has "Ask to join" (the iPhone row does not); the asking sheet shows the number and "Cancel request";
        // the decline shows "MacBook Air said no this time".
        val core = FakeCore("Ann's PC", DeviceKind.WINDOWS)
        val app = TestApp(core); show(app)
        app.env.library.select(SidebarItem.Devices)
        waitForTag("nearby.askToJoin.demo-mac")
        assertTrue(onAllNodesWithTag("nearby.askToJoin.demo-iphone").fetchSemanticsNodes().isEmpty())
        onNodeWithTag("nearby.askToJoin.demo-mac").performScrollTo().performClick()
        waitForTag("asking")
        onNodeWithText("Waiting for someone on MacBook Air…").assertExists()
        onNodeWithTag("asking.cancel").assertExists()
        core.simulateJoinAnswer(InviteOutcome.DECLINED)
        waitForText("MacBook Air said no this time")
        onNodeWithTag("asking.done").performClick()
        waitGone("asking")
    }

    @Test fun askingCanBeCancelled() = runComposeUiTest {
        // Case: Ask to join, then Cancel request.
        // Expected: the sheet closes and the core has no request waiting.
        val core = FakeCore("Ann's PC", DeviceKind.WINDOWS)
        val app = TestApp(core); show(app)
        app.env.library.select(SidebarItem.Devices)
        waitForTag("nearby.askToJoin.demo-mac")
        onNodeWithTag("nearby.askToJoin.demo-mac").performScrollTo().performClick()
        waitForTag("asking")
        onNodeWithTag("asking.cancel").performClick()
        waitGone("asking")
        waitFor { core.outgoingJoinId == null }
    }

    @Test fun acceptSurvivesTheSheetClosingUnderIt() = runComposeUiTest {
        // Case: like the real core, the request closes (JoinRequestClosed removes the sheet) while
        // Accept is still working (the core call returns 300 ms later).
        // Expected: the accept still finishes: toast "Cy joined your shared group" and Cy listed
        // (work in the sheet's own scope would be cancelled with the sheet).
        val fake = FakeCore("Ann's PC", DeviceKind.WINDOWS)
        val app = TestApp(SlowCore(fake)); show(app)
        fake.simulateIncomingJoinRequest("Cy", DeviceKind.ANDROID)
        waitForTag("joinRequest")
        onNodeWithTag("joinRequest.accept").performClick()
        waitToast(app, "Cy joined your shared group")
        waitFor { app.env.devices.group.people.any { !it.isMe && it.name == "Cy" } }
    }

    @Test fun joinRequestPromptAcceptAndDecline() = runComposeUiTest {
        // Case: Anna asks to join this PC's shared group; Decline. Ben asks; Accept.
        // Expected: the prompt "Anna wants to join your shared group" with the number; decline closes it; accepting Ben toasts
        // "Ben joined your shared group" and lists Ben as another person.
        val core = FakeCore("Ann's PC", DeviceKind.WINDOWS)
        val app = TestApp(core); show(app)
        core.simulateIncomingJoinRequest("Anna")
        waitForTag("joinRequest")
        onNodeWithTag("joinRequest.title").assertTextContains("Anna wants to join your shared group")
        onNodeWithText("58").assertExists()
        onNodeWithText("They'll see only Team collections, never your Only me favorites.").assertExists()
        onNodeWithTag("joinRequest.decline").performClick()
        waitGone("joinRequest")
        core.simulateIncomingJoinRequest("Ben", DeviceKind.ANDROID)
        waitForTag("joinRequest")
        onNodeWithTag("joinRequest.accept").performClick()
        waitToast(app, "Ben joined your shared group")
        waitFor { app.env.devices.group.people.any { !it.isMe && it.name == "Ben" } }
    }

    @Test fun devicesNameAndLeave() = runComposeUiTest {
        // Case: set "Your name in the team" to Ann, then Stop syncing this PC.
        // Expected: toast "Teammates now see you as Ann"; after confirming, the start page (welcome) shows.
        val app = TestApp(); show(app)
        app.env.library.select(SidebarItem.Devices)
        waitForTag("devices.personName")
        onNodeWithTag("devices.personName").performScrollTo().performTextInput("Ann")
        onNodeWithTag("devices.personName.save").performClick()
        waitToast(app, "Teammates now see you as Ann")
        onNodeWithTag("devices.leave").performScrollTo().performClick()
        waitForText("Stop syncing this PC?")
        onNodeWithTag("confirm.leave").performClick()
        waitForTag("welcome")
        waitToast(app, "This PC stopped syncing. Its favorites stay here.")
    }

    @Test fun deviceNameCardShowsAndRenames() = runComposeUiTest {
        // Case: Devices screen with the team name "WenXu Mac": read the Device name card, then Change… → "Study PC" → Save.
        // Expected: card shows "Ann's PC" with "Just this device…"; team card has "One name for all your devices…"; after Save the card shows "Study PC",
        // toast "This PC is now “Study PC”", the core's device name is "Study PC" and the team name stays "WenXu Mac".
        val app = TestApp(); core { app.core.setPersonName("WenXu Mac") }; show(app)
        app.env.library.select(SidebarItem.Devices)
        waitForTag("devices.deviceNameValue")
        onNodeWithTag("devices.deviceNameValue").performScrollTo().assertTextEquals("Ann's PC")
        onNodeWithText("Just this device. Your other devices keep their own names.").assertExists()
        onNodeWithText("One name for all your devices. Teammates see it next to your devices and on favorites you add to Team collections.").assertExists()
        onNodeWithTag("devices.changeDeviceName").performClick()
        onNodeWithTag("devices.deviceName").performTextReplacement("Study PC")
        onNodeWithTag("devices.deviceName.save").performClick()
        waitToast(app, "This PC is now “Study PC”")
        waitForTag("devices.deviceNameValue")
        onNodeWithTag("devices.deviceNameValue").assertTextEquals("Study PC")
        assertEquals("Study PC", app.core.deviceName)
        assertEquals("WenXu Mac", core { app.core.groupState() }.myPersonName)
    }

    @Test fun deviceNameBlankShowsError() = runComposeUiTest {
        // Case: Change… on the Device name card, clear the field.
        // Expected: Save is disabled; the name stays "Ann's PC".
        val app = TestApp(); show(app)
        app.env.library.select(SidebarItem.Devices)
        waitForTag("devices.changeDeviceName")
        onNodeWithTag("devices.changeDeviceName").performScrollTo().performClick()
        onNodeWithTag("devices.deviceName").performTextReplacement("   ")
        onNodeWithTag("devices.deviceName.save").assertIsNotEnabled()
        assertEquals("Ann's PC", app.core.deviceName)
    }

    @Test fun onboardingCreateGroup() = runComposeUiTest {
        // Case: a new PC (no group) → "This is my first device" → name → Create group (no password to pick).
        // Expected: the welcome page has Ask to join and no "Type a code"; the create card has no password field; after creating,
        // the Devices screen shows "My devices" and the core has a group with that person name.
        val app = TestApp(FakeCore("New PC", DeviceKind.WINDOWS, hasGroup = false)); show(app)
        waitForTag("welcome")
        assertEquals(SidebarItem.Devices, app.env.library.sidebar)
        onNodeWithText("Your favorites on your PC and iPhone").assertExists()
        onNodeWithTag("welcome.askToJoin").assertExists()
        assertTrue(onAllNodesWithTag("welcome.code").fetchSemanticsNodes().isEmpty())
        onNodeWithTag("welcome.firstDevice").performClick()
        waitForTag("createGroup")
        assertTrue(onAllNodesWithTag("create.password").fetchSemanticsNodes().isEmpty())
        onNodeWithText("Then add your other devices and invite family from Devices.").assertExists()
        onNodeWithTag("create.personName").performTextInput("Ann")
        onNodeWithTag("create.submit").performClick()
        waitForTag("getOther")
        onNodeWithTag("getApp.close").performClick()
        waitForText("My devices")
        assertTrue(core { app.core.groupState() }.hasGroup)
        assertEquals("Ann", core { app.core.groupState() }.myPersonName)
    }

    @Test fun onboardingAskToJoin() = runComposeUiTest {
        // Case: a new PC → Ask to join → name "Ben" → Ask to join the MacBook; it accepts.
        // Expected: only devices in a group are listed (the MacBook, not the iPhone); the waiting sheet shows the number; after
        // Joined the sheet says "You joined the shared group on MacBook Air", the start page is gone and the person is "Ben".
        val pc = FakeCore("New PC", DeviceKind.WINDOWS, seed = false, hasGroup = false)
        val app = TestApp(pc); show(app)
        waitForTag("welcome")
        onNodeWithTag("welcome.askToJoin").performClick()
        waitForTag("askJoin")
        onNodeWithTag("askJoin.name").performTextInput("Ben")
        assertTrue(onAllNodesWithTag("askJoin.ask.demo-iphone").fetchSemanticsNodes().isEmpty())
        onNodeWithTag("askJoin.ask.demo-mac").performClick()
        waitForTag("asking")
        onNodeWithText("58").assertExists()
        pc.simulateJoinAnswer(InviteOutcome.JOINED)
        waitForText("You joined the shared group on MacBook Air")
        onNodeWithTag("asking.done").performClick()
        waitGone("welcome")
        assertEquals("Ben", core { pc.groupState() }.myPersonName)
    }

    @Test fun onboardingAskToJoinBetweenTwoFakes() = runComposeUiTest {
        // Case: two app windows: a new PC asks Wen's PC (in a group) to join; Wen's PC accepts on its prompt.
        // Expected: the prompt on Wen's PC shows the same number as the asking sheet; after Accept both list each other as people.
        val wen = FakeCore("Wen's PC", DeviceKind.WINDOWS)
        core { wen.setPersonName("Wen") }
        val pc = FakeCore("Ben's PC", DeviceKind.WINDOWS, seed = false, hasGroup = false)
        pc.joinTarget = wen
        val asker = TestApp(pc); val member = TestApp(wen)
        show(asker)
        waitForTag("welcome")
        onNodeWithTag("welcome.askToJoin").performClick()
        onNodeWithTag("askJoin.name").performTextInput("Ben")
        onNodeWithTag("askJoin.ask.demo-mac").performClick()
        waitForTag("asking")
        val number = asker.env.devices.outgoingJoin!!.request.numberText
        waitFor { member.env.devices.incomingJoin != null }
        assertEquals(number, member.env.devices.incomingJoin!!.numberText)
        core { member.env.devices.answerJoinRequest(member.env.devices.incomingJoin!!, true) }
        waitForText("You joined the shared group on MacBook Air")
        assertEquals("Wen", core { pc.groupState() }.people.single { !it.isMe }.name)
        assertEquals("Ben", core { wen.groupState() }.people.single { !it.isMe }.name)
    }

    @Test fun nearbyInviteOutgoing() = runComposeUiTest {
        // Case: Invite the nearby iPhone 17 from the Devices screen; it answers "joined".
        // Expected: the inviting sheet shows the outcome "iPhone 17 joined your shared group"; Done closes it.
        val app = TestApp(); show(app)
        app.env.library.select(SidebarItem.Devices)
        waitForTag("nearby.invite.demo-iphone")
        onNodeWithTag("nearby.invite.demo-iphone").performScrollTo().performClick()
        waitForTag("inviting")
        app.env.handle(CoreEvent.InviteAnswered(app.env.devices.outgoing!!.invite.id, InviteOutcome.JOINED, "iPhone 17"))
        waitForTag("inviting.result")
        onNodeWithTag("inviting.result").assertTextContains("iPhone 17 joined your shared group", substring = true)
        onNodeWithTag("inviting.done").performClick()
        waitGone("inviting")
    }

    @Test fun nearbyEmptyHasNoSpinnerAndDevicesStillAppear() = runComposeUiTest {
        // Case: Devices screen with nobody new on the network (the only other device is already linked);
        // then a new iPhone comes online (NearbyChanged).
        // Expected: "Add my device" and "Invite to shared group" each show the static line
        // "No new devices nearby. Open FaveShare on the other device, on the same network." with no
        // progress indicator anywhere on the screen; once the iPhone appears, both cards list it with
        // Add / Invite and the empty line is gone.
        val core = FakeCore("Ann's PC", DeviceKind.WINDOWS)
        FakeCore.link(core, FakeCore("Ann's Galaxy", DeviceKind.ANDROID))
        val saved = core.demoNearby
        core.demoNearby = emptyList()
        val app = TestApp(core); show(app)
        app.env.library.select(SidebarItem.Devices)
        waitForTag("member.Ann's Galaxy")
        waitForTag("nearby.empty")
        val empty = onAllNodesWithTag("nearby.empty").fetchSemanticsNodes()
        assertEquals(2, empty.size, "one empty line in Add my device and one in Invite to shared group")
        onAllNodesWithText("No new devices nearby. Open FaveShare on the other device, on the same network.").assertCountEquals(2)
        assertTrue(onAllNodesWithText("Looking for devices", substring = true).fetchSemanticsNodes().isEmpty())
        assertTrue(onAllNodes(hasProgressBarRangeInfo(androidx.compose.ui.semantics.ProgressBarRangeInfo.Indeterminate)).fetchSemanticsNodes().isEmpty(),
            "no spinner on the Devices screen")

        core.demoNearby = saved.filter { it.id == "demo-iphone" }
        app.env.handle(CoreEvent.NearbyChanged)
        waitForTag("nearby.add.demo-iphone")
        onNodeWithTag("nearby.invite.demo-iphone").assertExists()
        waitGone("nearby.empty")
    }

    @Test fun askToJoinEmptyHasNoSpinner() = runComposeUiTest {
        // Case: first run (no group), "Ask to join" with no shared group on the network.
        // Expected: the static line "No shared group nearby. Open FaveShare on a device in it, on the same network."
        // and no progress indicator; when the MacBook's group appears, its Ask to join button shows and the line goes.
        val core = FakeCore("New PC", DeviceKind.WINDOWS, seed = false, hasGroup = false)
        val saved = core.demoNearby
        core.demoNearby = emptyList()
        val app = TestApp(core); show(app)
        waitForTag("welcome")
        onNodeWithTag("welcome.askToJoin").performClick()
        waitForTag("askJoin.empty")
        onNodeWithTag("askJoin.empty").assertTextEquals("No shared group nearby. Open FaveShare on a device in it, on the same network.")
        assertTrue(onAllNodes(hasProgressBarRangeInfo(androidx.compose.ui.semantics.ProgressBarRangeInfo.Indeterminate)).fetchSemanticsNodes().isEmpty(),
            "no spinner in Ask to join")
        core.demoNearby = saved
        app.env.handle(CoreEvent.NearbyChanged)
        waitForTag("askJoin.ask.demo-mac")
        waitGone("askJoin.empty")
    }

    @Test fun nearbyInviteIncomingAccept() = runComposeUiTest {
        // Case: Wen's Mac invites this PC to its shared group (number 42); the user types a name and accepts.
        // Expected: the prompt with the number and team; after Accept the prompt closes and the toast names Wen's group.
        val app = TestApp(FakeCore("New PC", DeviceKind.WINDOWS, hasGroup = false)); show(app)
        val inv = app.fake.simulateIncomingInvite(from = "Wen's Mac", person = "Wen", mine = false)
        app.env.handle(CoreEvent.InviteReceived(inv))
        waitForTag("invitePrompt")
        onNodeWithText("Wen's Mac invites you to join their shared group").assertExists()
        onNodeWithTag("invite.number").assertExists()
        onNodeWithTag("invite.name").performTextInput("Ann")
        onNodeWithTag("invite.accept").performClick()
        waitGone("invitePrompt")
        waitToast(app, "You joined Wen's shared group")
    }

    // MARK: Settings

    @Test fun settingsToggles() = runComposeUiTest {
        // Case: switch off "Share the clipboard", "Skip passwords", turn on "Pause sync", choose 90 days.
        // Expected: the core's settings follow each change.
        val app = TestApp(); show(app) { SettingsScreen(app.env, embedded = false) }
        waitForTag("settings.clipboardSync")
        onNodeWithTag("settings.clipboardSync").performClick()
        waitFor { !core { app.core.settings() }.clipboardSync }
        onNodeWithTag("settings.skipConcealed").performClick()
        waitFor { !core { app.core.settings() }.skipConcealed }
        onNodeWithTag("settings.pauseSync").performClick()
        waitFor { core { app.core.settings() }.syncPaused }
        onNodeWithTag("settings.retention").performClick()
        waitForTag("menu.90 days"); onNodeWithTag("menu.90 days").performClick()
        waitFor { core { app.core.settings() }.historyRetentionDays == 90 }
    }

    @Test fun settingsExcludedApps() = runComposeUiTest {
        // Case: exclude "KeePass" (without .exe), then remove it.
        // Expected: "KeePass.exe" in the core's excludedApps; then empty.
        val app = TestApp(); show(app) { SettingsScreen(app.env, embedded = false) }
        waitForTag("settings.addApp")
        onNodeWithTag("settings.addApp").performClick()
        onNodeWithTag("settings.appName").performTextInput("KeePass")
        onNodeWithTag("settings.exclude").performClick()
        waitFor { core { app.core.settings() }.excludedApps == listOf("KeePass.exe") }
        waitForTag("excluded.remove.KeePass.exe")
        onNodeWithTag("excluded.remove.KeePass.exe").performClick()
        waitFor { core { app.core.settings() }.excludedApps.isEmpty() }
    }

    @Test fun settingsHotKeyRecorder() = runComposeUiTest {
        // Case: record Ctrl+Shift+Space; then a shortcut another app owns (Ctrl+Alt+K); then Reset.
        // Expected: registered and saved; the taken one shows the error and keeps the previous; Reset goes back to Ctrl+Alt+V.
        val app = TestApp()
        val hot = app.env.services.hotKeys as NoHotKeyService
        hot.taken.add(HotKeyShortcut.parse("Ctrl+Alt+K")!!)
        show(app) { SettingsScreen(app.env, embedded = false) }
        waitForTag("settings.hotkey")
        onNodeWithTag("settings.hotkey").performClick()
        waitForText("Type a shortcut…")
        onNodeWithTag("settings.hotkey").performKeyInput { withKeyDown(Key.CtrlLeft) { withKeyDown(Key.ShiftLeft) { pressKey(Key.Spacebar) } } }
        waitFor { app.env.settings.hotKey.display == "Ctrl+Shift+Space" }
        assertEquals("Ctrl+Shift+Space", hot.registered!!.display)
        assertEquals("Ctrl+Shift+Space", app.env.prefs.get(com.localpocket.windows.platform.AppPrefs.HOTKEY))
        onNodeWithTag("settings.hotkey").performClick()
        onNodeWithTag("settings.hotkey").performKeyInput { withKeyDown(Key.CtrlLeft) { withKeyDown(Key.AltLeft) { pressKey(Key.K) } } }
        waitForTag("settings.hotkeyError")
        onNodeWithTag("settings.hotkeyError").assertTextEquals("Ctrl+Alt+K is used by another app. Try a different shortcut.")
        assertEquals("Ctrl+Shift+Space", app.env.settings.hotKey.display)
        onNodeWithTag("settings.hotkeyReset").performClick()
        waitFor { app.env.settings.hotKey == HotKeyShortcut.quickPanelDefault }
    }

    @Test fun settingsStartAtLoginInDevRun() = runComposeUiTest {
        // Case: a dev run (no installed executable) turning "Open FaveShare at login" on.
        // Expected: nothing written to the (in-memory) Run key; the warning toast; the switch stays off.
        val app = TestApp(); show(app) { SettingsScreen(app.env, embedded = false) }
        waitForTag("settings.login")
        onNodeWithTag("settings.login").performScrollTo().performClick()
        waitToast(app, "Windows didn't allow that. Try again from the installed app.")
        assertFalse(app.env.settings.loginOn)
    }

    // MARK: Quick panel

    @Test fun quickPanelSearchMoveCopy() = runComposeUiTest {
        // Case: open the panel, type "router", press Enter; reopen, press Down twice and Up once, Esc.
        // Expected: "Router admin" copied and the panel hidden; the second time Esc hides without copying.
        val app = TestApp()
        show(app) { QuickPanelContent(app.env) }
        app.env.showQuickPanel()
        waitFor { app.env.quick.results.size == 6 }
        onNodeWithTag("quick.search").performTextInput("router")
        waitFor { app.env.quick.results.map { it.title } == listOf("Router admin") }
        onNodeWithTag("quick.search").performKeyInput { pressKey(Key.Enter) }
        waitFor { app.clipboard.written.lastOrNull() == listOf<ClipWrite>(ClipWrite.Text("ssh admin@192.168.1.1")) }
        assertFalse(app.env.quickPanelVisible)
        app.env.showQuickPanel()
        waitFor { app.env.quick.results.size == 6 && app.env.quick.query.isEmpty() }
        onNodeWithTag("quick.search").performKeyInput { pressKey(Key.DirectionDown); pressKey(Key.DirectionDown); pressKey(Key.DirectionUp) }
        assertEquals(1, app.env.quick.index)
        onNodeWithTag("quick.search").performKeyInput { pressKey(Key.Escape) }
        assertFalse(app.env.quickPanelVisible)
        assertEquals(1, app.clipboard.written.size)
    }

    @Test fun hotKeyTogglesQuickPanel() = runComposeUiTest {
        // Case: the registered hotkey action fires twice (as WM_HOTKEY would).
        // Expected: the panel opens, then closes.
        val app = TestApp(); show(app)
        val hot = app.env.services.hotKeys as NoHotKeyService
        assertEquals(HotKeyShortcut.quickPanelDefault, hot.registered)
        hot.action!!.invoke()
        waitFor { app.env.quickPanelVisible }
        hot.action!!.invoke()
        waitFor { !app.env.quickPanelVisible }
    }

    // MARK: Events, hand-off, theme

    @Test fun arrivalsAndLaunchHandOff() = runComposeUiTest {
        // Case: an ItemArrived event; then a second launch hands over a file (Send to → FaveShare).
        // Expected: toast "“Recipe card” arrived from Ann's iPhone"; the file is saved and the window asked to the front.
        val app = TestApp(); show(app)
        waitForText("Wi-Fi at grandma's")
        app.env.handle(CoreEvent.ItemArrived("x", "Recipe card", "Ann's iPhone"))
        waitToast(app, "“Recipe card” arrived from Ann's iPhone")
        val f = File(app.dataDir.parentFile, "sent-${System.nanoTime()}.txt").apply { writeText("hello") }
        val before = app.env.focusRequests
        app.env.handleLaunch(com.localpocket.windows.platform.LaunchRequest(listOf(f.path), background = false))
        waitFor { app.env.library.detail?.summary?.title == f.name }
        assertTrue(app.env.focusRequests > before)
    }

    @Test fun darkThemeRenders() = runComposeUiTest {
        // Case: the main window in dark mode.
        // Expected: renders the list and sidebar without errors (colours from FaveColors.Dark).
        val app = TestApp(); show(app, dark = true)
        waitForText("Wi-Fi at grandma's")
        onNodeWithTag("sidebar").assertExists()
        assertNotNull(onRoot().captureToImage())
    }
}

/** FakeCore whose answers return only after the request or invitation closed (as the real core does). */
class SlowCore(private val f: FakeCore) : com.localpocket.core.FaveCore by f {
    override suspend fun answerJoinRequest(id: ULong, accept: Boolean) { f.answerJoinRequest(id, accept); kotlinx.coroutines.delay(300) }
    override suspend fun answerInvite(id: ULong, accept: Boolean, name: String?) { f.answerInvite(id, accept, name); kotlinx.coroutines.delay(300) }
}
