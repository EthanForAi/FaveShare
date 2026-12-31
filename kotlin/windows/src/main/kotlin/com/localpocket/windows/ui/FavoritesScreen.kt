package com.localpocket.windows.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.draganddrop.dragAndDropSource
import androidx.compose.foundation.focusable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Group
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.PushPin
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
import androidx.compose.ui.input.key.*
import androidx.compose.ui.input.pointer.PointerButton
import androidx.compose.ui.input.pointer.PointerEventType
import androidx.compose.ui.input.pointer.isCtrlPressed
import androidx.compose.ui.input.pointer.isMetaPressed
import androidx.compose.ui.input.pointer.isShiftPressed
import androidx.compose.ui.input.pointer.onPointerEvent
import androidx.compose.ui.input.pointer.pointerHoverIcon
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.PointerIcon
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.localpocket.core.AssetLocalState
import com.localpocket.core.CollectionInfo
import com.localpocket.core.DeliveryState
import com.localpocket.core.FavoriteSummary
import com.localpocket.core.KindFilter
import com.localpocket.shared.components.DeliveryBadge
import com.localpocket.shared.theme.Fave
import com.localpocket.shared.theme.FaveShape
import com.localpocket.windows.AppEnv
import com.localpocket.windows.f
import com.localpocket.windows.model.Fmt
import com.localpocket.windows.model.LibraryModel
import com.localpocket.windows.platform.AppPrefs
import com.localpocket.windows.t
import kotlinx.coroutines.launch
import java.awt.datatransfer.DataFlavor
import java.awt.datatransfer.StringSelection
import java.awt.datatransfer.Transferable
import java.io.File

/** List and inspector side by side; the divider drags (300–640 dp, remembered). */
@Composable
fun InspectorSplit(env: AppEnv, main: @Composable () -> Unit, side: @Composable () -> Unit) {
    val c = Fave.colors
    var width by remember { mutableStateOf(env.prefs.get(AppPrefs.INSPECTOR_WIDTH)?.toFloatOrNull() ?: 340f) }
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val total = maxWidth.value
        val w = width.coerceIn(300f, maxOf(300f, minOf(640f, total - 440f)))
        Row(Modifier.fillMaxSize()) {
            Box(Modifier.weight(1f).fillMaxHeight()) { main() }
            Box(Modifier.width(5.dp).fillMaxHeight().pointerHoverIcon(PointerIcon(java.awt.Cursor(java.awt.Cursor.E_RESIZE_CURSOR)))
                .pointerInput(Unit) {
                    detectHorizontalDragGestures(onDragEnd = { env.prefs.set(AppPrefs.INSPECTOR_WIDTH, width.toString()) }) { _, d -> width = (width - d / density).coerceIn(300f, 640f) }
                }, contentAlignment = Alignment.Center) { VDivider() }
            Box(Modifier.width(w.dp).fillMaxHeight().background(c.surface)) { side() }
        }
    }
}


/** Favorites list (search, type chips, paged rows, multi-select) with the detail panel on the right. */
@Composable
fun FavoritesScreen(env: AppEnv) {
    val lib = env.library
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    val searchFocus = remember { FocusRequester() }
    InspectorSplit(env, main = {
        Column(Modifier.fillMaxSize()) {
            val n = lib.items.size
            val count = if (n == 1) t("1 item") else f("%lld%@ items", n, if (lib.hasMore) "+" else "")
            ScreenHeader(lib.title, count,
                accessory = {
                    val id = lib.currentCollectionId
                    val col = lib.collections.firstOrNull { it.id == id }
                    if (col != null && env.status.group.hasGroup) SharingTag(env, col)
                },
                search = { SearchField(t("Search titles, text, tags"), lib.search, lib::updateSearch, searchFocus, tag = "favorites.search") },
                trailing = {
                    Tooltip(t("Choose files to save (⌘O). You can also drop files on the window.")) {
                        Pill(t("Add files"), icon = Icons.Outlined.NoteAdd, tag = "favorites.addFiles") { scope.launch { lib.importWithPicker() } }
                    }
                    Tooltip(t("New text or link (⌘N)")) {
                        Pill(t("New"), PillKind.PRIMARY, Icons.Outlined.Add, tag = "favorites.new") { lib.showNewFavorite = true }
                    }
                })
            Row(Modifier.padding(start = 20.dp, end = 20.dp, bottom = 8.dp), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                for (k in KindFilter.entries) Chip(Fmt.filterTitle(k), lib.kindFilter == k, tag = "chip.${k.name}") { lib.setKind(k) }
            }
            FavoritesList(env)
        }
    }, side = { SidePanel(env) })
    LaunchedEffect(Unit) { }
}

