package com.localpocket.android

import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createComposeRule
import com.localpocket.core.*
import com.localpocket.shared.fake.FakeCore
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** History → Favorites on Android (Robolectric, FakeCore): long-press selection, Save to collection, star toggle, Team confirm, Undo. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class HistoryFavoritesAndroidTest {
    @get:Rule val rule = createComposeRule()

    private fun seed(core: FakeCore) = runBlocking {
        core.recordClip(NewClip(NewClip.Content.Text("Dentist Tuesday 9:00"), null))
        core.recordClip(NewClip(NewClip.Content.Link("https://school.example/menu"), null))
        core.recordClip(NewClip(NewClip.Content.Code("git pull"), null))
    }

    private fun Harness.clip(text: String) = runBlocking { core.history("") }.first { it.text == text }

    /** Scrolls the row into view (a lazy list composes only what shows). */
    private fun row(text: String): SemanticsNodeInteraction {
        rule.onNodeWithTag("history.list").performScrollToNode(hasTestTag("history.row.$text"))
        return rule.onNodeWithTag("history.row.$text")
    }

    private fun star(text: String): SemanticsNodeInteraction {
        row(text)
        return rule.onNode(hasTestTag("history.star") and hasAnyAncestor(hasTestTag("history.row.$text")))
    }

    private fun openHistory(h: Harness) {
        rule.waitUntil(5000) { h.model.started }
        rule.onNodeWithTag("tab.history").tap()
        rule.waitText("git pull")
    }

    @Test fun longPressSelectsThenSavesToACollection() {
        // Case: long-press "Dentist…", tap the link row (toggles it in), Save to collection → Trip to Lisbon.
        // Expected: the bar shows "1 selected" then "2 selected"; the picker lists Unsorted, Trip to Lisbon and Recipes;
        // toast "2 saved to “Trip to Lisbon”"; selection mode ends; both clips starred, "git pull" not.
        val core = FakeCore("Pixel 9", DeviceKind.ANDROID); seed(core)
        val h = rule.launch(core); openHistory(h)
        row("Dentist Tuesday 9:00").performTouchInput { longClick() }
        rule.waitText("1 selected")
        row("https://school.example/menu").performTouchInput { click() }
        rule.waitText("2 selected")
        assertEquals(2, h.model.historySelection?.size)
        rule.onNodeWithTag("history.saveToCollection").tap()
        rule.waitUntil(5000) { rule.onAllNodesWithTag("pick.Trip to Lisbon").fetchSemanticsNodes().isNotEmpty() }
        rule.onNodeWithTag("pick.unsorted").assertExists()
        rule.onNodeWithTag("pick.Recipes").assertExists()
        rule.onNodeWithTag("pick.Trip to Lisbon").tap()
        rule.waitToast("2 saved to “Trip to Lisbon”")
        assertNull(h.model.historySelection)
        assertTrue(h.clip("Dentist Tuesday 9:00").favorited)
        assertTrue(h.clip("https://school.example/menu").favorited)
        assertFalse(h.clip("git pull").favorited)
    }

    @Test fun closeLeavesSelectionMode() {
        // Case: long-press a row, then the close button.
        // Expected: the selection bar shows, then the normal header ("History") is back and nothing is selected.
        val core = FakeCore("Pixel 9", DeviceKind.ANDROID); seed(core)
        val h = rule.launch(core); openHistory(h)
        row("git pull").performTouchInput { longClick() }
        rule.waitUntil(5000) { rule.onAllNodesWithTag("history.selectionBar").fetchSemanticsNodes().isNotEmpty() }
        rule.onNodeWithTag("history.selection.close").tap()
        rule.waitUntil(5000) { rule.onAllNodesWithTag("history.selectionBar").fetchSemanticsNodes().isEmpty() }
        assertNull(h.model.historySelection)
    }

    @Test fun starToggleRemovesWithUndo() {
        // Case: tap the star of "git pull" (saves), tap it again (Only me: removes at once), then the toast's Undo.
        // Expected: favorited; then toast "Removed from Favorites" with "Undo", no confirm dialog, star off; after Undo on.
        val core = FakeCore("Pixel 9", DeviceKind.ANDROID); seed(core)
        val h = rule.launch(core); openHistory(h)
        star("git pull").tap()
        rule.waitUntil(5000) { h.clip("git pull").favorited }
        star("git pull").tap()
        rule.waitToast("Removed from Favorites")
        assertEquals("Undo", h.model.toast?.actionTitle)
        assertNull(h.model.historyTeamConfirm)
        assertFalse(h.clip("git pull").favorited)
        val fav = runBlocking { core.trash() }.single().id
        h.model.toast!!.action!!.invoke()
        rule.waitUntil(5000) { org.robolectric.shadows.ShadowLooper.idleMainLooper(); runBlocking { core.trash() }.none { it.id == fav } }
        rule.waitUntil(5000) { h.clip("git pull").favorited }
    }

    @Test fun teamFavoriteConfirmCancelThenRemove() {
        // Case: "Dentist…" saved to the Team collection Recipes; tap its star → Cancel; tap again → "Remove for everyone".
        // Expected: the dialog with the exact title and message; Cancel keeps the favorite; confirming removes it.
        val core = FakeCore("Pixel 9", DeviceKind.ANDROID); seed(core)
        val recipes = runBlocking { core.collections() }.first { it.name == "Recipes" }
        assertTrue(recipes.team)
        val h = rule.launch(core)
        runBlocking { core.saveClips(listOf(h.clip("Dentist Tuesday 9:00").id), recipes.id) }
        openHistory(h)
        rule.waitUntil(5000) { h.model.historyVersion > 0 }
        star("Dentist Tuesday 9:00").tap()
        rule.waitText("Remove from Favorites for the team?")
        rule.onNodeWithText("It's in a Team collection, so it leaves everyone's devices. You can restore it for 30 days.").assertExists()
        rule.onNodeWithText("Cancel").tap()
        rule.waitUntil(5000) { h.model.historyTeamConfirm == null }
        assertTrue(h.clip("Dentist Tuesday 9:00").favorited)
        star("Dentist Tuesday 9:00").tap()
        rule.waitText("Remove for everyone")
        rule.onNodeWithTag("confirm.ok").tap()
        rule.waitToast("Removed from Favorites")
        assertFalse(h.clip("Dentist Tuesday 9:00").favorited)
    }

    @Test fun modelSaveSkipsANotDownloadedClipAndNamesTheDevice() {
        // Case: "Download automatically" Never; a picture copied on the linked Mac (not downloaded) saved alone, then with a text, via the model.
        // Expected: "Download it first: it's still on MacBook Air." then "1 of 2 saved to “Unsorted”"; the save
        // action is disabled when only the picture is selected.
        val core = FakeCore("Pixel 9", DeviceKind.ANDROID, seed = false)
        runBlocking { core.updateSettings(core.settings().copy(phoneAutoDownloadMB = 0)) } // "Download automatically": Never
        val mac = FakeCore("MacBook Air", DeviceKind.MAC, seed = false)
        FakeCore.link(mac, core)
        val h = rule.launch(core)
        rule.waitUntil(5000) { h.model.started }
        runBlocking { mac.recordClip(NewClip(NewClip.Content.ImageData(byteArrayOf(1, 2), "image/png"), null)) }
        runBlocking { core.recordClip(NewClip(NewClip.Content.Text("kept"), null)) }
        val clips = runBlocking { core.history("") }
        val pic = clips.first { it.receivedFile?.downloaded == false }
        val text = clips.first { it.text == "kept" }
        rule.onNodeWithTag("tab.history").tap()
        rule.waitText("kept")
        h.model.startHistorySelection(pic.id)
        rule.waitUntil(5000) { rule.onAllNodesWithTag("history.saveToCollection").fetchSemanticsNodes().isNotEmpty() }
        rule.onNodeWithTag("history.saveToCollection").assertIsNotEnabled()
        runBlocking { h.model.saveClipsTo(listOf(pic.id), null, clips) }
        assertEquals("Download it first: it's still on MacBook Air.", h.model.toast?.message)
        runBlocking { h.model.saveClipsTo(listOf(pic.id, text.id), null, clips) }
        assertEquals("1 of 2 saved to “Unsorted”", h.model.toast?.message)
    }

    @Test fun lockedSubscriptionSavesNothingButUnfavoriteWorks() {
        // Case: inactive subscription: save "kept" to Unsorted; then the star off on a clip already a favorite.
        // Expected: no favorite added and no toast for the save; the unfavorite works ("Removed from Favorites").
        val core = FakeCore("Pixel 9", DeviceKind.ANDROID, seed = false)
        val sub = com.localpocket.shared.state.SubscriptionState(false, com.localpocket.shared.state.SubscriptionState.State.Inactive)
        val h = rule.launch(core, sub = sub)
        rule.waitUntil(5000) { h.model.started }
        val a = runBlocking { core.recordClip(NewClip(NewClip.Content.Text("before"), null)) }!!
        val b = runBlocking { core.recordClip(NewClip(NewClip.Content.Text("kept"), null)) }!!
        runBlocking { core.favoriteFromHistory(a) }
        runBlocking { h.model.saveClipsTo(listOf(b), null) }
        assertEquals(1, runBlocking { core.counts() }.all)
        runBlocking { h.model.starClip(h.clip("before")) }
        assertEquals("Removed from Favorites", h.model.toast?.message)
        assertEquals(0, runBlocking { core.counts() }.all)
    }
}
