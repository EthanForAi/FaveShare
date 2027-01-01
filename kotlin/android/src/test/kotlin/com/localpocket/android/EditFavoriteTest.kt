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

/** The Edit sheet of a favorite while another device changes the same favorite (Robolectric, FakeCore). */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class EditFavoriteTest {
    @get:Rule val rule = createComposeRule()

    private fun waitTag(tag: String) = rule.waitUntil(5000) { rule.onAllNodesWithTag(tag).fetchSemanticsNodes().isNotEmpty() }
    private fun waitGone(tag: String) = rule.waitUntil(5000) { rule.onAllNodesWithTag(tag).fetchSemanticsNodes().isEmpty() }

    /** "School pickup" with its Edit sheet open. */
    private fun edit(): Pair<Harness, String> {
        val h = rule.launch(FakeCore("Pixel 9", DeviceKind.ANDROID))
        waitTag("tab.favorites")
        rule.onNodeWithTag("tab.favorites").tap()
        waitTag("favorites.list")
        rule.onNodeWithTag("favorites.list").performScrollToNode(hasTestTag("favorite.row.School pickup"))
        rule.onNodeWithTag("favorite.row.School pickup").tap()
        waitTag("detail.edit")
        rule.onNodeWithTag("detail.edit").tap()
        waitTag("edit.save")
        return h to runBlocking { h.core.favorites(FavoriteQuery()) }.first { it.title == "School pickup" }.id
    }

    /** Another device changes the favorite, and the screen below the sheet has it. */
    private fun otherDevice(h: Harness, id: String, title: String? = null, body: String? = null, notes: String? = null) {
        runBlocking { h.core.update(id, title, body, notes) }
        rule.waitForIdle()
        if (title != null) rule.waitUntil(5000) { rule.onNodeWithTag("detail.title").fetchSemanticsNode().config.toString().contains(title) }
        if (body != null) rule.waitUntil(5000) { rule.onNodeWithTag("detail.body").fetchSemanticsNode().config.toString().contains(body) }
    }

    @Test fun saveKeepsWhatAnotherDeviceWroteMeanwhile() {
        // Case: type "Wednesdays" as the text; another device changes it to "Mondays"; Save.
        // Expected: neither text is lost: "Edited on both devices" with "Wednesdays" and "Mondays".
        val (h, id) = edit()
        rule.onNodeWithTag("edit.body").performTextReplacement("Wednesdays")
        otherDevice(h, id, body = "Mondays")
        rule.onNodeWithTag("edit.save").tap()
        waitGone("edit.save")
        val d = runBlocking { h.core.favorite(id) }
        assertEquals("Wednesdays", d.body)
        assertEquals(listOf("Wednesdays", "Mondays"), d.conflict?.let { listOf(it.a.text, it.b.text) })
    }

    @Test fun savingTheTitleLeavesTheRestAsTheOtherDeviceWroteIt() {
        // Case: type only a new title "Pickup"; another device changes the text to "Mondays" and the notes to "Blue bag"; Save.
        // Expected: title "Pickup", text "Mondays", notes "Blue bag", no conflict.
        val (h, id) = edit()
        rule.onNodeWithTag("edit.title").performTextReplacement("Pickup")
        otherDevice(h, id, body = "Mondays", notes = "Blue bag")
        rule.onNodeWithTag("edit.save").tap()
        waitGone("edit.save")
        val d = runBlocking { h.core.favorite(id) }
        assertEquals(listOf("Pickup", "Mondays", "Blue bag"), listOf(d.summary.title, d.body, d.notes))
        assertNull(d.conflict)
    }
}
