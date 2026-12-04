package com.localpocket.windows.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.draganddrop.dragAndDropSource
import androidx.compose.foundation.focusable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.PauseCircle
import androidx.compose.material.icons.filled.PushPin
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.draganddrop.DragAndDropTransferAction
import androidx.compose.ui.draganddrop.DragAndDropTransferData
import androidx.compose.ui.draganddrop.DragAndDropTransferable
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.toComposeImageBitmap
import androidx.compose.ui.input.key.*
import androidx.compose.ui.input.pointer.PointerButton
import androidx.compose.ui.input.pointer.PointerEventType
import androidx.compose.ui.input.pointer.isCtrlPressed
import androidx.compose.ui.input.pointer.isShiftPressed
import androidx.compose.ui.input.pointer.onPointerEvent
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.localpocket.core.FavoriteKind
import com.localpocket.core.HistoryClip
import com.localpocket.core.KindFilter
import com.localpocket.core.SaveClipsText
import com.localpocket.shared.state.ClipPictures
import com.localpocket.shared.theme.Fave
import com.localpocket.shared.theme.FaveShape
import com.localpocket.windows.AppEnv
import com.localpocket.windows.f
import com.localpocket.windows.model.Fmt
import com.localpocket.windows.model.HistoryModel
import com.localpocket.windows.platform.AppPrefs
import com.localpocket.windows.platform.ImageScale
import com.localpocket.windows.t
import kotlinx.coroutines.launch
import java.awt.datatransfer.StringSelection

