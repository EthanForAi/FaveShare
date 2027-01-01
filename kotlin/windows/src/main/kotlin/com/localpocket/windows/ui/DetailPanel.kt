package com.localpocket.windows.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.draganddrop.dragAndDropSource
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Group
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.PushPin
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.localpocket.core.AssetLocalState
import com.localpocket.core.ConflictChoice
import com.localpocket.core.ConflictInfo
import com.localpocket.core.ConflictVersion
import com.localpocket.core.DeliveryState
import com.localpocket.core.FavoriteDetail
import com.localpocket.core.FavoriteKind
import com.localpocket.shared.theme.Fave
import com.localpocket.shared.theme.FaveShape
import com.localpocket.windows.AppEnv
import com.localpocket.windows.f
import com.localpocket.windows.model.Fmt
import com.localpocket.windows.model.LibraryModel
import com.localpocket.windows.model.hasTextPreview
import com.localpocket.windows.t
import kotlinx.coroutines.launch
import java.net.URI

/** Right column: title, actions, preview, transfer, conflict, properties, "Where it lives". */
@OptIn(ExperimentalLayoutApi::class, ExperimentalFoundationApi::class, ExperimentalComposeUiApi::class)
@Composable
fun DetailPanel(env: AppEnv, d: FavoriteDetail) {
    val lib = env.library
    val c = Fave.colors
    val s = d.summary
    val scope = rememberCoroutineScope()
    var title by remember(d.id) { mutableStateOf(s.title) }
    var titleFocused by remember { mutableStateOf(false) }
    var notes by remember(d.id) { mutableStateOf(d.notes) }
    var notesFocused by remember { mutableStateOf(false) }
    // What the two fields were filled from: only what differs from it was typed here.
    var titleStart by remember(d.id) { mutableStateOf(d) }
    var notesStart by remember(d.id) { mutableStateOf(d.notes) }
    // Something arrived while a field had the keyboard, which does not follow then.
    var missed by remember(d.id) { mutableStateOf(false) }
    var newTag by remember(d.id) { mutableStateOf("") }
    fun syncState() {
        missed = titleFocused || notesFocused
        if (!titleFocused) { title = d.summary.title; titleStart = d }
        if (!notesFocused) { notes = d.notes; notesStart = d.notes }
    }
    LaunchedEffect(d) { syncState() }
    // Saves a typed title. Nothing typed, nothing written: the field shows what arrived meanwhile.
    fun commitTitle() {
        val start = titleStart
        val tt = title.trim()
        if (title == start.summary.title || tt == start.summary.title || tt.isEmpty()) { if (missed) syncState(); return }
        // A version kept by this save counts as not seen yet.
        val saved = start.copy(summary = start.summary.copy(title = tt), conflict = null)
        titleStart = saved
        missed = false
        scope.launch { if (!lib.rename(start, tt) && titleStart == saved) titleStart = start }
    }
    // Saves typed notes; the last ones written win. Nothing typed, nothing written.
    fun commitNotes() {
        if (notes == notesStart) { if (missed) syncState(); return }
        val start = notesStart
        val typed = notes
        notesStart = typed
        missed = false
        lib.saveNotes(d.id, typed) { if (notesStart == typed) notesStart = start }
    }
    Column(Modifier.fillMaxSize().testTag("detail")) {
        Column(Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 14.dp, bottom = 12.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                BasicTextField(title, { title = it }, textStyle = TextStyle(fontSize = 17.sp, fontWeight = FontWeight.SemiBold, color = c.ink),
                    cursorBrush = SolidColor(c.primary), maxLines = 3,
                    modifier = Modifier.weight(1f).testTag("detail.title").semantics { contentDescription = t("Title") }
                        .onFocusChanged { val left = titleFocused && !it.isFocused; titleFocused = it.isFocused; if (left) commitTitle() }
                        .onEnter(true) { commitTitle() })
                if (s.kind.hasTextPreview) ExpandTextButton(lib)
                }
                Txt(meta(d), 12f, color = c.muted)
                if (d.team) Row(Modifier.padding(top = 2.dp), horizontalArrangement = Arrangement.spacedBy(5.dp), verticalAlignment = Alignment.CenterVertically) {
                    Ic(Icons.Filled.Group, c.primary, 12.dp); Txt(t("Shared with team"), 12f, FontWeight.Medium, c.primary)
                }
            }
            Actions(env, d)
        }
        Divider()
        val expanded = lib.expandedDetail?.id == s.id
        val editing = s.kind.hasTextPreview && d.id in lib.bodyDrafts
        // The notes field goes away under the editor, and with it the moment it would have saved.
        LaunchedEffect(expanded || editing) { if (expanded || editing) { notesFocused = false; commitNotes() } }
        // The text fills the window, above this panel. One editor at a time.
        if (expanded) return@Column
        if (editing) {
            // The editor takes the whole panel; collection, tags and notes are back after it.
            BoxWithConstraints(Modifier.fillMaxSize()) {
            // In a low window the editor keeps the larger part.
            val conflictHeight = minOf(200.dp, maxHeight * 0.4f)
            Column(Modifier.fillMaxSize().padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                ConflictAboveText(env, d, maxHeight = conflictHeight)
                BodyEditor(lib, d, Modifier.weight(1f))
                Row(Modifier.align(Alignment.End), horizontalArrangement = Arrangement.spacedBy(8.dp)) { BodyEditorButtons(lib, d.id) }
            }
            }
            return@Column
        }
        BoxWithConstraints(Modifier.fillMaxSize()) {
        val textHeight = previewTextHeight(maxHeight)
        Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
            // The preview drags out like the list row (the Mac's .onDrag): the file once it is on this PC.
            // Text, code and link previews keep their text selectable instead.
            if (s.kind.isTextual) Preview(env, d, textHeight)
            else Box(Modifier.fillMaxWidth().dragAndDropSource { _ -> dragData(detailDragTransferable(lib, d)) }.testTag("detail.preview")) { Preview(env, d, textHeight) }
            val p = lib.transfers[s.id]
            val paused = lib.pausedTransfers[s.id]
            if (p != null) Card(t("Receiving the file")) {
                LinearProgressIndicator(progress = { p.toFloat() }, modifier = Modifier.fillMaxWidth(), color = c.primary, trackColor = c.line)
                Txt(f("%lld%% · checked before it's shown as ready", (p * 100).toInt()), 12f, color = c.muted)
            } else if (paused != null && s.localState != com.localpocket.core.AssetLocalState.LOCAL) Card(t("Download paused")) {
                Txt(Fmt.pauseReason(paused), 12f, color = c.muted)
            }
            d.conflict?.let { ConflictCard(env, it, d.id) }
            // Properties
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                PropRow(t("Collection")) {
                    MenuButton(lib.collectionName(s.collectionId), buildList {
                        add(MenuEntry.Item(t("Unsorted")) { scope.launch { lib.move(listOf(s.id), null) } })
                        add(MenuEntry.Separator)
                        for (col in lib.collections) add(MenuEntry.Item(col.name) { scope.launch { lib.move(listOf(s.id), col.id) } })
                    }, tag = "detail.collection")
                }
                PropRow(t("Tags")) {
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(5.dp), verticalArrangement = Arrangement.spacedBy(5.dp)) {
                            for (tag in d.tags) Row(Modifier.background(c.surface2, RoundedCornerShape(5.dp)).border(1.dp, c.line, RoundedCornerShape(5.dp)).padding(horizontal = 8.dp, vertical = 3.dp),
                                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(3.dp)) {
                                Txt(f("#%@", tag), 12f, FontWeight.Medium)
                                Box(Modifier.clickable { scope.launch { lib.setTags(d.id, d.tags - tag) } }.semantics { contentDescription = f("Remove tag %@", tag) }.testTag("tag.remove.$tag")) { Ic(Icons.Filled.Close, c.ink, 9.dp) }
                            }
                        }
                        Box {
                            if (newTag.isEmpty()) Txt(t("Add a tag"), 12.5f, color = c.muted)
                            BasicTextField(newTag, { newTag = it }, singleLine = true, textStyle = TextStyle(fontSize = 12.5.sp, color = c.ink), cursorBrush = SolidColor(c.primary),
                                modifier = Modifier.fillMaxWidth().testTag("detail.addTag").semantics { contentDescription = t("Add a tag") }.onEnter(true) {
                                    val tt = newTag.trim()
                                    if (tt.isNotEmpty()) { newTag = ""; scope.launch { lib.setTags(d.id, d.tags + tt.split(',')) } }
                                })
                        }
                    }
                }
                PropRow(t("Size")) { Txt(Fmt.size(d), 13f) }
                val name = d.filename
                if (name != null && name != s.title) PropRow(t("File")) { SelectionContainer { Txt(name, 13f, maxLines = 2) } }
                PropRow(t("Notes")) {
                    Box {
                        if (notes.isEmpty()) Txt(t("Add a note"), 13f, color = c.muted)
                        BasicTextField(notes, { notes = it }, textStyle = TextStyle(fontSize = 13.sp, color = c.ink), cursorBrush = SolidColor(c.primary), maxLines = 6,
                            modifier = Modifier.fillMaxWidth().testTag("detail.notes").semantics { contentDescription = t("Notes") }
                                .onFocusChanged { val left = notesFocused && !it.isFocused; notesFocused = it.isFocused; if (left) commitNotes() })
                    }
                }
            }
            Card(t("Where it lives")) {
                for (dl in d.deliveries) Row(Modifier.fillMaxWidth().semantics(mergeDescendants = true) {}, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    Box(Modifier.width(18.dp)) { Ic(dl.deviceKind.icon(), c.muted, 16.dp) }
                    Txt(dl.deviceName, 13f, FontWeight.Medium, maxLines = 1, modifier = Modifier.weight(1f))
                    val tint = if (dl.ok) c.mint else if (s.delivery == DeliveryState.CONFLICT) c.coral else c.tang
                    Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
                        if (dl.ok) Ic(Icons.Filled.CheckCircle, tint, 11.dp)
                        Txt(Fmt.deliveryLine(dl), 12f, FontWeight.Medium, tint, maxLines = 1)
                    }
                }
            }
        }
        }
    }
}

