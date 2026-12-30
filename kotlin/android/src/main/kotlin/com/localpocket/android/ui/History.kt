package com.localpocket.android.ui

import androidx.activity.compose.BackHandler
import androidx.compose.animation.animateColorAsState
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.*
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import com.localpocket.android.l10n.t
import com.localpocket.android.l10n.tf
import com.localpocket.android.model.AppModel
import com.localpocket.android.model.Fmt
import com.localpocket.android.model.ToastTone
import com.localpocket.core.*
import com.localpocket.shared.state.ClipPictures
import com.localpocket.shared.theme.Fave
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** History tab: captured on app open and with the Paste button. Never synced. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun HistoryScreen(model: AppModel) {
    val c = Fave.colors
    val platform = LocalPlatform.current
    val scope = rememberCoroutineScope()
    var clips by remember { mutableStateOf<List<HistoryClip>>(emptyList()) }
    var query by remember { mutableStateOf("") }
    var confirmClear by remember { mutableStateOf(false) }
    var freshId by remember { mutableStateOf<String?>(null) }
    var openWhenDownloaded by remember { mutableStateOf<String?>(null) }
    var menu by remember { mutableStateOf(false) }
    var refreshes by remember { mutableIntStateOf(0) }
    val unavailable = t("This copy is no longer available. Star clips you want to keep.")

    fun open(cl: HistoryClip) {
        val r = cl.receivedFile
        if (r != null && !r.downloaded) {
            openWhenDownloaded = cl.id
            if (!r.requested) scope.launch { runCatching { model.core.downloadClip(cl.id) } }
            return
        }
        scope.launch {
            val content = runCatching { model.core.clipContent(cl.id) }.getOrNull()
            if (content is ClipContent.File) { if (!platform.viewFile(content.path, cl.text, cl.mime)) model.show(unavailable, ToastTone.SUN) }
            else model.show(unavailable, ToastTone.SUN)
        }
    }

    // A favorite deleted or restored in Favorites (or on another device) changes the star: LibraryChanged too.
    LaunchedEffect(query, model.historyVersion, model.libraryVersion) {
        val r = runCatching { model.core.history(query) }.getOrNull() ?: return@LaunchedEffect
        val newest = r.firstOrNull()?.id
        if (newest != null && clips.isNotEmpty() && clips.first().id != newest) freshId = newest
        clips = r
        model.historySelection?.let { sel -> model.historySelection = sel.filterTo(HashSet()) { id -> r.any { it.id == id } } }
        refreshes++
        openWhenDownloaded?.let { id ->
            val cl = r.firstOrNull { it.id == id }
            if (cl?.receivedFile?.downloaded == true) { openWhenDownloaded = null; open(cl) } else if (cl?.receivedFile == null) openWhenDownloaded = null
        }
        if (freshId != null) { delay(1400); freshId = null }
    }

    LazyColumn(Modifier.fillMaxSize().background(c.bg).testTag("history.list"), contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 24.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp)) {
        item {
            Column(Modifier.statusBarsPadding(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                val selection = model.historySelection
                if (selection != null) HistorySelectionBar(model, selection, clips)
                else ScreenHeader(t("History")) {
                    Box {
                        IconButton({ menu = true }, Modifier.testTag("history.more")) { Icon(Icons.Filled.MoreHoriz, t("More"), tint = c.primary) }
                        DropdownMenu(menu, { menu = false }, containerColor = c.surface) {
                            DropdownMenuItem({ Text(t("Clear history"), color = c.danger) }, { menu = false; confirmClear = true }, Modifier.testTag("history.clear"),
                                leadingIcon = { Icon(Icons.Outlined.Delete, null, tint = c.danger) })
                        }
                    }
                }
                SearchField(query, { query = it }, t("Search history"))
                NoteBanner(Icons.Filled.Lock, t("**Only on this iPhone.** Star to keep and sync."), c.primary)
                Row(Modifier.fillMaxWidth().background(c.surface, RadiusL).border(1.dp, c.line, RadiusL).padding(14.dp),
                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    Txt(t("iPhone lets apps read the clipboard only when you ask. Tap Paste to add your latest copy."), Ty.sub, c.muted, Modifier.weight(1f))
                    PillButton(t("Paste"), {
                        val content = platform.readClipboard()
                        if (content == null) model.show(t("The clipboard is empty."), ToastTone.WARN) else scope.launch { model.recordPasted(content) }
                    }, prominent = true, icon = Icons.Filled.ContentPaste, tag = "history.paste")
                }
            }
        }
        if (clips.isEmpty()) item {
            Column(Modifier.fillMaxWidth().padding(vertical = 30.dp), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Txt(if (query.isEmpty()) t("Nothing here yet") else t("No matches"), Ty.headline)
                Txt(t("Copy something in another app, then come back or tap Paste."), Ty.sub, c.muted)
            }
        }
        items(clips, key = { it.id }) { cl ->
            SwipeRowPlain(if (cl.pinned) t("Unpin") else t("Pin"), { scope.launch { runCatching { model.core.setClipPinned(cl.id, !cl.pinned) } } },
                t("Remove"), { scope.launch { runCatching { model.core.removeClips(listOf(cl.id)) } } }) {
                val selection = model.historySelection
                HistoryRow(model, cl, cl.id == freshId, refreshes,
                    onStar = { scope.launch { model.starClip(cl) } },
                    onCopy = {
                        scope.launch {
                            when (val content = runCatching { model.core.clipContent(cl.id) }.getOrElse { model.showError(it); return@launch }) {
                                is ClipContent.Text -> platform.copyText(content.text)
                                is ClipContent.File -> platform.copyFile(content.path, cl.text, cl.mime)
                                ClipContent.Unavailable -> { model.show(unavailable, ToastTone.SUN); return@launch }
                            }
                            model.show(t("Copied. Paste it in any app."))
                        }
                    },
                    onDownload = {
                        scope.launch {
                            try {
                                model.core.downloadClip(cl.id)
                                model.show(tf("Downloading from %@…", cl.fromDevice ?: t("your other device")), ToastTone.INFO)
                                model.historyVersion++
                            } catch (e: CoreError) { model.showError(e) }
                        }
                    },
                    onOpen = if (cl.kind.isTextual) null else ({ open(cl) }),
                    selected = selection?.contains(cl.id),
                    onLongPress = { if (selection == null) model.startHistorySelection(cl.id) else model.toggleHistorySelected(cl.id) },
                    onToggle = { model.toggleHistorySelected(cl.id) })
            }
        }
    }
    if (model.historySelection != null) BackHandler { model.exitHistorySelection() }
    model.historyTeamConfirm?.let { clip ->
        // ConfirmDialog dismisses (clears the request) before onConfirm runs: remove the captured clip.
        ConfirmDialog(SaveClipsText.teamConfirmTitle, SaveClipsText.teamConfirmMessage, SaveClipsText.teamConfirmButton,
            { scope.launch { model.unfavoriteClip(clip) } }, { model.historyTeamConfirm = null })
    }
    if (confirmClear) ConfirmDialog(t("Clear history on this iPhone?"), t("Pinned items stay. Favorites are not affected."), t("Clear history"),
        { scope.launch { runCatching { model.core.clearHistory() } } }, { confirmClear = false })
}