/** History (never synced): search, type chips, pinned first, star to save, the selected clip on the right. */
@Composable
fun HistoryScreen(env: AppEnv) {
    val h = env.history
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    var noteDismissed by remember { mutableStateOf(env.prefs.getBool(AppPrefs.HISTORY_NOTE_DISMISSED, false)) }
    InspectorSplit(env, main = {
        Column(Modifier.fillMaxSize()) {
            val enabled = env.settings.settings.historyEnabled
            ScreenHeader(t("History"), f("%lld copies", h.clips.size),
                search = { SearchField(t("Search History"), h.search, h::updateSearch, tag = "history.search") },
                trailing = {
                    Tooltip(if (enabled) t("Stop recording copies for now") else t("Record copies again")) {
                        Pill(if (enabled) t("Pause") else t("Resume"), icon = if (enabled) Icons.Outlined.Pause else Icons.Outlined.PlayArrow, tag = "history.pause") {
                            scope.launch { env.settings.update { it.copy(historyEnabled = !it.historyEnabled) } }
                        }
                    }
                    Pill(t("Clear"), icon = Icons.Outlined.Delete, enabled = h.clips.isNotEmpty(), tag = "history.clear") { h.confirmClear = true }
                })
            Column(Modifier.padding(start = 20.dp, end = 20.dp, bottom = 8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (!noteDismissed) {
                    val kind = env.status.peerKindName
                    val text = if (kind != null) f("**History stays on this Mac.** Star an item to keep it and send it to your %@.", kind) else t("**History stays on this Mac.** Star an item to keep it in Favorites.")
                    NoteBanner(Icons.Filled.Lock, c.primary, text) {
                        Pill(t("OK"), tag = "history.dismissNote") { noteDismissed = true; env.prefs.setBool(AppPrefs.HISTORY_NOTE_DISMISSED, true) }
                    }
                }
                if (!enabled) NoteBanner(Icons.Filled.PauseCircle, c.tang, t("**History is paused.** New copies are not recorded.")) {
                    Pill(t("Resume")) { scope.launch { env.settings.update { it.copy(historyEnabled = true) } } }
                }
            }
            Row(Modifier.padding(start = 20.dp, end = 20.dp, bottom = 8.dp), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                for (k in KindFilter.entries) Chip(Fmt.filterTitle(k), h.kindFilter == k, tag = "historyChip.${k.name}") { h.setKind(k) }
            }
            HistoryList(env)
        }
    }, side = { HistoryInfoPanel(env) })
}

@OptIn(ExperimentalComposeUiApi::class, ExperimentalFoundationApi::class)
@Composable
private fun HistoryList(env: AppEnv) {
    val h = env.history
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    val clips = h.visibleClips
    val focus = remember { FocusRequester() }
    var anchor by remember { mutableStateOf<String?>(null) }
    val doubleClick = remember { com.localpocket.windows.ui.DoubleClick() }
    if (clips.isEmpty()) {
        EmptyState(if (h.search.isEmpty()) t("History is empty") else t("No matches"), if (h.search.isEmpty()) t("Copy something in any app and it shows up here.") else t("Try other words."), Icons.Outlined.Schedule)
        return
    }
    val ids = clips.map { it.id }
    LazyColumn(Modifier.fillMaxSize().focusRequester(focus).focusable().testTag("history.list").onPreviewKeyEvent { e ->
        if (e.type != KeyEventType.KeyDown) return@onPreviewKeyEvent false
        val sel = clips.filter { it.id in h.selection }
        when {
            e.key == Key.Delete -> { scope.launch { h.remove(sel.map { it.id }) }; true }
            e.key == Key.Enter -> { sel.firstOrNull()?.let { scope.launch { h.copy(it) } }; true }
            // Ctrl+C copies the whole selection (in the search field or the side panel's text the
            // key copies the selected text: this list doesn't have the focus then).
            e.isCtrlPressed && e.key == Key.C -> { scope.launch { h.copy(sel.map { it.id }) }; true }
            e.isCtrlPressed && e.key == Key.A -> { h.selectAll(); true }
            e.key == Key.DirectionDown || e.key == Key.DirectionUp -> {
                val cur = ids.indexOf(sel.lastOrNull()?.id ?: anchor)
                val next = (if (e.key == Key.DirectionDown) cur + 1 else cur - 1).coerceIn(0, ids.size - 1)
                h.selection = setOf(ids[next]); anchor = ids[next]; true
            }
            else -> false
        }
    }, contentPadding = PaddingValues(horizontal = 12.dp)) {
        itemsIndexed(clips, key = { _, it -> it.id }) { i, clip ->
            val selected = clip.id in h.selection
            ContextMenu({ historyMenu(env, clips.filter { it.id in h.selection }.ifEmpty { listOf(clip) }) }, onOpen = { if (!selected) h.selection = setOf(clip.id) }) {
                Box(Modifier.fillMaxWidth().clip(RoundedCornerShape(8.dp))
                    .background(if (selected) c.primary.copy(alpha = 0.12f) else if (clip.id in h.freshIds) c.primary.copy(alpha = 0.08f) else Color.Transparent)
                    .onPointerEvent(PointerEventType.Press) { ev ->
                        if (ev.button == PointerButton.Secondary) return@onPointerEvent
                        if (doubleClick.press(clip.id)) { scope.launch { h.copy(clip) }; return@onPointerEvent }
                        val m = ev.keyboardModifiers
                        h.selection = clickSelection(h.selection, ids, clip.id, m.isCtrlPressed, m.isShiftPressed, anchor)
                        if (!m.isShiftPressed) anchor = clip.id
                        runCatching { focus.requestFocus() }
                    }
                    .dragAndDropSource { _ ->
                        if (!clip.kind.isTextual) null
                        else DragAndDropTransferData(DragAndDropTransferable(StringSelection(clip.text)), supportedActions = listOf(DragAndDropTransferAction.Copy))
                    }
                    .semantics { this.selected = selected }
                    .testTag("clip.${clip.text.take(40)}")) {
                    HistoryRow(env, clip, clip.id in h.justStarred)
                }
            }
            if (i < clips.size - 1) Divider(Modifier.padding(start = 64.dp))
        }
    }
}

fun historyMenu(env: AppEnv, selected: List<HistoryClip>): List<MenuEntry> {
    val h = env.history
    val scope = env.scope
    return buildList {
        val one = selected.singleOrNull()
        if (one != null) {
            add(MenuEntry.Item(t("Copy"), enabled = !one.nameOnly && !one.sourceMissing) { scope.launch { h.copy(one) } })
            if (HistoryModel.canShowInFolder(one)) add(MenuEntry.Item(t("Show in File Explorer")) { scope.launch { h.showInFolder(one) } })
            add(if (one.favorited) MenuEntry.Item(SaveClipsText.removeLabel) { scope.launch { h.star(one) } }
                else MenuEntry.Item(t("Save to Favorites"), enabled = !one.sourceMissing && HistoryModel.canSave(selected)) { scope.launch { h.star(one) } })
            add(MenuEntry.Item(if (one.pinned) t("Unpin") else t("Pin")) { scope.launch { h.togglePin(one) } })
            add(MenuEntry.Separator)
        } else add(MenuEntry.Item(f("Copy %lld Items", selected.size)) { scope.launch { h.copy(selected.map { it.id }) } })
        if (HistoryModel.canSave(selected)) add(MenuEntry.Sub(SaveClipsText.saveToCollection, saveToEntries(env, selected.map { it.id })))
        if (one == null) add(MenuEntry.Separator)
        add(MenuEntry.Item(if (selected.size > 1) f("Remove %lld Items", selected.size) else t("Remove"), destructive = true) { scope.launch { h.remove(selected.map { it.id }) } })
    }
}

/** The "Save to collection" picker: Unsorted, then Only me collections, then Team ones (marked "Team"). */
fun saveToEntries(env: AppEnv, ids: List<String>): List<MenuEntry> {
    val h = env.history
    val scope = env.scope
    val cols = env.library.collections
    return buildList {
        add(MenuEntry.Item(t("Unsorted")) { scope.launch { h.saveTo(ids, null) } })
        add(MenuEntry.Separator)
        for (col in cols.filter { !it.team }) add(MenuEntry.Item(col.name) { scope.launch { h.saveTo(ids, col) } })
        val team = cols.filter { it.team }
        if (team.isNotEmpty() && cols.any { !it.team }) add(MenuEntry.Separator)
        for (col in team) add(MenuEntry.Item(collectionPickName(col)) { scope.launch { h.saveTo(ids, col) } })
    }
}

@Composable
private fun HistoryRow(env: AppEnv, clip: HistoryClip, burst: Boolean) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 7.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        HistoryThumb(env, clip, 40.dp)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                Txt(clip.text.lines().joinToString(" "), 13.5f, FontWeight.Medium, maxLines = 1, modifier = Modifier.weight(1f, fill = false))
                if (clip.pinned) Ic(Icons.Filled.PushPin, c.muted, 10.dp, t("Pinned"))
            }
            Txt(HistoryModel.subtitle(clip), 12f, color = if (clip.sourceMissing) c.danger else c.muted, maxLines = 1)
        }
        val r = clip.receivedFile
        if (r != null && !r.downloaded) {
            if (r.requested) CircularProgressIndicator(Modifier.size(16.dp).semantics { contentDescription = t("Downloading") }, color = c.primary, strokeWidth = 2.dp)
            else Tooltip(f("Copied on %@. Downloads to this Mac and is deleted later.", clip.fromDevice ?: "")) {
                Pill(t("Download"), icon = Icons.Outlined.Download, tag = "history.download") { scope.launch { env.history.download(clip) } }
            }
        } else StarButton(clip.favorited, clip.sourceMissing, burst, tag = "star.${clip.text.take(40)}") { scope.launch { env.history.star(clip) } }
    }
}

