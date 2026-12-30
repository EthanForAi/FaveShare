package com.localpocket.android.ui

import androidx.activity.compose.BackHandler
import androidx.compose.animation.animateColorAsState
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.*
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import com.localpocket.android.l10n.t
import com.localpocket.android.l10n.tf
import com.localpocket.android.model.AppModel
import com.localpocket.core.*
import com.localpocket.shared.components.DeliveryBadge
import com.localpocket.shared.components.StatusPill
import com.localpocket.shared.state.PeerWording
import com.localpocket.shared.theme.Fave
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** Which collection chip is selected. */
sealed interface Scope {
    data object All : Scope
    data object Unsorted : Scope
    data class Coll(val id: String) : Scope
}

private val Scope.collectionId: String? get() = (this as? Scope.Coll)?.id

/** Favorites tab with its detail stack. */
@Composable
fun FavoritesTab(model: AppModel) {
    val top = model.favoritesPath.lastOrNull()
    if (top != null) {
        BackHandler { model.favoritesPath.removeAt(model.favoritesPath.lastIndex) }
        FavoriteDetailScreen(model, top) { if (model.favoritesPath.lastOrNull() == top) model.favoritesPath.removeAt(model.favoritesPath.lastIndex) }
    } else FavoritesScreen(model)
}

