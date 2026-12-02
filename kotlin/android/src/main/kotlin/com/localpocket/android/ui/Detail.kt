package com.localpocket.android.ui

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.*
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import com.localpocket.android.l10n.t
import com.localpocket.android.l10n.tf
import com.localpocket.android.model.AppModel
import com.localpocket.android.model.Fmt
import com.localpocket.core.*
import com.localpocket.shared.components.DeliveryBadge
import com.localpocket.shared.theme.Fave
import kotlinx.coroutines.launch
import java.io.File

/** Detail: preview, "Not on this phone yet", Keep offline, conflict, info, Copy + Share. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun FavoriteDetailScreen(model: AppModel, id: String, onBack: () -> Unit) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    val platform = LocalPlatform.current
    var detail by remember(id) { mutableStateOf<FavoriteDetail?>(null) }
    var missing by remember(id) { mutableStateOf(false) }
    var showDelete by remember { mutableStateOf(false) }
    var showBlocked by remember { mutableStateOf(false) }
    var showEdit by remember { mutableStateOf(false) }
    var reload by remember { mutableIntStateOf(0) }

    LaunchedEffect(id, model.libraryVersion, reload) {
        try { detail = model.core.favorite(id); missing = false } catch (e: CoreError) { missing = true; detail = null }
    }

    Scaffold(
        containerColor = c.bg,
        topBar = {
            TopAppBar(
                { Txt(detail?.summary?.title ?: "", Ty.headline, maxLines = 1) },
                navigationIcon = { IconButton(onBack, Modifier.testTag("detail.back")) { Icon(Icons.AutoMirrored.Filled.ArrowBack, t("Back")) } },
                actions = {
                    detail?.let { d ->
                        val pinned = d.summary.pinned
                        IconButton({ scope.launch { model.setPinned(d.id, !pinned); reload++ } }, Modifier.testTag("detail.pin")) {
                            Icon(if (pinned) Icons.Filled.PushPin else Icons.Outlined.PushPin, if (pinned) t("Unpin") else t("Pin to top"), tint = if (pinned) c.primary else c.ink)
                        }
                        IconButton({ showDelete = true }, Modifier.testTag("detail.delete")) { Icon(Icons.Outlined.Delete, t("Delete"), tint = c.danger) }
                    }
                },
                colors = TopAppBarDefaults.topAppBarColors(containerColor = c.bg, titleContentColor = c.ink, navigationIconContentColor = c.ink),
            )
        },
        bottomBar = { detail?.let { ActionBar(model, it, { showBlocked = true }) } },
    ) { pad ->
        val d = detail
        when {
            d != null -> Column(Modifier.padding(pad).fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
                val s = d.summary
                PreviewBlock(d)
                TitleBlock(d) { showEdit = true }
                if (s.localState == AssetLocalState.REMOTE || s.localState == AssetLocalState.DOWNLOADING || model.transfers[s.id] != null) DownloadCard(model, d)
                d.conflict?.let { ConflictCard(model, it, s.id) }
                if (!s.kind.isTextual) KeepOfflineCard(d) { keep -> scope.launch { model.setKeepOffline(d.id, keep, s.localState == AssetLocalState.REMOTE); reload++ } }
                InfoCard(model, d)
                if (d.notes.isNotEmpty() || d.tags.isNotEmpty()) NotesCard(d)
            }
            missing -> Column(Modifier.padding(pad).fillMaxSize().padding(32.dp), verticalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterVertically),
                horizontalAlignment = Alignment.CenterHorizontally) {
                Icon(Icons.Outlined.Delete, null, Modifier.size(40.dp), tint = c.muted)
                Txt(t("This favorite was deleted"), Ty.title3)
                Txt(t("It is in Recently Deleted for 30 days."), Ty.sub, c.muted)
            }
            else -> Box(Modifier.padding(pad).fillMaxSize(), Alignment.Center) { CircularProgressIndicator(color = c.primary) }
        }
    }

    val d = detail
    if (d != null && showDelete) DeleteConfirmSheet(d.summary.title, model.groupState?.members.orEmpty(), { scope.launch { model.delete(d.id); onBack() } }) { showDelete = false }
    if (d != null && showDelete) LogScreen("Delete confirm sheet")
    if (d != null && showEdit) LogScreen("Edit favorite sheet")
    if (d != null && showBlocked) BlockedShareSheet(model, d) { showBlocked = false }
    if (d != null && showEdit) EditFavoriteSheet(model, d) { showEdit = false; reload++ }
    @Suppress("UNUSED_VARIABLE") val unused = platform
}

@Composable
private fun TitleBlock(d: FavoriteDetail, onEdit: () -> Unit) {
    val c = Fave.colors
    Row(verticalAlignment = Alignment.Top) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Txt(d.summary.title, Ty.title3, modifier = Modifier.testTag("detail.title"))
            Txt(listOfNotNull(CoreText.kindWord(d.summary.kind), d.info, d.summary.byteSize?.let { Fmt.bytes(it) }).joinToString(" · "), Ty.sub, c.muted)
        }
        Box(Modifier.size(44.dp).clip(Radius).clickable(onClick = onEdit).testTag("detail.edit").semantics { contentDescription = t("Edit") }, Alignment.Center) {
            Box(Modifier.size(40.dp).background(c.surface, Radius).border(1.dp, c.line, Radius), Alignment.Center) { Icon(Icons.Outlined.Edit, null, tint = c.ink) }
        }
    }
}

/** Preview at the top: text/code body, link with Open, image, video cover with Play, file with Preview. */
@Composable
fun PreviewBlock(d: FavoriteDetail) {
    val c = Fave.colors
    val platform = LocalPlatform.current
    val s = d.summary
    when (s.kind) {
        FavoriteKind.TEXT, FavoriteKind.CODE -> SelectionContainer {
            Text(d.body ?: "", Modifier.fillMaxWidth().background(if (s.kind == FavoriteKind.CODE) c.surface2 else c.surface, RadiusL).border(1.dp, c.line, RadiusL).padding(16.dp)
                .testTag("detail.body"), style = if (s.kind == FavoriteKind.CODE) Ty.sub.copy(fontFamily = FontFamily.Monospace) else Ty.body, color = c.ink)
        }
        FavoriteKind.LINK -> Card {
            val url = d.body ?: ""
            Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
                FaveKindTile(FavoriteKind.LINK, 44.dp)
                Column {
                    Txt(runCatching { java.net.URI(url).host }.getOrNull() ?: url, Ty.headline, maxLines = 1)
                    SelectionContainer { Txt(url, Ty.foot, c.muted, maxLines = 2) }
                }
            }
            if (url.isNotEmpty()) PillButton(t("Open"), { platform.openUrl(url) }, prominent = true, icon = Icons.Outlined.OpenInBrowser, tag = "detail.open")
        }
        FavoriteKind.IMAGE -> {
            val full = rememberImage(d.filePath, 1400)
            if (full != null) Image(full, tf("Image %@", s.title), Modifier.fillMaxWidth().heightIn(max = 320.dp).clip(RadiusL)
                .clickable { d.filePath?.let { platform.viewFile(it, d.filename, d.mime) } }.testTag("detail.image"), contentScale = ContentScale.Fit)
            else MediaCover(d, play = false)
        }
        FavoriteKind.VIDEO -> MediaCover(d, play = true)
        FavoriteKind.FILE -> Card {
            Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
                val thumb = rememberImage(s.thumbnailPath, 300)
                if (thumb != null) Image(thumb, null, Modifier.size(52.dp).clip(RoundedCornerShape(12.dp)), contentScale = ContentScale.Crop) else FaveKindTile(FavoriteKind.FILE, 52.dp)
                Column {
                    Txt(d.filename ?: s.title, Ty.headline, maxLines = 2)
                    Txt(listOfNotNull(d.info, s.byteSize?.let { Fmt.bytes(it) }).filter { it.isNotEmpty() }.joinToString(" · "), Ty.foot, c.muted)
                }
            }
            d.filePath?.let { p -> PillButton(t("Preview"), { platform.viewFile(p, d.filename, d.mime) }, prominent = true, icon = Icons.Outlined.Visibility, tag = "detail.preview") }
        }
    }
}

