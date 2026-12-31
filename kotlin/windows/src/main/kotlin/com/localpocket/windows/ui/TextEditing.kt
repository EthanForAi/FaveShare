package com.localpocket.windows.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.focusable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.CloseFullscreen
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.OpenInFull
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.key.*
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.localpocket.core.FavoriteDetail
import com.localpocket.core.FavoriteKind
import com.localpocket.shared.theme.Fave
import com.localpocket.shared.theme.FaveShape
import com.localpocket.windows.model.LibraryModel
import com.localpocket.windows.t
import kotlinx.coroutines.launch

// Reading and editing a saved text: in the detail panel, or expanded over the whole window
// (the Mac's TextEditing.swift).

/**
 * The tallest a text gets in a panel [panel] high; a longer one scrolls inside. A strip below it
 * shows that there is more.
 */
fun previewTextHeight(panel: Dp): Dp = maxOf(200.dp, panel - 110.dp)

@Composable
internal fun bodyStyle(kind: FavoriteKind): TextStyle =
    if (kind == FavoriteKind.CODE) TextStyle(fontSize = 13.sp, fontFamily = Mono, color = Fave.colors.ink) else TextStyle(fontSize = 14.sp, color = Fave.colors.ink)

/** Expand, or Collapse while the text fills the window. */
@Composable
internal fun ExpandTextButton(lib: LibraryModel) {
    if (lib.textExpanded) IconPill(Icons.Outlined.CloseFullscreen, t("Collapse"), tag = "detail.collapse") { lib.expandText(false) }
    else IconPill(Icons.Outlined.OpenInFull, t("Expand"), tag = "detail.expand") { lib.expandText(true) }
}

/** The open text of a favorite. Takes all the room it is given, ready to type. */
@Composable
internal fun BodyEditor(lib: LibraryModel, d: FavoriteDetail, modifier: Modifier = Modifier) {
    val c = Fave.colors
    val shape = RoundedCornerShape(FaveShape.radiusL)
    val scope = rememberCoroutineScope()
    val focus = remember { FocusRequester() }
    val draft = lib.bodyDrafts[d.id] ?: return
    BasicTextField(draft.value, { lib.setBodyDraft(d.id, it) }, textStyle = bodyStyle(d.summary.kind), cursorBrush = SolidColor(c.primary),
        modifier = modifier.fillMaxWidth().fillMaxHeight().background(c.surface, shape).border(1.5.dp, c.primary, shape).padding(8.dp)
            .focusRequester(focus)
            .onPreviewKeyEvent { e ->
                if (e.type == KeyEventType.KeyDown && e.isCtrlPressed && e.key == Key.Enter) { scope.launch { lib.saveBodyDraft(d.id) }; true } else false
            }
            .semantics { contentDescription = t("Edit text") }.testTag("detail.bodyEditor"))
    LaunchedEffect(d.id) { runCatching { focus.requestFocus() } }
}

@Composable
internal fun BodyEditorButtons(lib: LibraryModel, id: String) {
    val scope = rememberCoroutineScope()
    Pill(t("Cancel"), tag = "detail.cancelBody") { lib.cancelEditingBody(id) }
    Pill(t("Save"), PillKind.PRIMARY, tag = "detail.saveBody") { scope.launch { lib.saveBodyDraft(id) } }
}

/** A text over the whole window: title and buttons on top, the rest is the text. Esc collapses. */
@Composable
fun ExpandedText(lib: LibraryModel, d: FavoriteDetail) {
    val c = Fave.colors
    val focus = remember { FocusRequester() }
    val editing = d.id in lib.bodyDrafts
    Column(
        Modifier.fillMaxSize().background(c.surface).pointerInput(Unit) { detectTapGestures { } }
            .onPreviewKeyEvent { e -> if (e.type == KeyEventType.KeyDown && e.key == Key.Escape) { lib.expandText(false); true } else false }
            .focusRequester(focus).focusable().testTag("detail.expanded"),
    ) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Txt(d.summary.title, 17f, FontWeight.SemiBold, maxLines = 1, modifier = Modifier.weight(1f))
            ExpandTextButton(lib)
            if (editing) BodyEditorButtons(lib, d.id)
            else IconPill(Icons.Outlined.Edit, t("Edit text"), tag = "detail.edit") { lib.beginEditingBody(d) }
        }
        Divider()
        if (editing) Box(Modifier.weight(1f).padding(20.dp)) { BodyEditor(lib, d) }
        else SelectionContainer(Modifier.weight(1f).verticalScroll(rememberScrollState())) {
            BasicText(d.body ?: "", Modifier.fillMaxWidth().padding(20.dp).testTag("detail.body"), style = bodyStyle(d.summary.kind))
        }
    }
    // The list below must not get the keys (arrows, Delete) while it is covered.
    LaunchedEffect(editing) { if (!editing) runCatching { focus.requestFocus() } }
}