/** What dragging the detail preview offers: the favorite's file, only once it is downloaded here. */
fun detailDragTransferable(lib: LibraryModel, d: FavoriteDetail): java.awt.datatransfer.Transferable? {
    val s = d.summary
    val local = if (s.localState == AssetLocalState.LOCAL) lib.cachedFilePath(s.id) ?: d.filePath else null
    return favoriteDragTransferable(lib, s, local)
}

@Composable
private fun PropRow(label: String, content: @Composable () -> Unit) {
    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Box(Modifier.width(74.dp).padding(top = 4.dp)) { Txt(label, 13f, color = Fave.colors.muted) }
        Box(Modifier.weight(1f)) { content() }
    }
}

fun meta(d: FavoriteDetail): String {
    val parts = mutableListOf(Fmt.kindName(d.summary.kind))
    d.info?.let { parts.add(it) }
    val who = d.addedBy
    parts.add(if (who != null) f("added %@ by %@", Fmt.day(d.createdAtMs), who) else f("added %@ on %@", Fmt.day(d.createdAtMs), d.originDeviceName))
    return parts.joinToString(" · ")
}

@Composable
private fun Actions(env: AppEnv, d: FavoriteDetail) {
    val lib = env.library
    val c = Fave.colors
    val s = d.summary
    val scope = rememberCoroutineScope()
    Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
        Tooltip(t("Copy (⇧⌘C)")) {
            Pill(if (s.kind.isTextual) t("Copy") else t("Copy file"), PillKind.PRIMARY, Icons.Outlined.ContentCopy,
                enabled = s.kind.isTextual || s.localState == com.localpocket.core.AssetLocalState.LOCAL, tag = "detail.copy") { scope.launch { lib.copy(listOf(s.id)) } }
        }
        IconPill(Icons.Outlined.SaveAlt, t("Save as…"), tag = "detail.saveAs") { scope.launch { lib.saveAs(s.id) } }
        IconPill(if (s.pinned) Icons.Filled.PushPin else Icons.Outlined.PushPin, if (s.pinned) t("Unpin") else t("Pin to top"), if (s.pinned) c.primary else c.ink, tag = "detail.pin") { scope.launch { lib.togglePin(s.id) } }
        if (!s.kind.isTextual && d.filePath != null) {
            IconPill(Icons.Outlined.OpenInNew, t("Open in its app"), tag = "detail.open") { scope.launch { lib.openFile(s.id) } }
            IconPill(Icons.Outlined.FolderOpen, t("Show in File Explorer"), tag = "detail.reveal") { scope.launch { lib.showInFolder(s.id) } }
        }
        IconPill(Icons.Outlined.Delete, t("Delete"), c.danger, tag = "detail.delete") { lib.requestDelete(listOf(s.id)) }
    }
}