/** Large title, sync pill, search, collection chips, rows, pull to sync, + button. */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
fun FavoritesScreen(model: AppModel) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    var query by rememberSaveable { mutableStateOf("") }
    var sel by remember { mutableStateOf<Scope>(Scope.All) }
    var kind by remember { mutableStateOf(KindFilter.ALL) }
    var items by remember { mutableStateOf<List<FavoriteSummary>>(emptyList()) }
    var loaded by remember { mutableStateOf(false) }
    var pendingDelete by remember { mutableStateOf<FavoriteSummary?>(null) }
    val platform = LocalPlatform.current
    /** The row whose long-press menu (Share, Move to) is open. */
    var rowMenu by remember { mutableStateOf<String?>(null) }
    /** The row whose "Move to" picker is open. */
    var moving by remember { mutableStateOf<String?>(null) }
    /** A favorite whose file is not here yet, shared from its row: explain and offer Download. */
    var blockedShare by remember { mutableStateOf<FavoriteDetail?>(null) }
    var unsharing by remember { mutableStateOf<CollectionInfo?>(null) }
    var naming by remember { mutableStateOf(false) }
    var menuFor by remember { mutableStateOf<CollectionInfo?>(null) }
    var refreshing by remember { mutableStateOf(false) }

    LaunchedEffect(query, sel, kind, model.libraryVersion) {
        if (query.isNotEmpty()) delay(150)
        runCatching { model.core.favorites(FavoriteQuery(query, sel.collectionId, kind, unsortedOnly = sel == Scope.Unsorted)) }.onSuccess { items = it }
        loaded = true
    }
    LaunchedEffect(model.collections) {
        val id = sel.collectionId
        if (id != null && model.collections.none { it.id == id }) sel = Scope.All
    }
    fun select(s: Scope) { sel = if (sel == s && s != Scope.All) Scope.All else s }

    Box(Modifier.fillMaxSize().background(c.bg)) {
        PullToRefreshBox(refreshing, { scope.launch { refreshing = true; model.syncNow(); refreshing = false } }) {
            LazyColumn(Modifier.fillMaxSize().testTag("favorites.list"), contentPadding = PaddingValues(bottom = 90.dp)) {
                item {
                    Column(Modifier.statusBarsPadding().padding(horizontal = 16.dp).padding(bottom = 6.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                        ScreenHeader(t("Favorites")) { SyncPill(model); KindMenu(kind) { kind = it } }
                        SearchField(query, { query = it })
                    }
                }
                item {
                    val rowState = rememberLazyListState()
                    LazyRow(state = rowState, contentPadding = PaddingValues(horizontal = 16.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        item { Chip(t("All"), sel == Scope.All, count = model.counts?.all, modifier = Modifier.testTag("chip.all")) { select(Scope.All) } }
                        items(model.collections, key = { it.id }) { col ->
                            Box {
                                Chip(col.name, sel == Scope.Coll(col.id), c.collectionColor(col.colorIndex), model.counts?.byCollection?.get(col.id) ?: col.count, col.team,
                                    Modifier.testTag("chip.${col.name}"), onLongClick = { if (model.groupState?.hasGroup == true) menuFor = col }) { select(Scope.Coll(col.id)) }
                                DropdownMenu(menuFor?.id == col.id, { menuFor = null }, containerColor = c.surface) {
                                    if (col.team) DropdownMenuItem({ Text(t("Make Only me…"), color = c.danger) }, { menuFor = null; unsharing = col }, leadingIcon = { Icon(Icons.Filled.Lock, null, tint = c.danger) })
                                    else DropdownMenuItem({ Text(t("Share with team")) }, { menuFor = null; scope.launch { model.setCollectionTeam(col, true) } }, leadingIcon = { Icon(Icons.Filled.People, null) })
                                }
                            }
                        }
                        if ((model.counts?.unsorted ?: 0) > 0 || sel == Scope.Unsorted) item {
                            Chip(t("Unsorted"), sel == Scope.Unsorted, c.muted, model.counts?.unsorted, modifier = Modifier.testTag("chip.unsorted")) { select(Scope.Unsorted) }
                        }
                        item {
                            Box(Modifier.padding(vertical = 4.dp).size(40.dp, 36.dp).border(1.5.dp, c.primary.copy(alpha = 0.35f), CircleShape)
                                .combinedClickable { naming = true }.testTag("chip.newCollection").semantics { contentDescription = t("New collection") }, Alignment.Center) {
                                Icon(Icons.Filled.Add, null, tint = c.primary)
                            }
                        }
                    }
                    LaunchedEffect(sel) {
                        val id = sel.collectionId ?: return@LaunchedEffect
                        val i = model.collections.indexOfFirst { it.id == id }
                        if (i >= 0) rowState.animateScrollToItem(i + 1)
                    }
                }
                if (items.isEmpty() && loaded) item { EmptyFavorites(query) }
                items(items, key = { it.id }) { f ->
                    SwipeRow(
                        leading = if (f.pinned) t("Unpin") else t("Pin"), leadingIcon = if (f.pinned) Icons.Outlined.PushPin else Icons.Filled.PushPin, leadingColor = c.primary,
                        onLeading = { scope.launch { model.setPinned(f.id, !f.pinned) } },
                        trailing = t("Delete"), trailingIcon = Icons.Filled.Delete, trailingColor = c.danger, onTrailing = { pendingDelete = f },
                    ) {
                        Box {
                            FavoriteRow(f, model.transfers[f.id], f.id in model.arrived,
                                Modifier.combinedClickable(onLongClick = { rowMenu = f.id }) { model.favoritesPath.add(f.id) }.testTag("favorite.row.${f.title}"))
                            DropdownMenu(rowMenu == f.id, { rowMenu = null }, containerColor = c.surface) {
                                DropdownMenuItem({ Text(t("Share")) }, {
                                    rowMenu = null
                                    scope.launch { shareFavorite(model, platform, f.id)?.let { blockedShare = it } }
                                }, Modifier.testTag("favorite.share"), leadingIcon = { Icon(Icons.Outlined.Share, null) })
                                // Left out when there is nowhere else to go (unsorted, no collections).
                                if (f.collectionId != null || model.collections.isNotEmpty())
                                    DropdownMenuItem({ Text(t("Move to")) }, { rowMenu = null; moving = f.id },
                                        Modifier.testTag("favorite.moveTo"), leadingIcon = { Icon(Icons.Outlined.Folder, null) })
                            }
                            CollectionPickerMenu(model, moving == f.id, { moving = null }, movingItem = f) { col ->
                                scope.launch { model.moveFavorite(f.id, col) }
                            }
                        }
                    }
                }
            }
        }
        AddButton(Modifier.align(Alignment.BottomEnd)) { if (model.requirePaid()) model.showAddSheet = true }
    }

    if (model.showAddSheet) AddSheet(model, sel.collectionId) { model.showAddSheet = false }
    blockedShare?.let { d -> BlockedShareSheet(model, d) { blockedShare = null } }
    pendingDelete?.let { LogScreen("Delete confirm sheet") }
    pendingDelete?.let { f -> DeleteConfirmSheet(f.title, model.groupState?.members.orEmpty(), { scope.launch { model.delete(f.id) } }) { pendingDelete = null } }
    if (naming) PromptDialog(t("New collection"), t("It starts as Only me. Press and hold it to share it with your team."), "", t("Create"),
        { name -> scope.launch { model.createCollection(name)?.let { sel = Scope.Coll(it) } } }, { naming = false }, "collection.newName")
    unsharing?.let { col ->
        ConfirmDialog(tf("Stop sharing “%@” with your team?", col.name),
            t("Teammates' devices remove it and its favorites, including ones they added. Copies they already saved elsewhere can't be taken back."),
            t("Make Only me"), { scope.launch { model.setCollectionTeam(col, false) } }, { unsharing = null })
    }
}

@Composable
private fun EmptyFavorites(query: String) {
    val c = Fave.colors
    Column(Modifier.fillMaxWidth().padding(vertical = 40.dp, horizontal = 16.dp), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Box(Modifier.size(60.dp).background(c.surface, RadiusL).border(1.dp, c.line, RadiusL), Alignment.Center) {
            Icon(if (query.isEmpty()) Icons.Outlined.Collections else Icons.Outlined.Search, null, tint = c.muted)
        }
        Spacer(Modifier.height(8.dp))
        Txt(if (query.isEmpty()) t("No favorites here") else tf("Nothing matches “%@”", query), Ty.headline)
        Txt(if (query.isEmpty()) t("Tap + to add one.") else t("Try another word, or search all collections."), Ty.sub, c.muted)
    }
}

@Composable
private fun KindMenu(kind: KindFilter, onPick: (KindFilter) -> Unit) {
    var open by remember { mutableStateOf(false) }
    val c = Fave.colors
    Box {
        IconButton({ open = true }, Modifier.testTag("favorites.kind")) {
            Icon(if (kind == KindFilter.ALL) Icons.Outlined.FilterList else Icons.Filled.FilterAlt, t("Filter by type"), tint = if (kind == KindFilter.ALL) c.muted else c.primary)
        }
        DropdownMenu(open, { open = false }, containerColor = c.surface) {
            listOf(KindFilter.ALL to "All types", KindFilter.TEXT to "Text", KindFilter.LINKS to "Links", KindFilter.IMAGES to "Images", KindFilter.FILES to "Files and videos").forEach { (k, label) ->
                DropdownMenuItem({ Text(t(label)) }, { open = false; onPick(k) }, trailingIcon = { if (k == kind) Icon(Icons.Filled.Check, null, tint = c.primary) })
            }
        }
    }
}

/** One favorite in the list. */
@Composable
fun FavoriteRow(item: FavoriteSummary, progress: Double?, fresh: Boolean, modifier: Modifier = Modifier) {
    val c = Fave.colors
    val bg by animateColorAsState(if (fresh) c.primarySoft else c.surface, label = "bg")
    Row(Modifier.padding(horizontal = 16.dp, vertical = 3.dp).then(modifier).fillMaxWidth().background(bg, RadiusL)
        .border(1.dp, if (fresh) c.primary.copy(alpha = 0.5f) else c.line, RadiusL).padding(12.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        ItemThumb(item.kind, item.thumbnailPath)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                Txt(item.title, Ty.bodyMedium, maxLines = 1, modifier = Modifier.weight(1f, fill = false))
                if (item.pinned) Icon(Icons.Filled.PushPin, t("Pinned"), Modifier.size(12.dp), tint = c.muted)
            }
            Txt(item.subtitle, Ty.foot, c.muted, maxLines = 1)
        }
        if (progress != null) CircularProgressIndicator({ progress.toFloat() }, Modifier.size(22.dp).semantics { contentDescription = t("Downloading") }, color = c.primary, strokeWidth = 2.5.dp)
        else DeliveryBadge(item.delivery, item.localState, item.byteSize)
    }
}