/** The top bar in selection mode: close, "%lld selected", Share, "Save to collection" (picker). */
@Composable
fun HistorySelectionBar(model: AppModel, selection: Set<String>, clips: List<HistoryClip>) {
    val c = Fave.colors
    val platform = LocalPlatform.current
    val scope = rememberCoroutineScope()
    var picking by remember { mutableStateOf(false) }
    // Nothing to save when every selected clip is still on another device.
    val canSave = clips.any { it.id in selection && it.receivedFile?.downloaded != false }
    Row(Modifier.fillMaxWidth().padding(top = 6.dp).testTag("history.selectionBar"), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        IconButton({ model.exitHistorySelection() }, Modifier.testTag("history.selection.close")) { Icon(Icons.Filled.Close, t("Close"), tint = c.primary) }
        Txt(SaveClipsText.selected(selection.size), Ty.headline, modifier = Modifier.weight(1f).testTag("history.selection.title"))
        // Long-press one row, then Share: the single-clip share too (Android has no row menu here).
        IconButton({ scope.launch { if (shareClips(model, platform, clips.filter { it.id in selection })) model.exitHistorySelection() } },
            Modifier.testTag("history.share"), enabled = clips.any { it.id in selection && ClipSharePlan.canShare(it) }) {
            Icon(Icons.Outlined.Share, t("Share"), tint = if (clips.any { it.id in selection && ClipSharePlan.canShare(it) }) c.primary else c.muted)
        }
        Box {
            PillButton(SaveClipsText.saveToCollection, { picking = true }, prominent = true, icon = Icons.Filled.Star,
                enabled = canSave && selection.isNotEmpty(), tag = "history.saveToCollection")
            CollectionPickerMenu(model, picking, { picking = false }) { col ->
                scope.launch { model.saveClipsTo(clips.map { it.id }.filter { it in selection }, col, clips) }
            }
        }
    }
}

/**
 * The system share sheet (WeChat, WhatsApp, Gmail…) for History clips in list order
 * ([ClipSharePlan]): texts as one text, files that are on this phone under their names. The
 * user picks the app and sends there. False (with a toast) when nothing could be shared.
 */