/** A clip's picture: its stored preview, or the file itself; the type tile otherwise. */
@Composable
fun HistoryThumb(env: AppEnv, clip: HistoryClip, size: Dp, max: Int = HistoryPictures.ROW_PX) {
    val c = Fave.colors
    val pictures = HistoryPictures.shared
    var img by remember(clip.id) { mutableStateOf(pictures.cached(clip, max, ClipPictures.Use.ROW)) }
    // Loads again when the file arrives or goes missing, and after each refresh while there is no picture (a late preview).
    LaunchedEffect(ClipPictures.reloadKey(clip, env.history.refreshes, img != null), max) {
        img = pictures.load(env.core, clip, max, ClipPictures.Use.ROW)
    }
    val shape = RoundedCornerShape(size * 0.24f)
    val b = img
    if (b != null) Image(b, clip.text, Modifier.size(size).clip(shape).border(0.5.dp, c.line.copy(alpha = 0.6f), shape), contentScale = ContentScale.Crop)
    else Tile(clip.kind, size)
}

@Composable
private fun HistoryInfoPanel(env: AppEnv) {
    val h = env.history
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    val clip = h.selection.singleOrNull()?.let { id -> h.clips.firstOrNull { it.id == id } }
    if (h.selection.size > 1) { HistoryBulkPanel(env, h.visibleClips.filter { it.id in h.selection }); return }
    if (clip == null) {
        if (h.visibleClips.isNotEmpty()) Column(Modifier.fillMaxSize().padding(top = 96.dp), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Ic(Icons.Outlined.TouchApp, c.muted, 20.dp); Txt(t("Select an item to see it here."), 13f, color = c.muted)
        }
        return
    }
    Column(Modifier.fillMaxSize().testTag("historyPanel")) {
        Column(Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 14.dp, bottom = 12.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Txt(if (clip.kind.isTextual) Fmt.kindName(clip.kind) else clip.text, 15f, FontWeight.SemiBold, maxLines = 2)
                var detail = HistoryModel.subtitle(clip)
                if (clip.kind.isTextual && !clip.sourceMissing) detail += " · " + f("%lld characters", clip.text.length)
                Txt(detail, 12f, color = if (clip.sourceMissing) c.danger else c.muted)
            }
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Pill(t("Copy"), PillKind.PRIMARY, Icons.Outlined.ContentCopy, enabled = !clip.nameOnly && !clip.sourceMissing, tag = "history.panel.copy") { scope.launch { h.copy(clip) } }
                Pill(if (clip.favorited) SaveClipsText.removeLabel else t("Save to Favorites"), icon = if (clip.favorited) Icons.Filled.Star else Icons.Outlined.StarOutline,
                    enabled = clip.favorited || (!clip.sourceMissing && HistoryModel.canSave(listOf(clip))), tag = "history.panel.save") { scope.launch { h.star(clip) } }
                if (HistoryModel.canSave(listOf(clip))) MenuButton(SaveClipsText.saveToCollection, saveToEntries(env, listOf(clip.id)), tag = "history.panel.saveTo")
                if (HistoryModel.canShowInFolder(clip)) IconPill(Icons.Outlined.FolderOpen, t("Show in File Explorer"), tag = "history.panel.reveal") { scope.launch { h.showInFolder(clip) } }
            }
        }
        Divider()
        Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp)) {
            val shape = RoundedCornerShape(FaveShape.radiusL)
            if (clip.kind.isTextual) {
                SelectionContainer {
                    Box(Modifier.fillMaxWidth().background(c.surface, shape).border(1.dp, c.line, shape).padding(14.dp)) {
                        if (clip.kind == FavoriteKind.CODE) Txt(clip.text, 12.5f, family = Mono) else Txt(clip.text, 13.5f, color = if (clip.kind == FavoriteKind.LINK) c.primary else c.ink)
                    }
                }
            } else {
                var shown by remember(clip.id) { mutableStateOf(true) }
                Box(Modifier.fillMaxWidth()) {
                    HistoryBigPreview(env, clip) { shown = it }
                }
                if (!shown) Column(Modifier.fillMaxWidth().background(c.surface, shape).border(1.dp, c.line, shape).padding(vertical = 28.dp), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Tile(clip.kind, 56.dp)
                    Txt(HistoryModel.storedLine(clip), 12f, color = c.muted)
                }
            }
        }
    }
}