@Composable
private fun SharingTag(env: AppEnv, col: CollectionInfo) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    var open by remember { mutableStateOf(false) }
    Box {
        Tooltip(if (col.team) t("Shared with your team") else t("Share with team")) {
            Row(Modifier.height(24.dp).clip(RoundedCornerShape(12.dp)).background(if (col.team) c.primarySoft else c.surface2)
                .border(1.dp, if (col.team) c.primary.copy(alpha = 0.35f) else c.line, RoundedCornerShape(12.dp))
                .clickable { open = true }.padding(horizontal = 9.dp).testTag("collection.sharing"),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                Ic(if (col.team) Icons.Filled.Group else Icons.Filled.Lock, if (col.team) c.primary else c.ink, 11.dp)
                Txt(if (col.team) t("Team") else t("Only me"), 12f, FontWeight.Medium, if (col.team) c.primary else c.ink)
                Txt("▾", 9f, color = (if (col.team) c.primary else c.ink).copy(alpha = 0.7f))
            }
        }
        FaveMaterial {
            androidx.compose.material3.DropdownMenu(open, { open = false }) {
                Column(Modifier.width(270.dp).padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                        Ic(if (col.team) Icons.Filled.Group else Icons.Filled.Lock, if (col.team) c.primary else c.muted, 13.dp)
                        Txt(if (col.team) t("Team") else t("Only me"), 13f, FontWeight.SemiBold)
                    }
                    Txt(if (col.team) t("Everyone in your team sees this collection and can add to it.") else t("Only you see this collection, on your own devices."), 12.5f, color = c.muted)
                    Pill(if (col.team) t("Make Only me…") else t("Share with team"), if (col.team) PillKind.GHOST else PillKind.PRIMARY, tag = "collection.sharing.toggle") {
                        open = false; scope.launch { env.library.toggleTeam(col) }
                    }
                }
            }
        }
    }
}

/** Row status only when it is not the normal one (the Mac rule). */
fun showsBadge(item: FavoriteSummary, showOnlyHere: Boolean): Boolean {
    if (item.localState == AssetLocalState.REMOTE || item.localState == AssetLocalState.DOWNLOADING) return true
    return when (item.delivery) {
        DeliveryState.SYNCED -> false
        DeliveryState.ONLY_HERE -> showOnlyHere
        else -> true
    }
}

/** Selection rules for clicks: plain = only this; Ctrl = toggle; Shift = range from the anchor. */
fun clickSelection(current: Set<String>, ids: List<String>, clicked: String, ctrl: Boolean, shift: Boolean, anchor: String?): Set<String> {
    if (shift && anchor != null) {
        val a = ids.indexOf(anchor); val b = ids.indexOf(clicked)
        if (a >= 0 && b >= 0) return ids.subList(minOf(a, b), maxOf(a, b) + 1).toSet()
    }
    if (ctrl) return if (clicked in current) current - clicked else current + clicked
    return setOf(clicked)
}

/** Double-click: a second press on the same row within 500 ms. */
class DoubleClick {
    private var lastId: String? = null
    private var lastAt = 0L
    fun press(id: String, now: Long = System.currentTimeMillis()): Boolean {
        val double = id == lastId && now - lastAt <= 500
        lastId = if (double) null else id
        lastAt = now
        return double
    }
}

/** What a drag out of FaveShare carries: the file under its original name, or the text. */
fun dragTransferable(text: String?, path: String?): Transferable? {
    if (path != null && File(path).exists()) {
        val files = listOf(File(path))
        return object : Transferable {
            override fun getTransferDataFlavors() = arrayOf(DataFlavor.javaFileListFlavor)
            override fun isDataFlavorSupported(f: DataFlavor) = f == DataFlavor.javaFileListFlavor
            override fun getTransferData(f: DataFlavor): Any = files
        }
    }
    return text?.let { StringSelection(it) }
}