suspend fun shareClips(model: AppModel, platform: Platform, list: List<HistoryClip>): Boolean {
    val plan = ClipSharePlan.make(list)
    ActivityLog.ui("Tapped Share (${list.size} item(s), ${plan.fileClipIds.size} file(s), ${plan.skipped.size} left out)")
    val files = plan.fileClipIds.mapNotNull { id ->
        val c = list.first { it.id == id }
        (runCatching { model.core.clipContent(id) }.getOrNull() as? ClipContent.File)?.let { SharedFile(it.path, c.text, c.mime) }
    }
    if (plan.text == null && files.isEmpty()) {
        val away = list.firstOrNull { it.receivedFile?.downloaded == false }
        if (away != null) model.show(tf("Download it first: it's still on %@.", away.fromDevice ?: t("your other device")), ToastTone.WARN)
        else model.show(t("This copy is no longer available. Star clips you want to keep."), ToastTone.SUN)
        return false
    }
    platform.shareMany(plan.text, files)
    return true
}

/**
 * "Unsorted" first, then the collections (Only me, then Team, marked with the team icon like the
 * chips). [movingItem]: the favorite being moved; the collection it is in gets a checkmark and
 * can't be picked.
 */
@Composable
fun CollectionPickerMenu(model: AppModel, open: Boolean, onDismiss: () -> Unit, movingItem: FavoriteSummary? = null, onPick: (CollectionInfo?) -> Unit) {
    val c = Fave.colors
    fun isCurrent(id: String?) = movingItem != null && movingItem.collectionId == id
    DropdownMenu(open, onDismiss, containerColor = c.surface, modifier = Modifier.testTag("history.collectionPicker")) {
        DropdownMenuItem({ Text(t("Unsorted")) }, { onDismiss(); onPick(null) }, Modifier.testTag("pick.unsorted"), enabled = !isCurrent(null),
            leadingIcon = { Box(Modifier.size(8.dp).background(c.muted, CircleShape)) },
            trailingIcon = { if (isCurrent(null)) Icon(Icons.Filled.Check, null, Modifier.size(16.dp), tint = c.primary) })
        val sorted = model.collections.filter { !it.team } + model.collections.filter { it.team }
        sorted.forEach { col ->
            DropdownMenuItem({ Text(col.name) }, { onDismiss(); onPick(col) }, Modifier.testTag("pick.${col.name}"), enabled = !isCurrent(col.id),
                leadingIcon = { Box(Modifier.size(8.dp).background(c.collectionColor(col.colorIndex), CircleShape)) },
                trailingIcon = {
                    if (isCurrent(col.id)) Icon(Icons.Filled.Check, null, Modifier.size(16.dp), tint = c.primary)
                    else if (col.team) Icon(Icons.Filled.People, t("Shared with your team"), Modifier.size(14.dp), tint = c.muted)
                })
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun HistoryRow(model: AppModel, clip: HistoryClip, fresh: Boolean, refreshes: Int, onStar: () -> Unit, onCopy: () -> Unit, onDownload: () -> Unit, onOpen: (() -> Unit)?,
               /** null = not in selection mode; else whether this row is selected. */
               selected: Boolean? = null, onLongPress: (() -> Unit)? = null, onToggle: () -> Unit = {}) {
    val c = Fave.colors
    val bg by animateColorAsState(if (selected == true || fresh) c.primarySoft else c.surface, label = "bg")
    Row(Modifier.fillMaxWidth().background(bg, RadiusL).border(1.dp, if (selected == true || fresh) c.primary.copy(alpha = 0.5f) else c.line, RadiusL)
        .padding(start = 12.dp, end = 4.dp, top = 8.dp, bottom = 8.dp).testTag("history.row.${clip.text.take(40)}"),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        val tap: (() -> Unit)? = if (selected != null) onToggle else onOpen
        Row(Modifier.weight(1f).then(if (tap != null || onLongPress != null) Modifier.combinedClickable(onLongClick = onLongPress, onClick = tap ?: {}).testTag("history.open") else Modifier),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            if (selected != null) Icon(if (selected) Icons.Filled.CheckCircle else Icons.Outlined.Circle, null,
                Modifier.size(22.dp).testTag("history.check"), tint = if (selected) c.primary else c.muted)
            ClipThumb(model, clip, refreshes)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
                    Txt(clip.text, Ty.sub.copy(fontWeight = androidx.compose.ui.text.font.FontWeight.Medium), maxLines = 2, modifier = Modifier.weight(1f, fill = false))
                    if (clip.pinned) Icon(Icons.Filled.PushPin, t("Pinned"), Modifier.size(12.dp), tint = c.muted)
                }
                Txt(historyMeta(clip), Ty.caption, if (clip.sourceMissing) c.danger else c.muted, maxLines = 1)
            }
        }
        val r = clip.receivedFile
        if (r != null && !r.downloaded) {
            if (r.requested) CircularProgressIndicator(Modifier.size(24.dp).semantics { contentDescription = t("Downloading") }, color = c.primary, strokeWidth = 2.dp)
            else IconButton(onDownload, Modifier.testTag("history.download")) { Icon(Icons.Outlined.Download, t("Download"), tint = c.primary) }
        } else {
            IconButton(onCopy, Modifier.testTag("history.copy")) { Icon(Icons.Outlined.ContentCopy, t("Copy"), tint = c.muted) }
            StarButton(clip.favorited, clip.sourceMissing, onClick = onStar)
        }
    }
}

fun historyMeta(clip: HistoryClip, now: Long = System.currentTimeMillis()): String {
    if (clip.sourceMissing) return t("Original file is missing")
    val parts = mutableListOf(Fmt.relative(clip.copiedAtMs, now))
    clip.fromDevice?.let { parts.add(tf("From %@", it)) }
    clip.sourceApp?.let { parts.add(it) }
    // Sent here on purpose ("Send to …"): kept like a local copy, no expiry line.
    if (clip.sent) clip.byteSize?.takeIf { !clip.kind.isTextual }?.let { parts.add(Fmt.bytes(it)) }
    else clip.receivedFile?.let { r -> val until = Fmt.time(r.expiresAtMs); parts.add(if (r.downloaded) tf("Here until %@", until) else tf("Download until %@", until)) }
    return parts.joinToString(" · ")
}

/** A preview for images, videos and files (sent by the copying device, or drawn from the file here), else the kind icon. */
@Composable
fun ClipThumb(model: AppModel, clip: HistoryClip, refreshes: Int = 0, size: androidx.compose.ui.unit.Dp = 48.dp) {
    val pictures = HistoryPictures.shared
    var img by remember(clip.id) { mutableStateOf(pictures.cached(clip, HistoryPictures.ROW_PX, ClipPictures.Use.ROW)) }
    // Loads again when the file arrives or goes missing, and after each refresh while there is no picture (a late preview).
    LaunchedEffect(ClipPictures.reloadKey(clip, refreshes, img != null)) {
        img = pictures.load(model.core, clip, HistoryPictures.ROW_PX, ClipPictures.Use.ROW)
    }
    Box(Modifier.size(size), Alignment.Center) {
        val i = img
        if (i != null) {
            Image(i, null, Modifier.size(size).clip(RoundedCornerShape(12.dp)).border(1.dp, Fave.colors.line, RoundedCornerShape(12.dp)).testTag("history.thumb"), contentScale = ContentScale.Crop)
            if (clip.kind == FavoriteKind.VIDEO) Icon(Icons.Filled.PlayCircle, null, Modifier.size(size * 0.42f), tint = Color.White)
        } else FaveKindTile(clip.kind, size)
    }
}

/** History pictures on Android: the preview JPEG decoded as is, image files decoded small. */
object HistoryPictures {
    const val ROW_PX = 150
    fun decodePreview(bytes: ByteArray, @Suppress("UNUSED_PARAMETER") maxPx: Int): ImageBitmap? =
        android.graphics.BitmapFactory.decodeByteArray(bytes, 0, bytes.size)?.asImageBitmap()
    fun create(): ClipPictures<ImageBitmap> = ClipPictures(::decodePreview, ::decodeSmall)
    val shared: ClipPictures<ImageBitmap> by lazy { create() }
}

/** Swipe actions without icons (History rows). */
@Composable
fun SwipeRowPlain(leading: String, onLeading: () -> Unit, trailing: String, onTrailing: () -> Unit, content: @Composable () -> Unit) {
    val c = Fave.colors
    val state = rememberSwipeToDismissBoxState(confirmValueChange = { v ->
        if (v == SwipeToDismissBoxValue.StartToEnd) onLeading() else if (v == SwipeToDismissBoxValue.EndToStart) onTrailing()
        false
    })
    SwipeToDismissBox(state, backgroundContent = {
        val start = state.dismissDirection == SwipeToDismissBoxValue.StartToEnd
        if (state.dismissDirection != SwipeToDismissBoxValue.Settled) Row(Modifier.fillMaxSize().background(if (start) c.primary else c.danger, RadiusL).padding(horizontal = 20.dp),
            horizontalArrangement = if (start) Arrangement.Start else Arrangement.End, verticalAlignment = Alignment.CenterVertically) {
            Text(if (start) leading else trailing, color = Color.White, style = Ty.subSemi)
        }
    }) { content() }
}