/** Several History items selected: copy, save to a collection, remove (the Mac's bulk panel). */
@Composable
private fun HistoryBulkPanel(env: AppEnv, selected: List<HistoryClip>) {
    val h = env.history
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    val ids = selected.map { it.id }
    Column(Modifier.fillMaxSize().padding(16.dp).testTag("history.bulkPanel"), verticalArrangement = Arrangement.spacedBy(14.dp)) {
        Box(Modifier.fillMaxWidth().heightIn(min = 70.dp), contentAlignment = Alignment.Center) {
            selected.take(3).forEachIndexed { i, clip ->
                Box(Modifier.offset(x = ((i - 1) * 18).dp, y = ((i - 1) * -4).dp)) { HistoryThumb(env, clip, 52.dp) }
            }
        }
        Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) { Txt(SaveClipsText.selected(selected.size), 15f, FontWeight.SemiBold) }
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterHorizontally)) {
            Pill(t("Copy"), PillKind.PRIMARY, Icons.Outlined.ContentCopy, tag = "history.bulk.copy") { scope.launch { h.copy(ids) } }
            Pill(t("Remove"), icon = Icons.Outlined.Delete, tint = c.danger, tag = "history.bulk.remove") { scope.launch { h.remove(ids) } }
        }
        Card(SaveClipsText.saveToCollection) {
            if (HistoryModel.canSave(selected)) MenuButton(SaveClipsText.saveToCollection, saveToEntries(env, ids), tag = "history.bulk.saveTo", plain = true)
            else Txt(SaveClipsText.saveToCollection, 13f, color = c.muted)
        }
    }
}

