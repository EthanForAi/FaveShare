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

/**
 * Favorites › long-press a row › Move to, and the Collection row on the favorite's screen
 * (Robolectric, FakeCore). Sample library: Recipes (Team) holds "Lemon cake recipe", Trip to
 * Lisbon (Only me) holds "Flight tickets.pdf", "School pickup" is unsorted.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class MoveToAndroidTest {
    @get:Rule val rule = createComposeRule()

    private fun open(core: FakeCore = FakeCore("Pixel 9", DeviceKind.ANDROID), first: String = "Lemon cake recipe"): Harness {
        val h = rule.launch(core)
        rule.waitUntil(5000) { rule.onAllNodesWithTag("tab.favorites").fetchSemanticsNodes().isNotEmpty() }
        rule.onNodeWithTag("tab.favorites").tap()
        rule.waitText(first)
        return h
    }
    private fun waitTag(tag: String) = rule.waitUntil(5000) { rule.onAllNodesWithTag(tag).fetchSemanticsNodes().isNotEmpty() }
    private fun row(title: String): SemanticsNodeInteraction {
        rule.onNodeWithTag("favorites.list").performScrollToNode(hasTestTag("favorite.row.$title"))
        return rule.onNodeWithTag("favorite.row.$title")
    }
    private fun openMoveTo(title: String) {
        row(title).performTouchInput { longClick() }
        waitTag("favorite.moveTo")
        rule.onNodeWithTag("favorite.moveTo").tap()
        waitTag("pick.unsorted")
    }
    private fun Harness.fav(title: String) = runBlocking { core.favorites(FavoriteQuery()) }.first { it.title == title }
    private fun Harness.coll(name: String) = runBlocking { core.collections() }.first { it.name == name }
    private fun Harness.team(title: String) = runBlocking { core.favorite(fav(title).id) }.team

    @Test fun rowMenuMovesToAnotherCollection() {
        // Case: "Flight tickets.pdf" (Trip to Lisbon): long-press › Move to › Recipes (Team).
        // Expected: Trip to Lisbon is disabled, Unsorted and Recipes can be picked; toast "Moved to “Recipes”";
        // it is in Recipes and shared with the team.
        val h = open()
        assertFalse(h.team("Flight tickets.pdf"))
        openMoveTo("Flight tickets.pdf")
        rule.onNodeWithTag("pick.Trip to Lisbon").assertIsNotEnabled()
        rule.onNodeWithTag("pick.unsorted").assertIsEnabled()
        rule.onNodeWithTag("pick.Recipes").assertIsEnabled().tap()
        rule.waitToast("Moved to “Recipes”")
        assertEquals(h.coll("Recipes").id, h.fav("Flight tickets.pdf").collectionId)
        assertTrue(h.team("Flight tickets.pdf"))
        assertTrue(rule.onAllNodesWithTag("pick.unsorted").fetchSemanticsNodes().isEmpty())
    }

    @Test fun rowMenuMovesOutOfATeamCollectionToUnsorted() {
        // Case: "Lemon cake recipe" (Recipes, Team): Move to › Unsorted.
        // Expected: toast "Moved to “Unsorted”"; no collection, Only me.
        val h = open()
        openMoveTo("Lemon cake recipe")
        rule.onNodeWithTag("pick.Recipes").assertIsNotEnabled()
        rule.onNodeWithTag("pick.unsorted").tap()
        rule.waitToast("Moved to “Unsorted”")
        assertNull(h.fav("Lemon cake recipe").collectionId)
        assertFalse(h.team("Lemon cake recipe"))
    }

    @Test fun unsortedFavoriteMovesIntoACollection() {
        // Case: "School pickup" (unsorted): Move to › Trip to Lisbon.
        // Expected: Unsorted is disabled; toast "Moved to “Trip to Lisbon”"; it is there.
        val h = open()
        openMoveTo("School pickup")
        rule.onNodeWithTag("pick.unsorted").assertIsNotEnabled()
        rule.onNodeWithTag("pick.Trip to Lisbon").tap()
        rule.waitToast("Moved to “Trip to Lisbon”")
        assertEquals(h.coll("Trip to Lisbon").id, h.fav("School pickup").collectionId)
    }

    @Test fun noMoveToWithoutCollections() {
        // Case: every collection deleted (favorites go to Unsorted); long-press a row.
        // Expected: the menu has Share but no Move to.
        val core = FakeCore("Pixel 9", DeviceKind.ANDROID)
        runBlocking { core.collections().forEach { core.deleteCollection(it.id, false) } }
        open(core)
        row("School pickup").performTouchInput { longClick() }
        waitTag("favorite.share")
        rule.onNodeWithTag("favorite.moveTo").assertDoesNotExist()
    }

    @Test fun moveToACollectionDeletedMeanwhile() {
        // Case: Trip to Lisbon is deleted (another device) before the move of "School pickup" reaches the core.
        // Expected: an error toast, not "Moved to"; the favorite stays unsorted.
        val h = open()
        val trip = h.coll("Trip to Lisbon"); val id = h.fav("School pickup").id
        runBlocking { h.core.deleteCollection(trip.id, false); h.model.moveFavorite(id, trip) }
        rule.waitUntil(5000) { rule.toast() != null }
        assertFalse(rule.toast()!!, rule.toast()!!.startsWith("Moved to"))
        assertNull(h.fav("School pickup").collectionId)
    }

    @Test fun detailScreenMoves() {
        // Case: open "Flight tickets.pdf", Collection row › Recipes.
        // Expected: Trip to Lisbon is disabled; toast "Moved to “Recipes”"; the row reads "Collection: Recipes".
        val h = open()
        row("Flight tickets.pdf").performTouchInput { click() }
        waitTag("detail.collection")
        rule.onNodeWithTag("detail.collection").tap()
        waitTag("pick.Recipes")
        rule.onNodeWithTag("pick.Trip to Lisbon").assertIsNotEnabled()
        rule.onNodeWithTag("pick.Recipes").tap()
        rule.waitToast("Moved to “Recipes”")
        rule.waitUntil(5000) { rule.onAllNodesWithContentDescription("Collection: Recipes").fetchSemanticsNodes().isNotEmpty() }
        assertEquals(h.coll("Recipes").id, h.fav("Flight tickets.pdf").collectionId)
    }
}