/**
 * What dragging a favorite out offers (a list row, the detail preview — the Mac's dragProvider):
 * its text, or its file once it is on this PC ([localPath]: the list's prefetched path by default).
 * Null (no drag) for a file that isn't here yet.
 */
fun favoriteDragTransferable(lib: LibraryModel, item: FavoriteSummary, localPath: String? = lib.cachedFilePath(item.id)): Transferable? =
    dragTransferable(if (item.kind.isTextual) (lib.detail?.takeIf { it.id == item.id }?.body ?: item.subtitle) else null,
        if (!item.kind.isTextual) localPath else null)

/** A drag-and-drop source's data for [tr] (copy only); null starts no drag. */
@OptIn(ExperimentalComposeUiApi::class)
fun dragData(tr: Transferable?): DragAndDropTransferData? =
    tr?.let { DragAndDropTransferData(DragAndDropTransferable(it), supportedActions = listOf(DragAndDropTransferAction.Copy)) }

@OptIn(ExperimentalComposeUiApi::class, ExperimentalFoundationApi::class)
@Composable
private fun FavoritesList(env: AppEnv) {
    val lib = env.library
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    val listFocus = remember { FocusRequester() }
    var anchor by remember { mutableStateOf<String?>(null) }
    val doubleClick = remember { DoubleClick() }
    if (lib.items.isEmpty()) {
        if (lib.search.isEmpty() && lib.kindFilter == KindFilter.ALL) EmptyState(t("Nothing here yet"), t("Star something in History, drop a file here, or make a new favorite."), Icons.Outlined.Inbox)
        else EmptyState(t("No matches"), t("Try other words, or another type filter."), Icons.Outlined.Search)
        return
    }
    val named = if (lib.currentCollectionId == null) lib.collections.associateBy { it.id } else emptyMap()
    val showOnlyHere = env.status.otherDevices.isNotEmpty()
    val state = rememberLazyListState()
    val ids = lib.items.map { it.id }
    LazyColumn(
        Modifier.fillMaxSize().focusRequester(listFocus).focusable().testTag("favorites.list")
            .onPreviewKeyEvent { e ->
                if (e.type != KeyEventType.KeyDown) return@onPreviewKeyEvent false
                val sel = lib.selection.toList()
                when {
                    e.key == Key.Delete || e.key == Key.Backspace -> { lib.requestDelete(sel); true }
                    e.key == Key.Enter -> { scope.launch { lib.copy(sel) }; true }
                    (e.isCtrlPressed && e.key == Key.C) || (e.isCtrlPressed && e.isShiftPressed && e.key == Key.C) -> { scope.launch { lib.copy(sel) }; true }
                    e.isCtrlPressed && e.key == Key.A -> { lib.selectItems(ids.toSet()); true }
                    e.key == Key.DirectionDown || e.key == Key.DirectionUp -> {
                        val cur = ids.indexOf(sel.lastOrNull() ?: anchor)
                        val next = (if (e.key == Key.DirectionDown) cur + 1 else cur - 1).coerceIn(0, ids.size - 1)
                        lib.selectItems(setOf(ids[next])); anchor = ids[next]
                        scope.launch { state.animateScrollToItem(next) }
                        true
                    }
                    else -> false
                }
            },
        state = state,
        contentPadding = PaddingValues(horizontal = 12.dp, vertical = 2.dp),
    ) {
        itemsIndexed(lib.items, key = { _, it -> it.id }) { i, item ->
            val selected = item.id in lib.selection
            LaunchedEffect(item.id) {
                lib.prefetchFile(item)
                if (i == lib.items.size - 1) lib.loadMore()
            }
            ContextMenu({ FavoriteMenu(env, if (item.id in lib.selection) lib.selection.toList() else listOf(item.id)) }, onOpen = {
                if (item.id !in lib.selection) lib.selectItems(setOf(item.id))
            }) {
                Box(
                    Modifier.fillMaxWidth().heightIn(min = 54.dp).clip(RoundedCornerShape(8.dp))
                        .background(if (selected) c.primary.copy(alpha = 0.12f) else if (item.id in lib.freshIds) c.primary.copy(alpha = 0.08f) else Color.Transparent)
                        .onPointerEvent(PointerEventType.Press) { ev ->
                            if (ev.button == PointerButton.Primary || ev.button == null) {
                                val m = ev.keyboardModifiers
                                if (doubleClick.press(item.id)) { scope.launch { lib.copy(listOf(item.id)) }; return@onPointerEvent }
                                lib.selectItems(clickSelection(lib.selection, ids, item.id, m.isCtrlPressed || m.isMetaPressed, m.isShiftPressed, anchor))
                                if (!m.isShiftPressed) anchor = item.id
                                runCatching { listFocus.requestFocus() }
                            }
                        }
                        .dragAndDropSource { _ -> dragData(favoriteDragTransferable(lib, item)) }
                        .semantics { this.selected = selected; contentDescription = item.title }
                        .testTag("row.${item.title}"),
                ) {
                    FavoriteRow(item, lib.transfers[item.id], item.collectionId?.let { named[it] }, showOnlyHere)
                }
            }
            if (i < lib.items.size - 1) Divider(Modifier.padding(start = 64.dp))
        }
    }
}

