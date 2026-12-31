package com.localpocket.windows

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.test.*
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.unit.dp
import com.localpocket.core.FavoriteKind
import com.localpocket.windows.model.SidebarItem
import com.localpocket.windows.model.hasTextPreview
import com.localpocket.windows.ui.MainContent
import com.localpocket.windows.ui.previewTextHeight
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * Editing a saved text in the detail panel and expanded over the window: what stays, what is saved,
 * and what ends it (the Mac's TextEditingTests).
 */
@OptIn(ExperimentalTestApi::class)
class TextEditingTest {
    private fun ComposeUiTest.open(title: String, app: TestApp): String {
        waitForText(title)
        onNodeWithTag("row.$title").performClick()
        waitFor { app.env.library.detail?.summary?.title == title }
        waitForIdle()
        return app.env.library.detail!!.id
    }

    @Test fun draftSurvivesSelectingAnotherFavorite() = runComposeUiTest {
        // Case: edit "School pickup", type, click "Router admin", come back; then open History and come back.
        // Expected: the editor is open with the unsaved text both times; the saved text is unchanged.
        val app = TestApp(); show(app)
        val id = open("School pickup", app)
        onNodeWithTag("detail.edit").performClick()
        onNodeWithTag("detail.bodyEditor").performTextReplacement("Wednesdays 16:00")
        open("Router admin", app)
        onNodeWithTag("detail.bodyEditor").assertDoesNotExist()
        open("School pickup", app)
        onNodeWithTag("detail.bodyEditor").assertTextEquals("Wednesdays 16:00")
        runOnIdle { app.env.library.select(SidebarItem.History) }
        waitGone("detail")
        runOnIdle { app.env.library.select(SidebarItem.All) }
        open("School pickup", app)
        onNodeWithTag("detail.bodyEditor").assertTextEquals("Wednesdays 16:00")
        assertEquals("Tuesdays 15:30, gate B", core { app.core.favorite(id) }.body)
    }

    @Test fun unchangedEditorClosesWhenLeaving() = runComposeUiTest {
        // Case: open the editor, change nothing, select another favorite and come back.
        // Expected: the text is shown, not the editor.
        val app = TestApp(); show(app)
        open("School pickup", app)
        onNodeWithTag("detail.edit").performClick()
        onNodeWithTag("detail.bodyEditor").assertExists()
        open("Router admin", app)
        open("School pickup", app)
        onNodeWithTag("detail.bodyEditor").assertDoesNotExist()
        onNodeWithTag("detail.body").assertTextContains("Tuesdays 15:30, gate B")
    }

    @Test fun cancelAndEmptySave() = runComposeUiTest {
        // Case: type and Cancel; edit again, empty the text and Save.
        // Expected: Cancel shows the saved text again; the empty text gives "Write something first." and the editor stays open; nothing is saved.
        val app = TestApp(); show(app)
        val id = open("School pickup", app)
        onNodeWithTag("detail.edit").performClick()
        onNodeWithTag("detail.bodyEditor").performTextReplacement("Wrong")
        onNodeWithTag("detail.cancelBody").performClick()
        onNodeWithTag("detail.body").assertTextContains("Tuesdays 15:30, gate B")
        onNodeWithTag("detail.edit").performClick()
        onNodeWithTag("detail.bodyEditor").assertTextEquals("Tuesdays 15:30, gate B")
        onNodeWithTag("detail.bodyEditor").performTextReplacement(" ")
        onNodeWithTag("detail.saveBody").performClick()
        waitToast(app, "Write something first.")
        onNodeWithTag("detail.bodyEditor").assertExists()
        assertEquals("Tuesdays 15:30, gate B", core { app.core.favorite(id) }.body)
    }

    @Test fun expandTypeCollapseAndSave() = runComposeUiTest {
        // Case: edit in the panel, Expand, type on, Esc, Expand again, Ctrl+Enter.
        // Expected: one editor at a time with the same text and cursor; Esc collapses without losing or saving; Ctrl+Enter saves and the window shows the new text, still expanded.
        val app = TestApp(); show(app)
        val id = open("School pickup", app)
        onNodeWithTag("detail.edit").performClick()
        onNodeWithTag("detail.bodyEditor").performTextReplacement("Wednesdays")
        onNodeWithTag("detail.expand").performClick()
        waitForTag("detail.expanded")
        onNodeWithTag("detail.bodyEditor").assertTextEquals("Wednesdays").assertIsFocused()
        assertEquals(TextRange(10), app.env.library.bodyDrafts[id]!!.value.selection)
        onNodeWithTag("detail.bodyEditor").performTextInput(" 16:00")
        onNodeWithTag("detail.bodyEditor").performKeyInput { pressKey(Key.Escape) }
        waitGone("detail.expanded")
        onNodeWithTag("detail.bodyEditor").assertTextEquals("Wednesdays 16:00")
        assertEquals("Tuesdays 15:30, gate B", core { app.core.favorite(id) }.body)
        onNodeWithTag("detail.expand").performClick()
        waitForTag("detail.expanded")
        onNodeWithTag("detail.bodyEditor").performKeyInput { withKeyDown(Key.CtrlLeft) { pressKey(Key.Enter) } }
        waitGone("detail.bodyEditor")
        assertEquals("Wednesdays 16:00", core { app.core.favorite(id) }.body)
        onNodeWithTag("detail.expanded").assertExists()
        onNode(hasTestTag("detail.body") and hasAnyAncestor(hasTestTag("detail.expanded"))).assertTextContains("Wednesdays 16:00")
    }

    @Test fun readingExpandedKeepsKeysFromTheList() = runComposeUiTest {
        // Case: Expand without editing, press Delete and the Down arrow, then Esc.
        // Expected: no delete question, the same favorite stays selected, Esc shows the list and panel again.
        val app = TestApp(); show(app)
        val id = open("School pickup", app)
        onNodeWithTag("detail.expand").performClick()
        waitForTag("detail.expanded")
        onNodeWithTag("detail.expanded").assertIsFocused()
        onNodeWithTag("detail.expanded").performKeyInput { pressKey(Key.Delete); pressKey(Key.DirectionDown) }
        waitForIdle()
        assertNull(app.env.library.pendingDelete)
        assertEquals(setOf(id), app.env.library.selection)
        onNodeWithTag("detail.expanded").performKeyInput { pressKey(Key.Escape) }
        waitGone("detail.expanded")
        onNodeWithTag("detail.body").assertExists()
    }

    @Test fun whatEndsExpanded() = runComposeUiTest {
        // Case: expanded, then: another favorite selected; History opened; the favorite deleted on another device with unsaved text.
        // Expected: not expanded each time and not again on coming back; the unsaved text is still kept.
        val app = TestApp(); show(app)
        val lib = app.env.library
        val id = open("School pickup", app)
        runOnIdle { lib.expandText(true) }
        waitForTag("detail.expanded")
        // Selected in the model: a second click on the same row so soon would be a double-click.
        fun select(title: String) {
            runOnIdle { lib.selectItems(setOf(lib.items.first { it.title == title }.id)) }
            waitFor { lib.detail?.summary?.title == title }
        }
        select("Router admin")
        waitGone("detail.expanded")
        select("School pickup")
        onNodeWithTag("detail.expanded").assertDoesNotExist()
        runOnIdle { lib.expandText(true) }
        runOnIdle { lib.select(SidebarItem.History) }
        waitGone("detail.expanded")
        runOnIdle { lib.select(SidebarItem.All) }
        waitForText("School pickup")
        select("School pickup")
        onNodeWithTag("detail.expanded").assertDoesNotExist()
        onNodeWithTag("detail.edit").performClick()
        onNodeWithTag("detail.bodyEditor").performTextReplacement("Wednesdays")
        onNodeWithTag("detail.expand").performClick()
        waitForTag("detail.expanded")
        core { app.core.delete(listOf(id)) }
        waitGone("detail.expanded")
        assertEquals("Wednesdays", lib.bodyDrafts[id]?.value?.text)
    }

    @Test fun onlyTextAndCodeExpand() = runComposeUiTest {
        // Case: every kind; then the link "Lemon cake recipe" on screen.
        // Expected: only text and code can be expanded; the link has no Expand button.
        assertEquals(setOf(FavoriteKind.TEXT, FavoriteKind.CODE), FavoriteKind.entries.filter { it.hasTextPreview }.toSet())
        val app = TestApp(); show(app)
        open("Lemon cake recipe", app)
        onNodeWithTag("detail.expand").assertDoesNotExist()
    }

    @Test fun editorFillsThePanelAndTheWindow() = runComposeUiTest {
        // Case: edit a text in a 1000 × 740 window, then expanded.
        // Expected: taller than the old limit of 240 in the panel; expanded at least 600 high and 940 wide.
        val app = TestApp()
        show(app) { Box(Modifier.requiredSize(1000.dp, 740.dp)) { MainContent(app.env) } }
        open("School pickup", app)
        onNodeWithTag("detail.edit").performClick()
        val panel = onNodeWithTag("detail.bodyEditor").getUnclippedBoundsInRoot()
        assertTrue(panel.bottom - panel.top > 400.dp, "panel editor ${panel.bottom - panel.top}")
        onNodeWithTag("detail.saveBody").assertExists()
        onNodeWithTag("detail.expand").performClick()
        waitForTag("detail.expanded")
        val full = onNodeWithTag("detail.bodyEditor").getUnclippedBoundsInRoot()
        assertTrue(full.bottom - full.top >= 600.dp && full.right - full.left >= 940.dp, "expanded editor $full")
    }

    @Test fun textHeightInThePanel() {
        // Case: panels 200, 310 and 900 high.
        // Expected: at most 200, 200 and 790 of text: never less than before, and a strip of the rest stays visible.
        assertEquals(listOf(200.dp, 200.dp, 790.dp), listOf(200.dp, 310.dp, 900.dp).map(::previewTextHeight))
    }

    @Test fun newFavoriteHasRoomAndFitsTheSmallestWindow() = runComposeUiTest {
        // Case: New in a 1000 × 740 window, then in one 480 high (the smallest window is 520 with its title bar).
        // Expected: the text field is 240 high; in the small window it gets lower and Save stays inside the window.
        val app = TestApp()
        val size = androidx.compose.runtime.mutableStateOf(740.dp)
        show(app) { Box(Modifier.requiredSize(1000.dp, size.value)) { MainContent(app.env) } }
        waitForText("Wi-Fi at grandma's")
        onNodeWithTag("favorites.new").performClick()
        waitForTag("newFavorite")
        val body = onNodeWithTag("newFavorite.body").getUnclippedBoundsInRoot()
        assertTrue(body.bottom - body.top in 220.dp..240.dp, "text field ${body.bottom - body.top}")
        size.value = 480.dp
        waitForIdle()
        val main = onNodeWithTag("main").getUnclippedBoundsInRoot()
        val save = onNodeWithTag("newFavorite.save").getUnclippedBoundsInRoot()
        assertTrue(save.bottom <= main.bottom && save.bottom - save.top >= 28.dp, "Save $save in $main")
    }
}