@Composable
private fun MediaCover(d: FavoriteDetail, play: Boolean) {
    val c = Fave.colors
    val platform = LocalPlatform.current
    val s = d.summary
    val thumb = rememberImage(s.thumbnailPath, 1024)
    val local = d.filePath
    Box(Modifier.fillMaxWidth().height(210.dp).clip(RadiusL).background(c.surface2).border(1.dp, c.line, RadiusL)) {
        if (thumb == null) Box(Modifier.fillMaxSize().padding(bottom = 40.dp), Alignment.Center) { FaveKindTile(s.kind, 52.dp) }
        else {
            Image(thumb, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
            Box(Modifier.fillMaxSize().background(Brush.verticalGradient(0.5f to Color.Transparent, 1f to Color.Black.copy(alpha = 0.55f))))
        }
        if (play) Box(Modifier.padding(16.dp).size(52.dp).clip(CircleShape).background(Color.Black.copy(alpha = if (local == null) 0.25f else 0.45f))
            .border(1.dp, Color.White.copy(alpha = 0.35f), CircleShape).clickable(enabled = local != null) { local?.let { platform.viewFile(it, d.filename, d.mime ?: "video/*") } }
            .testTag("detail.play").semantics { contentDescription = if (local == null) t("Download to play") else t("Play") }, Alignment.Center) {
            Icon(Icons.Filled.PlayArrow, null, tint = Color.White)
        }
        Column(Modifier.align(Alignment.BottomStart).padding(16.dp)) {
            Txt(s.title.substringBeforeLast('.', s.title), Ty.title3, if (thumb == null) c.ink else Color.White, maxLines = 2)
            Txt(listOfNotNull(d.info, s.byteSize?.let { Fmt.bytes(it) }).filter { it.isNotEmpty() }.joinToString(" · "), Ty.sub, if (thumb == null) c.muted else Color.White.copy(alpha = 0.9f))
        }
    }
}

@Composable
private fun DownloadCard(model: AppModel, d: FavoriteDetail) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    val s = d.summary
    val progress = model.transfers[s.id]
    val allowed by model.sync.networkAllowed.collectAsState()
    Card(Modifier.testTag("detail.downloadCard")) {
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.Outlined.CloudDownload, null, tint = c.primary)
            Column {
                Txt(t("Not on this iPhone yet"), Ty.headline)
                val where = if (d.originDeviceName == model.core.deviceName) model.otherDeviceName() else d.originDeviceName
                Txt(tf("%@, stored on your %@.", Fmt.bytes(s.byteSize), where), Ty.sub, c.muted)
            }
        }
        if (progress != null) {
            ProgressBar(progress.toFloat())
            Txt(tf("Downloading from %@… %lld%%", model.otherDeviceName(), (progress * 100).toInt()), Ty.foot, c.muted, Modifier.testTag("detail.progress"))
        } else {
            model.pausedTransfers[s.id]?.let { r ->
                val text = when (r) {
                    is TransferPauseReason.NoSpace -> tf("Paused. Free up %@ on this iPhone.", Fmt.bytes(r.neededBytes))
                    TransferPauseReason.NetworkNotAllowed -> t("Paused until you're on Wi-Fi.")
                    TransferPauseReason.Disconnected -> tf("Paused. It continues when your %@ is nearby.", model.otherDeviceName())
                }
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) { Icon(Icons.Filled.PauseCircle, null, Modifier.size(16.dp), tint = c.tang); Txt(text, Ty.footSemi, c.tang) }
            }
            BigButton(if (allowed) tf("Download · %@", Fmt.bytes(s.byteSize)) else t("Download on Wi-Fi"), { scope.launch { model.download(s.id) } },
                kind = if (allowed) BigKind.PRIMARY else BigKind.GHOST, icon = Icons.Filled.Download, tag = "detail.download")
        }
    }
}