@Composable
private fun HistoryBigPreview(env: AppEnv, clip: HistoryClip, hasImage: (Boolean) -> Unit) {
    val c = Fave.colors
    val pictures = HistoryPictures.shared
    var img by remember(clip.id) { mutableStateOf(pictures.cached(clip, HistoryPictures.LARGE_PX, ClipPictures.Use.LARGE)) }
    LaunchedEffect(ClipPictures.reloadKey(clip, env.history.refreshes, img != null)) {
        img = pictures.load(env.core, clip, HistoryPictures.LARGE_PX, ClipPictures.Use.LARGE)
        hasImage(img != null)
    }
    img?.let { Image(it, Fmt.kindName(clip.kind), Modifier.fillMaxWidth().heightIn(max = 520.dp).clip(RoundedCornerShape(FaveShape.radiusL)).border(1.dp, c.line, RoundedCornerShape(FaveShape.radiusL)), contentScale = ContentScale.Fit) }
}

/** History pictures on Windows: preview JPEGs and image files read with ImageIO, scaled to fit. */
object HistoryPictures {
    const val ROW_PX = 160
    const val LARGE_PX = 1200
    fun decodePreview(bytes: ByteArray, maxPx: Int): ImageBitmap? =
        javax.imageio.ImageIO.read(java.io.ByteArrayInputStream(bytes))?.let { ImageScale.fit(it, maxPx).toComposeImageBitmap() }
    /** Null for formats ImageIO can't read (HEIC, WebP): the preview is used instead. */
    fun decodeFile(path: String, maxPx: Int): ImageBitmap? =
        javax.imageio.ImageIO.read(java.io.File(path))?.let { ImageScale.fit(it, maxPx).toComposeImageBitmap() }
    fun create(): ClipPictures<ImageBitmap> = ClipPictures(::decodePreview, ::decodeFile)
    val shared: ClipPictures<ImageBitmap> by lazy { create() }
}
