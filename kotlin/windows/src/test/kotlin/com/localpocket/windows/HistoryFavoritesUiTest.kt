package com.localpocket.windows

import androidx.compose.ui.input.key.Key
import androidx.compose.ui.test.*
import com.localpocket.core.*
import com.localpocket.shared.fake.FakeCore
import com.localpocket.windows.model.SidebarItem
import com.localpocket.windows.ui.MenuEntry
import com.localpocket.windows.ui.historyMenu
import com.localpocket.windows.ui.saveToEntries
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** History → Favorites on Windows: multi-select + "Save to collection", the star toggle, the Team confirmation, Undo. */
@OptIn(ExperimentalTestApi::class)
class HistoryFavoritesUiTest {
    private fun seed(app: TestApp) = core {
        app.core.recordClip(NewClip(NewClip.Content.Text("Dentist Tuesday 9:00"), "Outlook"))
        app.core.recordClip(NewClip(NewClip.Content.Link("https://school.example/menu"), "Edge"))
        app.core.recordClip(NewClip(NewClip.Content.Code("git pull"), null))
    }

    private fun clip(app: TestApp, text: String) = app.env.history.clips.first { it.text == text }
    private fun labels(items: List<MenuEntry>) = items.map { (it as? MenuEntry.Item)?.label ?: (it as? MenuEntry.Sub)?.label ?: "—" }

    @Test fun multiSelectThenContextMenuSavesTheSelection() = runComposeUiTest {
        // Case: click "Dentist…", Ctrl+click the link, right-click the link → Save to collection → Trip to Lisbon.
        // Expected: toast "2 saved to “Trip to Lisbon”"; both clips starred; "git pull" not; Trip to Lisbon holds both.
        val app = TestApp(); seed(app); show(app)
        app.env.library.select(SidebarItem.History)
        waitForText("Dentist Tuesday 9:00")
        onNodeWithTag("clip.Dentist Tuesday 9:00").performClick()
        onNodeWithTag("clip.https://school.example/menu").performKeyInput { keyDown(Key.CtrlLeft) }
        onNodeWithTag("clip.https://school.example/menu").performMouseInput { click() }
        onNodeWithTag("clip.https://school.example/menu").performKeyInput { keyUp(Key.CtrlLeft) }
        waitFor { app.env.history.selection.size == 2 }
        onNodeWithTag("clip.https://school.example/menu").performMouseInput { rightClick() }
        waitForTag("menu.Save to collection")
        onNodeWithTag("menu.Save to collection").performClick()
        waitForTag("menu.Trip to Lisbon")
        onNodeWithTag("menu.Trip to Lisbon").performClick()
        waitToast(app, "2 saved to “Trip to Lisbon”")
        waitFor { clip(app, "Dentist Tuesday 9:00").favorited && clip(app, "https://school.example/menu").favorited }
        assertFalse(clip(app, "git pull").favorited)
        val trip = core { app.core.collections() }.first { it.name == "Trip to Lisbon" }
        assertEquals(2, core { app.core.favorites(FavoriteQuery(collectionId = trip.id)) }.count { it.title == "Dentist Tuesday 9:00" || it.title == "https://school.example/menu" })
    }

    @Test fun starTogglesAndUndoRestores() = runComposeUiTest {
        // Case: star "git pull" (Only me, Unsorted), click the star again, then Undo.
        // Expected: saved; then toast "Removed from Favorites" with Undo and no confirmation; the star off; after Undo on again.
        val app = TestApp(); seed(app); show(app)
        app.env.library.select(SidebarItem.History)
        waitForText("git pull")
        onNodeWithTag("star.git pull").performClick()
        waitFor { clip(app, "git pull").favorited }
        onNodeWithTag("star.git pull").performClick()
        waitToast(app, "Removed from Favorites")
        assertTrue(app.env.toasts.current?.hasUndo == true)
        assertNull(app.env.history.teamConfirm)
        waitFor { !clip(app, "git pull").favorited }
        core { app.env.toasts.performUndo() }
        waitFor { clip(app, "git pull").favorited }
        assertFalse(app.env.toasts.log.contains("Already in Favorites"))
    }

