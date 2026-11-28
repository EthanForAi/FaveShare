package com.localpocket.windows.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.hoverable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsHoveredAsState
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.PushPin
import androidx.compose.material.icons.outlined.Search
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.key.*
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.localpocket.core.FavoriteSummary
import com.localpocket.shared.theme.Fave
import com.localpocket.windows.AppEnv
import com.localpocket.windows.model.QuickPanelModel
import com.localpocket.windows.t
import kotlinx.coroutines.launch

/** Key → quick panel key: ↑ ↓ Enter Esc, and Ctrl+N / Ctrl+P like the Mac. */
fun quickKey(key: Key, ctrl: Boolean): QuickPanelModel.Key? = when {
    key == Key.DirectionDown -> QuickPanelModel.Key.DOWN
    key == Key.DirectionUp -> QuickPanelModel.Key.UP
    key == Key.Enter || key == Key.NumPadEnter -> QuickPanelModel.Key.ENTER
    key == Key.Escape -> QuickPanelModel.Key.ESCAPE
    ctrl && key == Key.N -> QuickPanelModel.Key.DOWN
    ctrl && key == Key.P -> QuickPanelModel.Key.UP
    else -> null
}

const val QUICK_ROW_HEIGHT = 48
const val QUICK_MAX_ROWS = 6

/** The quick panel card: search, up to 8 results, keyboard hints, Open FaveShare. */
@Composable
fun QuickPanelContent(env: AppEnv) {
    val q = env.quick
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    val focus = remember { FocusRequester() }
    val list = rememberLazyListState()
    LaunchedEffect(q.presentation) { runCatching { focus.requestFocus() } }
    LaunchedEffect(q.index) { if (q.index in q.results.indices) list.animateScrollToItem(q.index) }
    fun pick(item: FavoriteSummary) { scope.launch { env.pickFromQuickPanel(item) } }
    Column(
        Modifier.width(560.dp).background(c.surface, RoundedCornerShape(16.dp)).border(1.dp, c.line, RoundedCornerShape(16.dp)).padding(14.dp).testTag("quickPanel")
            .onPreviewKeyEvent { e ->
                if (e.type != KeyEventType.KeyDown) return@onPreviewKeyEvent false
                val k = quickKey(e.key, e.isCtrlPressed) ?: return@onPreviewKeyEvent false
                when (val o = q.handle(k)) {
                    is QuickPanelModel.Outcome.Pick -> pick(o.item)
                    QuickPanelModel.Outcome.Close -> env.hideQuickPanel()
                    else -> {}
                }
                true
            },
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Row(Modifier.height(40.dp).padding(horizontal = 6.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Ic(Icons.Outlined.Search, c.muted, 18.dp)
            Box(Modifier.weight(1f)) {
                if (q.query.isEmpty()) Txt(t("Search your favorites"), 18f, color = c.muted)
                BasicTextField(q.query, q::updateQuery, singleLine = true, textStyle = TextStyle(fontSize = 18.sp, color = c.ink), cursorBrush = SolidColor(c.primary),
                    modifier = Modifier.fillMaxWidth().focusRequester(focus).testTag("quick.search").semantics { contentDescription = t("Search your favorites") })
            }
            PocketMark(22.dp)
        }
        Divider()
        val rows = minOf(q.results.size, QUICK_MAX_ROWS)
        val height = if (rows == 0) 176 else rows * QUICK_ROW_HEIGHT + (rows - 1) * 2
        Box(Modifier.height(height.dp)) {
            if (q.results.isEmpty()) EmptyState(t("No match"), t("Try other words."), Icons.Outlined.Search, Modifier.offset(y = (-22).dp))
            else LazyColumn(state = list, verticalArrangement = Arrangement.spacedBy(2.dp)) {
                itemsIndexed(q.results, key = { _, it -> it.id }) { i, item -> QuickRow(item, i == q.index, { q.index = i }) { pick(item) } }
            }
        }
        Divider()
        Row(verticalAlignment = Alignment.CenterVertically) {
            Txt(t("↑ ↓ to move · Enter to copy · Esc to close"), 11.5f, color = c.muted, modifier = Modifier.weight(1f))
            Pill(t("Open FaveShare"), PillKind.TEXT, tag = "quick.openApp") { env.hideQuickPanel(); env.openMainWindow() }
        }
    }
}

@Composable
private fun QuickRow(item: FavoriteSummary, on: Boolean, hover: () -> Unit, pick: () -> Unit) {
    val c = Fave.colors
    val interaction = remember { MutableInteractionSource() }
    val hovered by interaction.collectIsHoveredAsState()
    LaunchedEffect(hovered) { if (hovered) hover() }
    Row(Modifier.fillMaxWidth().height(QUICK_ROW_HEIGHT.dp).background(if (on) c.primarySoft else Color.Transparent, RoundedCornerShape(8.dp))
        .hoverable(interaction).clickable(onClick = pick).padding(horizontal = 8.dp, vertical = 7.dp)
        .semantics { selected = on }.testTag("quick.row.${item.title}"),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Thumb(item, 34.dp)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(1.dp)) {
            Txt(item.title, 13.5f, FontWeight.Medium, maxLines = 1)
            Txt(item.subtitle, 12f, color = c.muted, maxLines = 1)
        }
        if (on) KeyCap(t("Enter")) else if (item.pinned) Ic(Icons.Filled.PushPin, c.muted, 10.dp)
    }
}

/** Where the panel opens: centred on the pointer, above it, kept inside the screen's work area (the Mac's rule). */
fun quickPanelOrigin(mouseX: Int, mouseY: Int, screenX: Int, screenY: Int, screenW: Int, screenH: Int, w: Int = 560, h: Int = 440): Pair<Int, Int> {
    var x = mouseX - w / 2
    x = x.coerceIn(screenX + 8, maxOf(screenX + 8, screenX + screenW - w - 8))
    // Windows' y grows downward: open below the pointer, or above when there is no room.
    var y = mouseY + 14
    if (y + h > screenY + screenH - 8) y = mouseY - h - 14
    y = y.coerceIn(screenY + 8, maxOf(screenY + 8, screenY + screenH - h - 8))
    return x to y
}