/** Thumbnail when the core has one, otherwise the type tile. */
@Composable
fun Thumb(item: FavoriteSummary, size: androidx.compose.ui.unit.Dp = 40.dp) {
    val shape = RoundedCornerShape(size * 0.24f)
    val c = Fave.colors
    val media = item.kind == com.localpocket.core.FavoriteKind.IMAGE || item.kind == com.localpocket.core.FavoriteKind.VIDEO
    PathImage(item.thumbnailPath, 160,
        if (media) Modifier.size(size).clip(shape) else Modifier.size(size).clip(shape).background(c.surface2).border(1.dp, c.line, shape).padding(3.dp),
        crop = media) { Tile(item.kind, size) }
}

@Composable
fun FavoriteRow(item: FavoriteSummary, progress: Double?, collection: CollectionInfo?, showOnlyHere: Boolean) {
    val c = Fave.colors
    Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 7.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Thumb(item)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Txt(item.title, 13.5f, FontWeight.Medium, maxLines = 1, modifier = Modifier.weight(1f, fill = false))
                if (item.pinned) Ic(Icons.Filled.PushPin, c.muted, 10.dp, t("Pinned"))
            }
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                if (collection != null) {
                    CollectionDot(c.collectionColor(collection.colorIndex), 7.dp)
                    Txt(collection.name, 12f, color = c.muted, maxLines = 1)
                    if (collection.team) Ic(Icons.Filled.Group, c.muted, 10.dp, t("Shared with your team"))
                    Txt("·", 12f, color = c.muted)
                }
                Txt(Fmt.rowDetail(item), 12f, color = c.muted, maxLines = 1)
            }
        }
        if (progress != null) {
            CircularProgressIndicator(progress = { progress.toFloat() }, modifier = Modifier.size(16.dp).semantics { contentDescription = f("Receiving, %lld percent", (progress * 100).toInt()) }, color = c.primary, strokeWidth = 2.dp)
        } else {
            if (showsBadge(item, showOnlyHere)) DeliveryBadge(item.delivery, item.localState, item.byteSize)
            Txt(Fmt.rowDate(item.updatedAtMs), 11.5f, color = c.muted, maxLines = 1)
        }
    }
}

/** Context menu for one or more favorites. */
fun FavoriteMenu(env: AppEnv, ids: List<String>): List<MenuEntry> {
    val lib = env.library
    val scope = env.scope
    val one = ids.singleOrNull()?.let { id -> lib.items.firstOrNull { it.id == id } }
    return buildList {
        add(MenuEntry.Item(if (ids.size > 1) f("Copy %lld Items", ids.size) else t("Copy")) { scope.launch { lib.copy(ids) } })
        if (one != null) {
            add(MenuEntry.Item(if (one.pinned) t("Unpin") else t("Pin to Top")) { scope.launch { lib.togglePin(one.id) } })
            add(MenuEntry.Item(t("Save as…")) { scope.launch { lib.saveAs(one.id) } })
            if (!one.kind.isTextual && one.localState == AssetLocalState.LOCAL) add(MenuEntry.Item(t("Show in File Explorer")) { scope.launch { lib.showInFolder(one.id) } })
        }
        add(MenuEntry.Sub(t("Move to"), buildList {
            add(MenuEntry.Item(t("Unsorted")) { scope.launch { lib.move(ids, null) } })
            add(MenuEntry.Separator)
            for (col in lib.collections) add(MenuEntry.Item(collectionPickName(col)) { scope.launch { lib.move(ids, col.id) } })
        }))
        add(MenuEntry.Separator)
        add(MenuEntry.Item(t("Delete…"), destructive = true) { lib.requestDelete(ids) })
    }
}