/** The floating + button. */
@Composable
fun AddButton(modifier: Modifier = Modifier, onClick: () -> Unit) {
    val c = Fave.colors
    val shape = RoundedCornerShape(18.dp)
    Box(modifier.padding(end = 18.dp, bottom = 14.dp).size(56.dp).shadow(12.dp, shape).background(c.primary, shape)
        .combinedClickable(onClick = onClick).testTag("fab.add").semantics { contentDescription = t("Add to Favorites") }, Alignment.Center) {
        Icon(Icons.Filled.Add, null, Modifier.size(28.dp), tint = c.onPrimary)
    }
}

/** "Synced" / "Off Wi-Fi" pill next to the title. */
@Composable
fun SyncPill(model: AppModel) {
    val c = Fave.colors
    val allowed by model.sync.networkAllowed.collectAsState()
    val s = model.syncStatus
    val (text, tint) = when {
        !allowed -> t("Off Wi-Fi") to c.tang
        s.phase == SyncPhase.NO_GROUP -> t("Not paired") to c.muted
        s.phase == SyncPhase.PAUSED -> t("Paused") to c.muted
        s.phase == SyncPhase.OFFLINE || s.phase == SyncPhase.WAITING_FOR_WIFI -> t("Off Wi-Fi") to c.tang
        s.phase == SyncPhase.SYNCING -> t("Syncing…") to c.primary
        s.totalPeers > 0 && s.onlinePeers == 0 -> PeerWording.awayLabel(model.groupState?.members.orEmpty()) to c.muted
        else -> t("Synced") to c.mint
    }
    Box(Modifier.testTag("sync.pill").semantics { contentDescription = tf("Sync status: %@", text) }) { StatusPill(text, tint) }
}