@Composable
private fun Preview(env: AppEnv, d: FavoriteDetail, textHeight: Dp) {
    val c = Fave.colors
    val s = d.summary
    val lib = env.library
    val scope = rememberCoroutineScope()
    val shape = RoundedCornerShape(FaveShape.radiusL)
    when (s.kind) {
        FavoriteKind.TEXT, FavoriteKind.CODE -> {
            Box(Modifier.fillMaxWidth().heightIn(max = textHeight).background(c.surface, shape).border(1.dp, c.line, shape)) {
                SelectionContainer(Modifier.verticalScroll(rememberScrollState())) {
                    androidx.compose.foundation.text.BasicText(d.body ?: "", Modifier.fillMaxWidth().padding(start = 14.dp, top = 14.dp, bottom = 14.dp, end = 40.dp).testTag("detail.body"), style = bodyStyle(s.kind))
                }
                Box(Modifier.align(Alignment.TopEnd).padding(6.dp)) { IconPill(Icons.Outlined.Edit, t("Edit text"), tag = "detail.edit") { lib.beginEditingBody(d) } }
            }
        }
        FavoriteKind.LINK -> Column(Modifier.fillMaxWidth().background(c.surface, shape).border(1.dp, c.line, shape).padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            val body = d.body ?: ""
            val host = runCatching { URI(body).host }.getOrNull()
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                Tile(FavoriteKind.LINK, 44.dp)
                Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Txt(host ?: body, 14f, FontWeight.SemiBold, maxLines = 1)
                    SelectionContainer { Txt(body, 12f, color = c.muted, maxLines = 2) }
                }
            }
            if (host != null) Pill(t("Open link"), icon = Icons.Outlined.Public, tag = "detail.openLink") { env.services.desktop.browse(body) }
        }
        FavoriteKind.IMAGE -> {
            val path = d.filePath
            if (path != null) PathImage(path, 1400, Modifier.fillMaxWidth().heightIn(max = 460.dp).clip(shape).border(1.dp, c.line, shape).semantics { contentDescription = t("Image preview") }, crop = false) {
                MediaCard(d, null)
            } else MediaCard(d, null)
        }
        FavoriteKind.VIDEO -> MediaCard(d, if (d.filePath != null) ({ scope.launch { lib.openFile(d.id) } }) else null)
        FavoriteKind.FILE -> Column(Modifier.fillMaxWidth().background(c.surface, shape).border(1.dp, c.line, shape).padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
                PathImage(s.thumbnailPath, 160, Modifier.size(52.dp), crop = false) { Tile(FavoriteKind.FILE, 52.dp) }
                Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Txt(d.filename ?: s.title, 14f, FontWeight.SemiBold, maxLines = 2)
                    Txt(s.subtitle, 12f, color = c.muted)
                }
            }
            if (d.filePath != null) Pill(t("Open"), icon = Icons.Outlined.Visibility, tag = "detail.openFile") { scope.launch { lib.openFile(d.id) } }
            else Txt(t("Not on this Mac yet"), 12f, FontWeight.SemiBold, c.tang)
        }
    }
}

