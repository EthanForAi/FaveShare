package com.localpocket.windows

import com.localpocket.core.DeviceKind
import com.localpocket.core.FaveCore
import com.localpocket.core.FavoriteDetail
import com.localpocket.shared.fake.FakeCore
import kotlinx.coroutines.CompletableDeferred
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

    @Test fun conflictStaysInSightWhileEditing() = runComposeUiTest {
        // Case: while a text is edited, another device's version arrives; then Expand; then Save without typing.
        // Expected: "Edited on both devices" with the other text above the editor in both places; Save without typing keeps the conflict.
        val app = TestApp(); show(app)
        val id = open("School pickup", app)
        onNodeWithTag("detail.edit").performClick()
        app.fake.simulateConflict(id, "Ann's iPhone", "Thursdays 14:00")
        waitForTag("conflict")
        onNodeWithText("Thursdays 14:00").assertIsDisplayed()   // the one a Save would replace, without scrolling
        onNodeWithTag("detail.bodyEditor").assertExists()
        onNodeWithTag("detail.expand").performClick()
        waitForTag("detail.expanded")
        onNode(hasTestTag("conflict") and hasAnyAncestor(hasTestTag("detail.expanded"))).assertExists()
        onNodeWithTag("detail.saveBody").performClick()
        waitGone("detail.bodyEditor")
        assertTrue(core { app.core.favorite(id) }.conflict != null)
    }

    @Test fun saveKeepsWhatAnotherDeviceWroteMeanwhile() = runComposeUiTest {
        // Case: edit "School pickup" and type "Wednesdays"; another device changes it to "Mondays"; Save.
        // Expected: neither text is lost: "Edited on both devices" with "Wednesdays" and "Mondays".
        val app = TestApp(); show(app)
        val id = open("School pickup", app)
        onNodeWithTag("detail.edit").performClick()
        onNodeWithTag("detail.bodyEditor").performTextReplacement("Wednesdays")
        core { app.core.update(id, null, "Mondays", null) }
        waitFor { app.env.library.detail?.body == "Mondays" }
        onNodeWithTag("detail.saveBody").performClick()
        waitGone("detail.bodyEditor")
        val d = core { app.core.favorite(id) }
        assertEquals("Wednesdays", d.body)
        assertEquals(listOf("Wednesdays", "Mondays"), d.conflict?.let { listOf(it.a.text, it.b.text) })
    }

    @Test fun aChoiceMadeWhileEditingIsNotAskedAgain() = runComposeUiTest {
        // Case: edit "School pickup" and type "Wednesdays"; a conflict with "Thursdays" arrives; keep "Thursdays"; Save.
        // Expected: "Wednesdays" is saved and there is no conflict: both were seen.
        val app = TestApp(); show(app)
        val id = open("School pickup", app)
        onNodeWithTag("detail.edit").performClick()
        onNodeWithTag("detail.bodyEditor").performTextReplacement("Wednesdays")
        app.fake.simulateConflict(id, "Ann's iPhone", "Thursdays")
        waitForTag("conflict")
        onNodeWithTag("conflict.keep.Ann's iPhone").performClick()
        waitGone("conflict")
        waitFor { app.env.library.detail?.body == "Thursdays" }
        onNodeWithTag("detail.saveBody").performClick()
        waitGone("detail.bodyEditor")
        val d = core { app.core.favorite(id) }
        assertEquals("Wednesdays", d.body)
        assertNull(d.conflict)
    }

    @Test fun keepBothWhileEditingLosesNeither() = runComposeUiTest {
        // Case: edit "School pickup" and type "Wednesdays"; "Mondays" and "Thursdays" arrive as a conflict; Keep both; Save.
        // Expected: "Thursdays" is a favorite of its own; this one has "Wednesdays" and "Edited on both devices" with "Mondays".
        val app = TestApp(); show(app)
        val id = open("School pickup", app)
        onNodeWithTag("detail.edit").performClick()
        onNodeWithTag("detail.bodyEditor").performTextReplacement("Wednesdays")
        core { app.core.update(id, null, "Mondays", null) }
        app.fake.simulateConflict(id, "Ann's iPhone", "Thursdays")
        waitForTag("conflict")
        onNodeWithTag("conflict.keepBoth").performScrollTo().performClick()
        waitFor { app.env.library.items.any { it.subtitle == "Thursdays" } }
        waitGone("conflict")
        onNodeWithTag("detail.saveBody").performClick()
        waitGone("detail.bodyEditor")
        assertEquals(listOf("Wednesdays", "Mondays"), core { app.core.favorite(id) }.conflict?.let { listOf(it.a.text, it.b.text) })
    }

    @Test fun notesTypedBeforeEditingAreSaved() = runComposeUiTest {
        // Case: type a note and click Edit text at once; Cancel; type more and click Expand at once.
        // Expected: both times the note is saved and still shown afterwards.
        val app = TestApp(); show(app)
        val id = open("School pickup", app)
        onNodeWithTag("detail.notes").performScrollTo().performClick()
        onNodeWithTag("detail.notes").performTextReplacement("Blue bag")
        onNodeWithTag("detail.edit").performClick()
        waitFor { core { app.core.favorite(id) }.notes == "Blue bag" }
        onNodeWithTag("detail.cancelBody").performClick()
        onNodeWithTag("detail.notes").assertTextEquals("Blue bag")
        onNodeWithTag("detail.notes").performTextReplacement("Red bag")
        onNodeWithTag("detail.expand").performClick()
        waitFor { core { app.core.favorite(id) }.notes == "Red bag" }
    }

    // Title and notes

    private fun conflict(d: FavoriteDetail) = d.conflict?.let { listOf(it.field, it.a.text, it.b.text) }

    /** Another device's change, on screen. */
    private fun ComposeUiTest.arrives(app: TestApp, id: String, title: String? = null, notes: String? = null) {
        core { app.core.update(id, title, null, notes) }
        waitFor { app.env.library.detail?.let { (title == null || it.summary.title == title) && (notes == null || it.notes == notes) } == true }
        waitForIdle()
    }

    private fun ComposeUiTest.clickAway() { onNodeWithTag("favorites.search").performClick(); waitForIdle() }

    @Test fun clickingIntoTitleOrNotesWritesNothing() = runComposeUiTest {
        // Case: click into the title, type nothing; "Gym" arrives from another device; click away. The same with the notes and "Gate C".
        // Expected: both stay as the other device wrote them, without a conflict, and the fields show them.
        val app = TestApp(); show(app)
        val id = open("School pickup", app)
        onNodeWithTag("detail.title").performClick().assertIsFocused()
        arrives(app, id, title = "Gym")
        clickAway()
        assertEquals("Gym", core { app.core.favorite(id) }.summary.title)
        assertNull(core { app.core.favorite(id) }.conflict)
        onNodeWithTag("detail.title").assertTextEquals("Gym")
        onNodeWithTag("detail.notes").performScrollTo().performClick().assertIsFocused()
        arrives(app, id, notes = "Gate C")
        clickAway()
        assertEquals("Gate C", core { app.core.favorite(id) }.notes)
        onNodeWithTag("detail.notes").assertTextEquals("Gate C")
    }

    @Test fun notesWithoutTypingAreNotWrittenWhenTheEditorOpens() = runComposeUiTest {
        // Case: click into the notes, type nothing; "Gate C" arrives; Edit text; Cancel.
        // Expected: the notes stay "Gate C", and the field shows them.
        val app = TestApp(); show(app)
        val id = open("School pickup", app)
        onNodeWithTag("detail.notes").performScrollTo().performClick().assertIsFocused()
        arrives(app, id, notes = "Gate C")
        onNodeWithTag("detail.edit").performScrollTo().performClick()
        waitForTag("detail.bodyEditor")
        waitForIdle()
        onNodeWithTag("detail.cancelBody").performClick()
        assertEquals("Gate C", core { app.core.favorite(id) }.notes)
        onNodeWithTag("detail.notes").assertTextEquals("Gate C")
    }

    @Test fun aTypedTitleKeepsWhatAnotherDeviceWroteMeanwhile() = runComposeUiTest {
        // Case: type the title "Pool"; "Gym" arrives from another device; click away.
        // Expected: neither is lost: "Edited on both devices" with the titles "Pool" and "Gym".
        val app = TestApp(); show(app)
        val id = open("School pickup", app)
        onNodeWithTag("detail.title").performClick()
        onNodeWithTag("detail.title").performTextReplacement("Pool")
        arrives(app, id, title = "Gym")
        clickAway()
        waitFor { core { app.core.favorite(id) }.summary.title == "Pool" }
        waitForTag("conflict")
        assertEquals(listOf("title", "Pool", "Gym"), conflict(core { app.core.favorite(id) }))
    }

    @Test fun aTitleSavedWithEnterIsNotWrittenAgain() = runComposeUiTest {
        // Case: type "Pool" and press Enter; then "Gym" arrives from another device; click away.
        // Expected: Enter saves "Pool" without a conflict; clicking away leaves "Gym", also without one.
        val app = TestApp(); show(app)
        val id = open("School pickup", app)
        onNodeWithTag("detail.title").performClick()
        onNodeWithTag("detail.title").performTextReplacement("Pool")
        onNodeWithTag("detail.title").performKeyInput { pressKey(Key.Enter) }
        waitFor { app.env.library.detail?.summary?.title == "Pool" }
        assertNull(core { app.core.favorite(id) }.conflict)
        arrives(app, id, title = "Gym")
        clickAway()
        assertEquals("Gym", core { app.core.favorite(id) }.summary.title)
        assertNull(core { app.core.favorite(id) }.conflict)
        onNodeWithTag("detail.title").assertTextEquals("Gym")
    }

    /** A library that cannot write while [full], as with a full disk. */
    private class FullCore(val fake: FakeCore) : FaveCore by fake {
        var full = false
        private fun check() { if (full) throw java.io.IOException("disk full") }
        override suspend fun update(id: String, title: String?, body: String?, notes: String?) { check(); fake.update(id, title, body, notes) }
        override suspend fun saveEdit(start: FavoriteDetail, title: String?, body: String?, notes: String?) { check(); fake.saveEdit(start, title, body, notes) }
    }

    @Test fun aFailedSaveOfTitleOrNotesIsTriedAgain() = runComposeUiTest {
        // Case: type a title, click away while the disk is full; click into it and away again once there is room. The same with a note.
        // Expected: the first time an error shows and nothing is saved; the second time it is saved, without a conflict.
        val disk = FullCore(FakeCore("Ann's PC", DeviceKind.WINDOWS))
        val app = TestApp(disk); show(app)
        val id = open("School pickup", app)
        fun failsThenSaves(tag: String, text: String, saved: (FavoriteDetail) -> String) {
            val before = app.env.toasts.log.size
            disk.full = true
            onNodeWithTag(tag).performClick()
            onNodeWithTag(tag).performTextReplacement(text)
            clickAway()
            waitFor { app.env.toasts.log.size == before + 1 }
            assertTrue(saved(core { app.core.favorite(id) }) != text)
            disk.full = false
            onNodeWithTag(tag).performClick()
            clickAway()
            waitFor { saved(core { app.core.favorite(id) }) == text }
            waitFor { app.env.library.detail?.let(saved) == text }   // its reload would replace the unsaved note of the next round
            waitForIdle()
        }
        failsThenSaves("detail.title", "Pool") { it.summary.title }
        failsThenSaves("detail.notes", "Blue bag") { it.notes }
        assertNull(core { app.core.favorite(id) }.conflict)
    }

    @Test fun typedNotesReplaceWhatAnotherDeviceWrote() = runComposeUiTest {
        // Case: type the note "Blue bag"; "Red bag" arrives from another device; click away.
        // Expected: the last one written wins: "Blue bag", no conflict.
        val app = TestApp(); show(app)
        val id = open("School pickup", app)
        onNodeWithTag("detail.notes").performScrollTo().performClick()
        onNodeWithTag("detail.notes").performTextReplacement("Blue bag")
        arrives(app, id, notes = "Red bag")
        clickAway()
        waitFor { core { app.core.favorite(id) }.notes == "Blue bag" }
        assertNull(core { app.core.favorite(id) }.conflict)
    }

    @Test fun tabStaysInTheExpandedText() = runComposeUiTest {
        // Case: Expand, press Tab 30 times, then Delete and Down; then Esc.
        // Expected: no delete question, the same favorite selected; Esc collapses.
        val app = TestApp(); show(app)
        val id = open("School pickup", app)
        onNodeWithTag("detail.expand").performClick()
        waitForTag("detail.expanded")
        repeat(30) { onNodeWithTag("main").performKeyInput { pressKey(Key.Tab) } }
        onNodeWithTag("main").performKeyInput { pressKey(Key.Delete); pressKey(Key.DirectionDown) }
        waitForIdle()
        assertNull(app.env.library.pendingDelete)
        assertEquals(setOf(id), app.env.library.selection)
        onNodeWithTag("main").performKeyInput { pressKey(Key.Escape) }
        waitGone("detail.expanded")
    }

    @Test fun keysComeBackAfterASheet() = runComposeUiTest {
        // Case: Expand, open New favorite, Esc, Esc; the same while editing, Backspace after the first Esc.
        // Expected: the first Esc closes the sheet, the second collapses; while editing Backspace takes the last letter of the text.
        val app = TestApp(); show(app)
        val id = open("School pickup", app)
        onNodeWithTag("detail.expand").performClick()
        waitForTag("detail.expanded")
        fun sheetAndEscape() {
            runOnIdle { app.env.library.showNewFavorite = true }
            waitForTag("newFavorite")
            onNodeWithTag("newFavorite.title").assertIsFocused().performKeyInput { pressKey(Key.Escape) }
            waitGone("newFavorite")
        }
        sheetAndEscape()
        onNodeWithTag("detail.expanded").assertIsFocused().performKeyInput { pressKey(Key.Escape) }
        waitGone("detail.expanded")
        onNodeWithTag("detail.edit").performClick()
        onNodeWithTag("detail.expand").performClick()
        waitForTag("detail.expanded")
        sheetAndEscape()
        onNodeWithTag("detail.bodyEditor").assertIsFocused().performKeyInput { pressKey(Key.MoveEnd); pressKey(Key.Backspace) }
        waitFor { app.env.library.bodyDrafts[id]?.value?.text == "Tuesdays 15:30, gate " }
    }

    /** A library that takes its time: a changed text is written when the test says so. */
    private class SlowCore(val fake: FakeCore) : FaveCore by fake {
        val write = CompletableDeferred<Unit>()
        var writing = false
        override suspend fun saveEdit(start: FavoriteDetail, title: String?, body: String?, notes: String?) {
            writing = true; write.await()
            fake.saveEdit(start, title, body, notes)
        }
    }

    @Test fun collapsingRightAfterSaveShowsNoError() = runComposeUiTest {
        // Case: edit expanded, click Save, click Collapse before the text is written.
        // Expected: the text is saved, the editor closes, the only toast is "Saved".
        val slow = SlowCore(FakeCore("Ann's PC", DeviceKind.WINDOWS))
        val app = TestApp(slow); show(app)
        val id = open("School pickup", app)
        onNodeWithTag("detail.expand").performClick()
        waitForTag("detail.expanded")
        onNodeWithTag("detail.edit").performClick()
        onNodeWithTag("detail.bodyEditor").performTextReplacement("Wednesdays")
        val before = app.env.toasts.log.size
        onNodeWithTag("detail.saveBody").performClick()
        waitFor { slow.writing }
        onNodeWithTag("detail.collapse").performClick()
        waitGone("detail.expanded")
        slow.write.complete(Unit)
        waitFor { app.env.library.bodyDrafts.isEmpty() }
        assertEquals("Wednesdays", core { app.core.favorite(id) }.body)
        assertEquals(listOf("Saved"), app.env.toasts.log.drop(before))
    }

    @Test fun textTypedDuringASaveIsKept() = runComposeUiTest {
        // Case: type "Wednesdays", Save; before it is written type the old text again, Save again and select another favorite.
        // Expected: "Wednesdays" is saved, the old text is kept as unsaved text.
        val slow = SlowCore(FakeCore("Ann's PC", DeviceKind.WINDOWS))
        val app = TestApp(slow); show(app)
        val id = open("School pickup", app)
        onNodeWithTag("detail.edit").performClick()
        onNodeWithTag("detail.bodyEditor").performTextReplacement("Wednesdays")
        onNodeWithTag("detail.saveBody").performClick()
        waitFor { slow.writing }
        onNodeWithTag("detail.bodyEditor").performTextReplacement("Tuesdays 15:30, gate B")
        onNodeWithTag("detail.saveBody").performClick()
        open("Router admin", app)
        slow.write.complete(Unit)
        waitFor { core { app.core.favorite(id) }.body == "Wednesdays" }
        waitFor { app.env.library.bodyDrafts[id]?.original == "Wednesdays" }
        assertEquals("Tuesdays 15:30, gate B", app.env.library.bodyDrafts[id]?.value?.text)
    }

    @Test fun comingBackToUnsavedTextLeavesTheKeyboardAlone() = runComposeUiTest {
        // Case: unsaved text in "School pickup", another favorite selected; type "pickup" in search, which selects "School pickup".
        // Expected: its editor is open with the unsaved text, the keyboard stays in the search field; also after a sheet was open.
        val app = TestApp(); show(app)
        val id = open("School pickup", app)
        onNodeWithTag("detail.edit").performClick()
        onNodeWithTag("detail.bodyEditor").performTextReplacement("Gate C")
        open("Router admin", app)
        onNodeWithTag("favorites.search").performClick()
        onNodeWithTag("favorites.search").performTextInput("pickup")
        runOnIdle { app.env.library.selectItems(setOf(id)) }
        waitForTag("detail.bodyEditor")
        waitForIdle()
        onNodeWithTag("favorites.search").assertIsFocused()
        runOnIdle { app.env.library.showNewFavorite = true }
        waitForTag("newFavorite")
        onNodeWithTag("newFavorite.title").performKeyInput { pressKey(Key.Escape) }
        waitGone("newFavorite")
        onNodeWithTag("detail.bodyEditor").assertIsNotFocused()
        assertEquals("Gate C", app.env.library.bodyDrafts[id]?.value?.text)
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