@Composable
private fun KeepOfflineCard(d: FavoriteDetail, onChange: (Boolean) -> Unit) {
    val c = Fave.colors
    Card {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Txt(t("Keep offline"), Ty.headline)
                Txt(t("Stays on this iPhone even when space runs low."), Ty.foot, c.muted)
            }
            Switch(d.keepOffline, onChange, Modifier.testTag("detail.keepOffline"), colors = SwitchDefaults.colors(checkedTrackColor = c.primary))
        }
    }
}

@Composable
private fun InfoCard(model: AppModel, d: FavoriteDetail) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    val s = d.summary
    val coll = model.collections.firstOrNull { it.id == s.collectionId }
    var menu by remember { mutableStateOf(false) }
    Card {
        InfoRow(t("Collection")) {
            Box {
                Row(Modifier.clickable { menu = true }.testTag("detail.collection").semantics { contentDescription = tf("Collection: %@", coll?.name ?: t("Unsorted")) },
                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Box(Modifier.size(8.dp).background(coll?.let { c.collectionColor(it.colorIndex) } ?: c.muted, CircleShape))
                    Txt(coll?.name ?: t("Unsorted"), Ty.sub)
                    Icon(Icons.Filled.UnfoldMore, null, Modifier.size(14.dp), tint = c.muted)
                }
                DropdownMenu(menu, { menu = false }, containerColor = c.surface) {
                    DropdownMenuItem({ Text(t("Unsorted")) }, { menu = false; scope.launch { runCatching { model.core.move(listOf(s.id), null) } } })
                    model.collections.forEach { col -> DropdownMenuItem({ Text(col.name) }, { menu = false; scope.launch { runCatching { model.core.move(listOf(s.id), col.id) } } }) }
                }
            }
        }
        Hairline()
        InfoRow(t("Added")) {
            Txt(if (d.addedBy != null) tf("%@ by %@", Fmt.day(d.createdAtMs), d.addedBy!!) else tf("%@ on %@", Fmt.day(d.createdAtMs), d.originDeviceName), Ty.sub)
        }
        if (model.groupState?.isTeam == true) {
            Hairline()
            InfoRow(t("Shared")) {
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    Icon(if (d.team) Icons.Filled.People else Icons.Filled.Lock, null, Modifier.size(15.dp), tint = if (d.team) c.mint else c.muted)
                    Txt(if (d.team) t("With your team") else t("Only me"), Ty.sub, if (d.team) c.mint else c.muted)
                }
            }
        }
        Hairline()
        InfoRow(t("Sync")) { DeliveryBadge(s.delivery, s.localState, s.byteSize) }
        if (d.deliveries.size > 1) {
            Hairline()
            Txt(t("Where it lives"), Ty.footSemi, c.muted)
            d.deliveries.forEach { dv ->
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    Icon(dv.deviceKind.icon(), null, Modifier.size(22.dp), tint = c.muted)
                    Txt(dv.deviceName, Ty.subSemi, modifier = Modifier.weight(1f))
                    Txt(deliveryText(model, d.id, dv), Ty.footSemi, if (dv.ok) c.mint else c.tang)
                }
            }
        }
    }
}