/** Media card for an image/video: the cover when there is one, otherwise a quiet surface with the type tile. */
@Composable
private fun MediaCard(d: FavoriteDetail, play: (() -> Unit)?) {
    val c = Fave.colors
    val s = d.summary
    val shape = RoundedCornerShape(FaveShape.radiusL)
    var hasCover by remember(s.thumbnailPath) { mutableStateOf(false) }
    Box(Modifier.fillMaxWidth().height(150.dp).clip(shape).background(c.surface2).border(1.dp, c.line, shape)) {
        PathImage(s.thumbnailPath, 600, Modifier.fillMaxSize(), crop = true) { Box(Modifier.fillMaxSize().padding(bottom = 36.dp), contentAlignment = Alignment.Center) { Tile(s.kind, 44.dp) } }
        LaunchedEffect(s.thumbnailPath) { hasCover = s.thumbnailPath != null && ImageCache.load(s.thumbnailPath!!, 600) != null }
        if (hasCover) Box(Modifier.fillMaxSize().background(Brush.verticalGradient(listOf(Color.Transparent, Color.Black.copy(alpha = 0.55f)))))
        Column(Modifier.align(Alignment.BottomStart).padding(14.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Txt(s.title.substringBeforeLast('.'), 15f, FontWeight.SemiBold, if (hasCover) Color.White else c.ink, maxLines = 2)
            Txt(s.subtitle, 12f, color = (if (hasCover) Color.White else c.ink).copy(alpha = 0.85f))
        }
        if (play != null) Box(Modifier.padding(14.dp).size(38.dp).clip(CircleShape).background(Color.Black.copy(alpha = 0.45f)).border(1.dp, Color.White.copy(alpha = 0.35f), CircleShape)
            .clickable(onClick = play).semantics { contentDescription = t("Play video") }.testTag("detail.play"), contentAlignment = Alignment.Center) { Ic(Icons.Filled.PlayArrow, Color.White, 18.dp) }
    }
}

/** "Edited on both devices": both versions are kept until the user picks one. */
@Composable
internal fun ConflictCard(env: AppEnv, conflict: ConflictInfo, id: String, otherFirst: Boolean = false) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    val shape = RoundedCornerShape(FaveShape.radiusL)
    Column(Modifier.fillMaxWidth().background(c.coral.copy(alpha = 0.06f), shape).border(1.dp, c.coral.copy(alpha = 0.45f), shape).padding(12.dp).testTag("conflict"),
        verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
            Ic(Icons.Filled.Warning, c.coral, 14.dp); Txt(t("Edited on both devices"), 13f, FontWeight.SemiBold)
        }
        Txt(t("Both versions are safe. Choose the one to keep."), 12.5f, color = c.muted)
        // `a` is the text this device has now. Above an editor that holds it, the other one comes first.
        val versions = listOf(conflict.a to ConflictChoice.A, conflict.b to ConflictChoice.B).let { if (otherFirst) it.reversed() else it }
        for ((v, choice) in versions) Version(v) { scope.launch { env.library.resolveConflict(id, choice) } }
        Pill(t("Keep both as separate favorites"), PillKind.TEXT, tag = "conflict.keepBoth") { scope.launch { env.library.resolveConflict(id, ConflictChoice.KEEP_BOTH) } }
    }
}

@Composable
private fun Version(v: ConflictVersion, keep: () -> Unit) {
    val c = Fave.colors
    val shape = RoundedCornerShape(FaveShape.radiusM)
    Column(Modifier.fillMaxWidth().background(c.surface, shape).border(1.dp, c.line, shape).padding(10.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Txt("${v.deviceName} · ${Fmt.dayTime(v.editedAtMs)}", 12f, FontWeight.SemiBold, c.muted)
        SelectionContainer { Txt(v.text, 13f) }
        Pill(t("Keep this one"), tag = "conflict.keep.${v.deviceName}", onClick = keep)
    }
}