    @Test fun teamFavoriteAsksBeforeRemoving() = runComposeUiTest {
        // Case: save "Dentist…" to the Team collection Recipes from the context menu (marked "Recipes · Team"); click
        // its star → Cancel; click again → "Remove for everyone".
        // Expected: "Saved to “Recipes”"; the dialog shows the exact title and message; Cancel keeps the favorite;
        // confirming removes it ("Removed from Favorites") and the star turns off.
        val app = TestApp(); seed(app); show(app)
        app.env.library.select(SidebarItem.History)
        waitForText("Dentist Tuesday 9:00")
        onNodeWithTag("clip.Dentist Tuesday 9:00").performMouseInput { rightClick() }
        waitForTag("menu.Save to collection"); onNodeWithTag("menu.Save to collection").performClick()
        waitForTag("menu.Recipes · Team"); onNodeWithTag("menu.Recipes · Team").performClick()
        waitToast(app, "Saved to “Recipes”")
        waitFor { clip(app, "Dentist Tuesday 9:00").favoriteTeam }
        onNodeWithTag("star.Dentist Tuesday 9:00").performClick()
        waitForText("Remove from Favorites for the team?")
        onNodeWithText("It's in a Team collection, so it leaves everyone's devices. You can restore it for 30 days.").assertExists()
        onNodeWithTag("confirm.cancel").performClick()
        waitFor { app.env.history.teamConfirm == null }
        assertTrue(clip(app, "Dentist Tuesday 9:00").favorited)
        onNodeWithTag("star.Dentist Tuesday 9:00").performClick()
        waitForTag("confirm.unfavorite"); onNodeWithTag("confirm.unfavorite").performClick()
        waitToast(app, "Removed from Favorites")
        waitFor { !clip(app, "Dentist Tuesday 9:00").favorited }
    }

    @Test fun contextMenuAvailability() {
        // Case: menus for a plain clip, a favorited clip, a picture still on the Mac (over the auto-download limit), and a selection of 2; the
        // "Save to collection" picker.
        // Expected: plain: Copy, Save to Favorites, Pin, Save to collection, Remove; favorited: "Remove from Favorites";
        // the not-downloaded picture: no "Save to collection"; a selection: "Copy 2 Items", "Save to collection", then "Remove 2 Items";
        // picker: Unsorted, —, Trip to Lisbon, —, Recipes · Team (Only me before Team).
        val app = TestApp()
        val mac = FakeCore("MacBook Air", DeviceKind.MAC, seed = false)
        FakeCore.link(mac, app.fake)
        app.fake.clipAutoDownloadMaxBytes = 1 // the 2-byte picture stands in for one over the 200 MB auto-download limit
        seed(app)
        core { mac.recordClip(NewClip(NewClip.Content.ImageData(byteArrayOf(1, 2), "image/png"), null)) }
        core { app.env.history.refresh() }
        val text = clip(app, "Dentist Tuesday 9:00")
        assertEquals(listOf("Copy", "Save to Favorites", "Pin", "—", "Save to collection", "Remove"), labels(historyMenu(app.env, listOf(text))))
        core { app.env.history.star(text) }; core { app.env.history.refresh() }
        assertTrue(labels(historyMenu(app.env, listOf(clip(app, "Dentist Tuesday 9:00")))).contains("Remove from Favorites"))
        val pic = app.env.history.clips.first { it.receivedFile?.downloaded == false }
        assertFalse(labels(historyMenu(app.env, listOf(pic))).contains("Save to collection"))
        val two = app.env.history.clips.filter { it.receivedFile == null }.take(2)
        assertEquals(listOf("Copy 2 Items", "Save to collection", "—", "Remove 2 Items"), labels(historyMenu(app.env, two)))
        assertEquals(listOf("Unsorted", "—", "Trip to Lisbon", "—", "Recipes · Team"), labels(saveToEntries(app.env, two.map { it.id })))
    }

    @Test fun starFollowsADeleteInFavorites() = runComposeUiTest {
        // Case: star "git pull", then delete its favorite from the library (LibraryChanged only), then restore it.
        // Expected: the History star turns off, then on again.
        val app = TestApp(); seed(app); show(app)
        app.env.library.select(SidebarItem.History)
        waitForText("git pull")
        core { app.env.history.star(clip(app, "git pull")) }
        waitFor { clip(app, "git pull").favorited }
        val fav = core { app.core.favorites(FavoriteQuery("git pull")) }.single().id
        core { app.core.delete(listOf(fav)) }
        waitFor { !clip(app, "git pull").favorited }
        core { app.core.restore(listOf(fav)) }
        waitFor { clip(app, "git pull").favorited }
    }

    @Test fun lockedSubscriptionBlocksSaveButNotUnfavorite() {
        // Case: star "git pull" while unlocked; lock (requirePaid false); Save to collection "Dentist…"; star off "git pull".
        // Expected: nothing new saved; the unfavorite still works ("Removed from Favorites").
        val app = TestApp(); seed(app)
        core { app.env.history.refresh() }
        core { app.env.history.star(clip(app, "git pull")) }
        val before = core { app.core.counts() }.all
        app.env.history.requirePaid = { false }
        core { app.env.history.saveTo(listOf(clip(app, "Dentist Tuesday 9:00").id), null) }
        assertEquals(before, core { app.core.counts() }.all)
        core { app.env.history.refresh() }
        core { app.env.history.star(clip(app, "git pull")) }
        assertEquals("Removed from Favorites", app.env.toasts.log.last())
        assertEquals(before - 1, core { app.core.counts() }.all)
    }
}