private fun deliveryText(model: AppModel, id: String, dv: DeviceDelivery): String =
    if (dv.code == DeliveryCode.OTHER) dv.status
    else CoreText.delivery(dv.code, if (dv.code == DeliveryCode.DOWNLOADING) model.transfers[id]?.let { (it * 100).toInt() } else null)

@Composable
private fun NotesCard(d: FavoriteDetail) {
    val c = Fave.colors
    Card {
        if (d.notes.isNotEmpty()) { Txt(t("Notes"), Ty.footSemi, c.muted); Txt(d.notes, Ty.sub) }
        if (d.tags.isNotEmpty()) Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            d.tags.forEach { Txt(tf("#%@", it), Ty.footSemi, c.primary, Modifier.background(c.primary.copy(alpha = 0.12f), CircleShape).padding(horizontal = 10.dp, vertical = 4.dp)) }
        }
    }
}

/** "Edited on both devices" card. */
@Composable
fun ConflictCard(model: AppModel, conflict: ConflictInfo, favoriteId: String) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    fun resolve(ch: ConflictChoice) = scope.launch {
        try {
            model.core.resolveConflict(favoriteId, ch)
            model.show(if (ch == ConflictChoice.KEEP_BOTH) t("Kept both versions") else t("Version kept on all your devices"))
        } catch (e: CoreError) { model.showError(e) }
    }
    Column(Modifier.fillMaxWidth().background(c.coral.copy(alpha = 0.06f), RadiusL).border(1.dp, c.coral.copy(alpha = 0.45f), RadiusL).padding(14.dp).testTag("detail.conflict"),
        verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.Filled.Warning, null, tint = c.coral); Txt(t("Edited on both devices"), Ty.headline, c.coral)
        }
        Txt(t("Both versions are safe. Choose the one to keep."), Ty.sub, c.muted)
        for ((v, ch) in listOf(conflict.a to ConflictChoice.A, conflict.b to ConflictChoice.B)) {
            Column(Modifier.fillMaxWidth().background(c.surface, Radius).border(1.dp, c.line, Radius).padding(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Txt(tf("%@ · %@", v.deviceName, Fmt.day(v.editedAtMs)), Ty.footSemi, c.muted)
                Txt(v.text, Ty.sub)
                PillButton(t("Keep this one"), { resolve(ch) }, tag = "conflict.keep.${ch.name}")
            }
        }
        LinkButton(t("Keep both"), { resolve(ConflictChoice.KEEP_BOTH) }, tag = "conflict.keepBoth")
    }
}