@Composable
private fun SidePanel(env: AppEnv) {
    val lib = env.library
    val d = lib.detail
    when {
        lib.selection.size > 1 -> BulkPanel(env, lib.selection.toList())
        d != null -> key(d.id) { DetailPanel(env, d) }
        lib.items.isNotEmpty() -> EmptyState(t("Pick a favorite"), t("Select a favorite to see it here."), Icons.Outlined.TouchApp, Modifier.fillMaxHeight())
        else -> {}
    }
}

@Composable
private fun BulkPanel(env: AppEnv, ids: List<String>) {
    val lib = env.library
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    Column(Modifier.fillMaxSize().padding(16.dp).testTag("bulkPanel"), verticalArrangement = Arrangement.spacedBy(14.dp)) {
        Box(Modifier.fillMaxWidth().padding(vertical = 18.dp), contentAlignment = Alignment.Center) {
            ids.take(3).forEachIndexed { i, id ->
                val kind = lib.items.firstOrNull { it.id == id }?.kind ?: com.localpocket.core.FavoriteKind.TEXT
                Box(Modifier.offset(x = ((i - 1) * 18).dp, y = ((i - 1) * -4).dp)) { Tile(kind, 52.dp) }
            }
        }
        Txt(f("%lld favorites selected", ids.size), 17f, FontWeight.SemiBold)
        Txt(t("Move, share or delete them together."), 13f, color = c.muted)
        Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Pill(t("Copy"), PillKind.PRIMARY, Icons.Outlined.ContentCopy, tag = "bulk.copy") { scope.launch { lib.copy(ids) } }
            Pill(t("Delete"), icon = Icons.Outlined.Delete, tint = c.danger, tag = "bulk.delete") { lib.requestDelete(ids) }
        }
        Card(t("Move to")) {
            MenuButton(t("Choose a collection"), buildList {
                add(MenuEntry.Item(t("Unsorted")) { scope.launch { lib.move(ids, null) } })
                add(MenuEntry.Separator)
                for (col in lib.collections) add(MenuEntry.Item(collectionPickName(col)) { scope.launch { lib.move(ids, col.id) } })
            }, tag = "bulk.move", plain = true)
        }
    }
}

/** A collection in a "Move to" or "Save to collection" picker: Team ones marked "Name · Team". */
fun collectionPickName(col: com.localpocket.core.CollectionInfo): String = if (col.team) col.name + " · " + t("Team") else col.name

/** New text or link (Ctrl+Enter saves). */
@Composable
fun NewFavoriteSheet(env: AppEnv) {
    val lib = env.library
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    var title by remember { mutableStateOf("") }
    var text by remember { mutableStateOf("") }
    var collectionId by remember { mutableStateOf(lib.currentCollectionId) }
    var error by remember { mutableStateOf<String?>(null) }
    var saving by remember { mutableStateOf(false) }
    val titleFocus = remember { FocusRequester() }
    fun save() {
        if (text.isBlank()) { error = t("Add some text or a link first."); return }
        saving = true
        scope.launch {
            val id = lib.createText(title, text, collectionId)
            saving = false
            if (id != null) lib.showNewFavorite = false
        }
    }
    Sheet({ lib.showNewFavorite = false }, 560, tag = "newFavorite") {
        Column(Modifier.weight(1f, fill = false).onPreviewKeyEvent { e -> if (e.type == KeyEventType.KeyDown && e.isCtrlPressed && e.key == Key.Enter) { save(); true } else false },
            verticalArrangement = Arrangement.spacedBy(14.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                PocketMark(28.dp); Txt(t("New favorite"), 17f, FontWeight.SemiBold)
            }
            Column(verticalArrangement = Arrangement.spacedBy(5.dp)) {
                Txt(t("Title"), 13f, FontWeight.SemiBold)
                Field(title, { title = it }, t("Reply: refund policy"), Modifier.fillMaxWidth(), tag = "newFavorite.title", focus = titleFocus)
            }
            // Gives way first when the window is low.
            Column(Modifier.weight(1f, fill = false), verticalArrangement = Arrangement.spacedBy(5.dp)) {
                Txt(t("Text or link"), 13f, FontWeight.SemiBold)
                Field(text, { text = it; error = null }, t("Write or paste what you reuse"), Modifier.fillMaxWidth().weight(1f, fill = false).height(240.dp), singleLine = false, tag = "newFavorite.body", size = 14f)
            }
            Column(verticalArrangement = Arrangement.spacedBy(5.dp)) {
                Txt(t("Collection"), 13f, FontWeight.SemiBold)
                MenuButton(lib.collectionName(collectionId), buildList {
                    add(MenuEntry.Item(t("Unsorted")) { collectionId = null })
                    add(MenuEntry.Separator)
                    for (col in lib.collections) add(MenuEntry.Item(col.name) { collectionId = col.id })
                }, tag = "newFavorite.collection")
            }
            error?.let { Txt(it, 13f, FontWeight.SemiBold, c.danger) }
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                val tt = text.trim()
                val hint = when {
                    tt.isEmpty() -> t("⌘↩ to save")
                    com.localpocket.windows.platform.ClipboardRules.isLink(tt) -> t("Saved as a link")
                    com.localpocket.windows.platform.ClipboardRules.looksLikeCode(text) -> t("Saved as code")
                    else -> t("Saved as text")
                }
                Txt(hint, 12f, color = c.muted, modifier = Modifier.weight(1f))
                Pill(t("Cancel")) { lib.showNewFavorite = false }
                Pill(t("Save to Favorites"), PillKind.PRIMARY, enabled = !saving, tag = "newFavorite.save") { save() }
            }
        }
    }
    LaunchedEffect(Unit) { runCatching { titleFocus.requestFocus() } }
}