/** Swipe actions on a row: start-to-end = leading action, end-to-start = trailing (like iOS swipe actions). */
@Composable
fun SwipeRow(
    leading: String?, leadingIcon: androidx.compose.ui.graphics.vector.ImageVector?, leadingColor: Color, onLeading: () -> Unit,
    trailing: String, trailingIcon: androidx.compose.ui.graphics.vector.ImageVector, trailingColor: Color, onTrailing: () -> Unit,
    content: @Composable () -> Unit,
) {
    val state = rememberSwipeToDismissBoxState(confirmValueChange = { v ->
        when (v) {
            SwipeToDismissBoxValue.StartToEnd -> if (leading != null) onLeading()
            SwipeToDismissBoxValue.EndToStart -> onTrailing()
            else -> {}
        }
        false
    })
    SwipeToDismissBox(state, backgroundContent = {
        val dir = state.dismissDirection
        val (label, icon, color) = if (dir == SwipeToDismissBoxValue.StartToEnd) Triple(leading, leadingIcon, leadingColor) else Triple(trailing, trailingIcon, trailingColor)
        if (dir != SwipeToDismissBoxValue.Settled && label != null) {
            Row(Modifier.fillMaxSize().padding(horizontal = 16.dp, vertical = 3.dp).background(color, RadiusL).padding(horizontal = 20.dp),
                horizontalArrangement = if (dir == SwipeToDismissBoxValue.StartToEnd) Arrangement.Start else Arrangement.End, verticalAlignment = Alignment.CenterVertically) {
                if (icon != null) Icon(icon, null, tint = Color.White)
                Spacer(Modifier.width(6.dp))
                Text(label, color = Color.White, style = Ty.subSemi)
            }
        }
    }, enableDismissFromStartToEnd = leading != null) { content() }
}

/**
 * Row menu › Share: the same share sheet as the favorite's screen (text as text, the file under
 * its name). Returns the favorite when its file is not on this phone yet (the caller explains
 * with [BlockedShareSheet]), else null.
 */
suspend fun shareFavorite(model: AppModel, platform: Platform, id: String): FavoriteDetail? {
    ActivityLog.ui("Tapped Share (row)")
    val d = runCatching { model.core.favorite(id) }.getOrElse { model.showError(it); return null }
    val s = d.summary
    if (s.kind.isTextual) { platform.shareText(d.body ?: s.title); return null }
    val p = runCatching { model.core.filePath(s.id) }.getOrNull()
    if (p == null || !java.io.File(p).isFile) return d
    platform.shareFile(p, d.filename, d.mime)
    return null
}