@Composable
private fun ActionBar(model: AppModel, d: FavoriteDetail, blocked: () -> Unit) {
    val c = Fave.colors
    val platform = LocalPlatform.current
    val scope = rememberCoroutineScope()
    val s = d.summary
    Column(Modifier.background(c.surface.copy(alpha = 0.96f)).navigationBarsPadding()) {
        Hairline()
        Row(Modifier.padding(horizontal = 16.dp).padding(top = 10.dp, bottom = 6.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            BigButton(t("Copy"), {
                scope.launch {
                    if (s.kind.isTextual) { platform.copyText(d.body ?: s.title) }
                    else {
                        val p = runCatching { model.core.filePath(s.id) }.getOrNull()
                        if (p == null) { model.show(t("Download it first to copy the file."), com.localpocket.android.model.ToastTone.WARN); return@launch }
                        platform.copyFile(p, d.filename, d.mime)
                    }
                    model.show(t("Copied. Paste it in any app."))
                }
            }, Modifier.weight(1f), BigKind.GHOST, icon = Icons.Outlined.ContentCopy, tag = "detail.copy")
            BigButton(t("Share"), {
                scope.launch {
                    if (s.kind.isTextual) { platform.shareText(d.body ?: s.title); return@launch }
                    val p = runCatching { model.core.filePath(s.id) }.getOrNull()
                    if (p == null || !File(p).isFile) blocked() else platform.shareFile(p, d.filename, d.mime)
                }
            }, Modifier.weight(1f), icon = Icons.Outlined.Share, tag = "detail.share")
        }
    }
}

/** Explains why a remote file can't be shared yet, with a Download button. */
@Composable
fun BlockedShareSheet(model: AppModel, d: FavoriteDetail, onDismiss: () -> Unit) {
    val scope = rememberCoroutineScope()
    val allowed by model.sync.networkAllowed.collectAsState()
    FaveSheet(onDismiss) {
        Txt(tf("Share “%@”", d.summary.title), Ty.title3, maxLines = 2)
        NoteBanner(Icons.Filled.Download, tf("Download it first (%@) to share the full file.", Fmt.bytes(d.summary.byteSize)), Fave.colors.tang)
        Txt(t("You choose the chat and press send in that app. FaveShare never sends for you."), Ty.foot, Fave.colors.muted)
        BigButton(if (allowed) t("Download now") else t("Download on Wi-Fi"), { onDismiss(); scope.launch { model.download(d.id) } }, icon = Icons.Filled.Download, tag = "share.blocked.download")
        BigButton(t("Not now"), onDismiss, kind = BigKind.GHOST)
    }
}

/** Edit title, text (textual items) and notes. */
@Composable
fun EditFavoriteSheet(model: AppModel, d: FavoriteDetail, onDismiss: () -> Unit) {
    val scope = rememberCoroutineScope()
    var title by remember { mutableStateOf(d.summary.title) }
    var body by remember { mutableStateOf(d.body ?: "") }
    var notes by remember { mutableStateOf(d.notes) }
    FaveSheet(onDismiss, full = true) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            TextButton(onDismiss) { Text(t("Cancel"), color = Fave.colors.primary) }
            Txt(t("Edit"), Ty.headline, modifier = Modifier.weight(1f).wrapContentWidth())
            TextButton({
                scope.launch {
                    try {
                        model.core.update(d.id, title.takeIf { it != d.summary.title }, body.takeIf { d.summary.kind.isTextual && it != d.body }, notes.takeIf { it != d.notes })
                        onDismiss()
                        model.show(t("Saved on all your devices"))
                    } catch (e: CoreError) { model.showError(e) }
                }
            }, Modifier.testTag("edit.save")) { Text(t("Save"), color = Fave.colors.primary, style = Ty.subSemi) }
        }
        Txt(t("Title"), Ty.footSemi, Fave.colors.muted)
        Field(title, { title = it }, t("Title"), tag = "edit.title")
        if (d.summary.kind.isTextual) {
            Txt(if (d.summary.kind == FavoriteKind.LINK) t("Link") else t("Text"), Ty.footSemi, Fave.colors.muted)
            Field(body, { body = it }, "", tag = "edit.body", singleLine = false, minLines = 5, mono = d.summary.kind == FavoriteKind.CODE, imeAction = androidx.compose.ui.text.input.ImeAction.Default)
        }
        Txt(t("Notes"), Ty.footSemi, Fave.colors.muted)
        Field(notes, { notes = it }, t("Optional"), tag = "edit.notes", singleLine = false)
    }
}