/** Recently deleted (30 days): restore, delete now, empty. */
@Composable
fun TrashScreen(env: AppEnv) {
    val lib = env.library
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    var selection by remember { mutableStateOf(setOf<String>()) }
    LaunchedEffect(Unit) { lib.refreshCounts() }
    Column(Modifier.fillMaxSize().onPreviewKeyEvent { e -> if (e.type == KeyEventType.KeyDown && e.key == Key.Delete && selection.isNotEmpty()) { lib.requestPurge(selection.toList()); true } else false }) {
        val n = lib.trash.size
        ScreenHeader(t("Recently deleted"), if (n == 1) t("1 item") else f("%lld items", n), trailing = {
            Pill(t("Empty"), icon = Icons.Outlined.DeleteForever, enabled = n > 0, tag = "trash.empty") { lib.requestPurge(lib.trash.map { it.id }) }
        })
        if (n == 0) { EmptyState(t("Nothing deleted"), t("Deleted favorites wait here for 30 days on all your devices."), Icons.Outlined.Delete); return@Column }
        NoteBanner(Icons.Outlined.History, c.sky, t("Deleted favorites wait here for 30 days on all your devices, then they are removed for good."), Modifier.padding(start = 20.dp, end = 20.dp, bottom = 8.dp))
        LazyColumn(Modifier.fillMaxSize().testTag("trash.list"), contentPadding = PaddingValues(horizontal = 12.dp)) {
            itemsIndexed(lib.trash, key = { _, it -> it.id }) { _, item ->
                ContextMenu({ listOf(
                    MenuEntry.Item(t("Restore")) { scope.launch { lib.restore((selection + item.id).toList()) } },
                    MenuEntry.Item(t("Delete Now…"), destructive = true) { lib.requestPurge((selection + item.id).toList()) },
                ) }) {
                    Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(8.dp)).background(if (item.id in selection) c.primary.copy(alpha = 0.12f) else Color.Transparent)
                        .clickable { selection = setOf(item.id) }.padding(horizontal = 8.dp, vertical = 8.dp).testTag("trash.${item.title}"),
                        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        Tile(item.kind, 40.dp)
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Txt(item.title, 13.5f, FontWeight.Medium, maxLines = 1)
                            Txt(if (item.daysLeft == 1) t("1 day left") else f("%lld days left", item.daysLeft), 12f, color = if (item.daysLeft <= 3) c.tang else c.muted)
                        }
                        Pill(t("Restore"), tag = "trash.restore.${item.title}") { scope.launch { lib.restore(listOf(item.id)) } }
                        Pill(t("Delete now"), PillKind.TEXT, tint = c.danger, tag = "trash.delete.${item.title}") { lib.requestPurge(listOf(item.id)) }
                    }
                }
            }
        }
    }
}
