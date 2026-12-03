package com.localpocket.android.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.*
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import com.localpocket.android.l10n.t
import com.localpocket.android.l10n.tf
import com.localpocket.android.model.AppModel
import com.localpocket.android.model.Fmt
import com.localpocket.android.platform.LanguagePrefs
import com.localpocket.core.ActivityLog
import com.localpocket.core.CoreError
import com.localpocket.core.StorageReport
import com.localpocket.core.TrashItem
import com.localpocket.shared.theme.Fave
import kotlinx.coroutines.launch

/** Settings: language, clipboard, auto-download, storage, Recently Deleted, about. */
@Composable
fun SettingsScreen(model: AppModel) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    val platform = LocalPlatform.current
    var report by remember { mutableStateOf<StorageReport?>(null) }
    var cleaning by remember { mutableStateOf(false) }
    var page by remember { mutableStateOf<String?>(null) }
    var logBytes by remember { mutableStateOf(ActivityLog.info()?.totalBytes ?: 0L) }
    var confirmClearLog by remember { mutableStateOf(false) }
    val context = androidx.compose.ui.platform.LocalContext.current
    LaunchedEffect(page) { com.localpocket.core.ActivityLog.screen(when (page) { "trash" -> "Recently Deleted"; "language" -> "Language"; else -> "Settings" }) }
    LaunchedEffect(model.libraryVersion) { report = runCatching { model.core.storageReport() }.getOrNull() }
    when (page) {
        "trash" -> { BackHandler { page = null }; TrashScreen(model) { page = null }; return }
        "language" -> { BackHandler { page = null }; LanguageScreen { page = null }; return }
    }
    val s = model.settings
    Column(Modifier.fillMaxSize().background(c.bg).verticalScroll(rememberScrollState()).statusBarsPadding().padding(16.dp).testTag("settings.list"),
        verticalArrangement = Arrangement.spacedBy(8.dp)) {
        ScreenHeader(t("Settings"))
        Section(t("Language")) {
            NavRow(Icons.Outlined.Language, t("Language"), LanguagePrefs.choices.firstOrNull { it == platform.languageTag }?.let { if (it.isEmpty()) t("Follow system") else LanguagePrefs.nativeName(it) } ?: t("Follow system"), "settings.language") { ActivityLog.ui("Open Language"); page = "language" }
        }
        Section(t("History"), t("FaveShare reads your latest copy once each time you open it, so iPhone may ask to allow paste. The Paste button in History never asks.")) {
            ToggleRow(Icons.Outlined.ContentPaste, t("Check clipboard when opening"), s.checkClipboardOnOpen, "settings.clipboard") { v -> model.updateSettings { it.copy(checkClipboardOnOpen = v) } }
            Hairline()
            PickerRow(Icons.Outlined.History, t("Keep History for"), HistoryRetention.choices(s.historyRetentionDays).map { it to HistoryRetention.label(it) },
                s.historyRetentionDays, true, "settings.retention") { v -> model.updateSettings { it.copy(historyRetentionDays = v) } }
        }
        Section(t("Clipboard"), t("What you copy shows up in History on your other devices, never on anyone else's. Images and files up to 200 MB download by themselves while FaveShare is open, and the downloaded copy is deleted after the time you pick.")) {
            ToggleRow(Icons.Outlined.Devices, t("Share with my devices"), s.clipboardSync, "settings.clipboardSync") { v -> model.updateSettings { it.copy(clipboardSync = v) } }
            Hairline()
            ToggleRow(Icons.Outlined.ContentPaste, t("Put items sent from your other devices on the clipboard"), s.sentToClipboard, "settings.sentToClipboard") { v -> model.updateSettings { it.copy(sentToClipboard = v) } }
            Hairline()
            ToggleRow(Icons.Outlined.Computer, t("Put what I copy on my computer on this phone's clipboard"), s.desktopClipToClipboard, "settings.desktopClipToClipboard", enabled = s.clipboardSync) { v ->
                model.updateSettings { it.copy(desktopClipToClipboard = v) }
            }
            Hairline()
            PickerRow(Icons.Outlined.Timer, t("Keep downloaded files"), listOf(10, 30, 60).map { it to tf("%lld minutes", it) }, s.clipFileMinutes, s.clipboardSync, "settings.clipMinutes") { v ->
                model.updateSettings { it.copy(clipFileMinutes = v) }
            }
        }
        Section(t("Files on this iPhone"), t("Also applies to images and files you copy on your other devices. Bigger files arrive as a preview and download when you open them or turn on Keep offline. Downloads use Wi-Fi only.")) {
            PickerRow(Icons.Outlined.Download, t("Download automatically"), listOf(5 to t("Up to 5 MB"), 20 to t("Up to 20 MB"), 100 to t("Up to 100 MB"), -1 to t("Always")),
                s.phoneAutoDownloadMB, true, "settings.autoDownload") { v -> model.updateSettings { it.copy(phoneAutoDownloadMB = v) } }
        }
        Section(t("Storage")) {
            val r = report
            if (r != null) {
                StorageRow(t("Favorites on this iPhone"), r.favoritesBytes); StorageRow(t("History cache"), r.historyCacheBytes); StorageRow(t("Recently Deleted"), r.trashBytes)
                StorageRow(t("Unfinished downloads"), r.partialBytes); StorageRow(t("Database"), r.databaseBytes)
            } else CircularProgressIndicator(Modifier.size(20.dp))
            Hairline()
            NavRow(Icons.Outlined.AutoAwesome, if (cleaning) t("Cleaning up…") else t("Clean up now"), null, "settings.cleanup", chevron = false, enabled = !cleaning) {
                ActivityLog.ui("Clean up now")
                scope.launch {
                    cleaning = true
                    try { model.core.runMaintenance(); model.show(t("Cleaned up")) } catch (e: CoreError) { model.showError(e) }
                    report = runCatching { model.core.storageReport() }.getOrNull()
                    cleaning = false
                }
            }
            Hairline()
            NavRow(Icons.Outlined.Delete, t("Recently Deleted"), null, "settings.trash") { ActivityLog.ui("Open Recently Deleted"); page = "trash" }
        }
        Section(t("Activity log"), t("Records what you do in FaveShare and what it does, to help fix problems. Stays on this device until you share it. Never includes the content of your favorites.")) {
            NavRow(Icons.Outlined.IosShare, t("Share activity log"), Fmt.bytes(logBytes), "settings.shareLog", chevron = false) {
                ActivityLog.ui("Share activity log")
                val me = model.groupState?.members?.firstOrNull { it.isThisDevice }?.name ?: android.os.Build.MODEL ?: "Android"
                val dir = java.io.File(context.cacheDir, "log-export").apply { deleteRecursively(); mkdirs() }
                val f = ActivityLog.export(dir, ActivityLog.exportFileName(me))
                if (f == null || !f.exists()) model.show(t("Couldn't export the activity log."), com.localpocket.android.model.ToastTone.ERROR)
                else platform.shareFile(f.path, f.name, "text/plain")
                logBytes = ActivityLog.info()?.totalBytes ?: 0L
            }
            Hairline()
            NavRow(Icons.Outlined.DeleteSweep, t("Clear activity log"), null, "settings.clearLog", chevron = false) {
                ActivityLog.ui("Clear activity log…"); confirmClearLog = true
            }
        }
        Section(t("About")) {
            Row(verticalAlignment = Alignment.CenterVertically) { Txt(t("Version"), Ty.body, modifier = Modifier.weight(1f)); Txt(platform.versionName, Ty.body, c.muted) }
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Icon(Icons.Outlined.Shield, null, tint = c.primary)
                Txt(t("No account, no cloud. Your favorites travel only between your own devices, encrypted, on your Wi-Fi."), Ty.foot, c.muted)
            }
        }
        TrustFootnote(Modifier.padding(start = 4.dp, top = 2.dp))
    }
    if (confirmClearLog) {
        ConfirmDialog(t("Clear the activity log?"), t("This deletes the log files on this device. Your favorites and History stay."), t("Clear"),
            { ActivityLog.ui("Clear activity log confirmed"); ActivityLog.clear(); logBytes = ActivityLog.info()?.totalBytes ?: 0L; model.show(t("Activity log cleared")) },
            { confirmClearLog = false })
    }
}

/**
 * Settings › History › "Keep History for": the iPhone's choices (1 / 7 / 30 / 90 days / Forever, 0 = forever).
 * The setting is per device: it decides how long this phone keeps its own History. Favorites never expire.
 */
internal object HistoryRetention {
    val standard = listOf(1, 7, 30, 90, 0)

    /** The standard choices, plus a stored value that isn't one of them (so the row never shows blank). */
    fun choices(current: Int): List<Int> =
        if (current in standard) standard else (standard.filter { it != 0 } + current).sorted() + 0

    fun label(days: Int): String = when (days) {
        0 -> t("Forever")
        1 -> t("1 day")
        else -> tf("%lld days", days)
    }
}

@Composable
private fun Section(header: String, footer: String? = null, content: @Composable ColumnScope.() -> Unit) {
    val c = Fave.colors
    Column(Modifier.padding(top = 8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Txt(header, Ty.footSemi, c.muted, Modifier.padding(horizontal = 4.dp))
        Card(padding = 14.dp, content = content)
        if (footer != null) Txt(footer, Ty.foot, c.muted, Modifier.padding(horizontal = 4.dp))
    }
}

@Composable
private fun ToggleRow(icon: ImageVector, label: String, value: Boolean, tag: String, enabled: Boolean = true, onChange: (Boolean) -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Icon(icon, null, tint = Fave.colors.primary)
        Txt(label, Ty.body, modifier = Modifier.weight(1f))
        Switch(value, onChange, Modifier.testTag(tag), enabled = enabled, colors = SwitchDefaults.colors(checkedTrackColor = Fave.colors.primary))
    }
}

@Composable
private fun <T> PickerRow(icon: ImageVector, label: String, options: List<Pair<T, String>>, value: T, enabled: Boolean, tag: String, onPick: (T) -> Unit) {
    var open by remember { mutableStateOf(false) }
    val c = Fave.colors
    Box {
        Row(Modifier.fillMaxWidth().heightIn(min = 40.dp).clickable(enabled) { open = true }.testTag(tag).alpha(if (enabled) 1f else 0.5f),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Icon(icon, null, tint = c.primary)
            Txt(label, Ty.body, modifier = Modifier.weight(1f))
            Txt(options.firstOrNull { it.first == value }?.second ?: "", Ty.body, c.muted)
            Icon(Icons.Filled.UnfoldMore, null, Modifier.size(16.dp), tint = c.muted)
        }
        DropdownMenu(open, { open = false }, containerColor = c.surface) {
            options.forEach { (v, l) -> DropdownMenuItem({ Text(l) }, { open = false; onPick(v) }, trailingIcon = { if (v == value) Icon(Icons.Filled.Check, null, tint = c.primary) }) }
        }
    }
}

@Composable
private fun NavRow(icon: ImageVector, label: String, value: String?, tag: String, chevron: Boolean = true, enabled: Boolean = true, onClick: () -> Unit) {
    val c = Fave.colors
    Row(Modifier.fillMaxWidth().heightIn(min = 40.dp).clickable(enabled, onClick = onClick).testTag(tag), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Icon(icon, null, tint = c.primary)
        Txt(label, Ty.body, if (chevron) c.ink else c.primary, Modifier.weight(1f))
        if (value != null) Txt(value, Ty.body, c.muted)
        if (chevron) Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null, tint = c.muted)
    }
}

@Composable
private fun StorageRow(label: String, bytes: Long) = Row {
    Txt(label, Ty.body, modifier = Modifier.weight(1f)); Txt(Fmt.bytes(bytes), Ty.body, Fave.colors.muted)
}

/** Language: follow the system or pick one of the 21 languages for FaveShare only. */
@Composable
private fun LanguageScreen(onBack: () -> Unit) {
    val platform = LocalPlatform.current
    val c = Fave.colors
    Column(Modifier.fillMaxSize().background(c.bg).statusBarsPadding()) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            IconButton(onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, t("Back"), tint = c.ink) }
            Txt(t("Language"), Ty.headline)
        }
        Column(Modifier.verticalScroll(rememberScrollState()).padding(16.dp)) {
            Card(padding = 6.dp) {
                LanguagePrefs.choices.forEach { tag ->
                    Row(Modifier.fillMaxWidth().heightIn(min = 44.dp).clickable { ActivityLog.ui("Language set to ${tag.ifEmpty { "system" }}"); platform.setLanguage(tag); onBack() }.padding(horizontal = 10.dp).testTag("language.${tag.ifEmpty { "system" }}"),
                        verticalAlignment = Alignment.CenterVertically) {
                        Txt(if (tag.isEmpty()) t("Follow system") else LanguagePrefs.nativeName(tag), Ty.body, modifier = Modifier.weight(1f))
                        if (tag == platform.languageTag) Icon(Icons.Filled.Check, null, tint = c.primary)
                    }
                }
            }
        }
    }
}

/** Recently Deleted (30 days, synced). */
@Composable
fun TrashScreen(model: AppModel, onBack: () -> Unit) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    var items by remember { mutableStateOf<List<TrashItem>>(emptyList()) }
    var purging by remember { mutableStateOf<TrashItem?>(null) }
    LaunchedEffect(model.libraryVersion) { items = runCatching { model.core.trash() }.getOrDefault(emptyList()) }
    Column(Modifier.fillMaxSize().background(c.bg).statusBarsPadding().testTag("trash")) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            IconButton(onBack, Modifier.testTag("trash.back")) { Icon(Icons.AutoMirrored.Filled.ArrowBack, t("Back"), tint = c.ink) }
            Txt(t("Recently Deleted"), Ty.headline)
        }
        Column(Modifier.verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            if (items.isEmpty()) Txt(t("Nothing deleted in the last 30 days."), Ty.body, c.muted)
            items.forEach { tr ->
                SwipeRowPlain("", {}, t("Delete now"), { purging = tr }) {
                    Row(Modifier.fillMaxWidth().background(c.surface, RadiusL).border(1.dp, c.line, RadiusL).padding(12.dp).testTag("trash.row.${tr.title}"),
                        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        FaveKindTile(tr.kind, 36.dp)
                        Column(Modifier.weight(1f)) { Txt(tr.title, Ty.subSemi, maxLines = 1); Txt(tf("%lld days left", tr.daysLeft), Ty.caption, c.muted) }
                        PillButton(t("Restore"), { ActivityLog.ui("Restore ${tr.id.take(8)}"); scope.launch { runCatching { model.core.restore(listOf(tr.id)) }; model.show(t("Restored on all your devices")) } }, tag = "trash.restore")
                        IconButton({ ActivityLog.ui("Delete now ${tr.id.take(8)}…"); purging = tr }, Modifier.testTag("trash.purge")) { Icon(Icons.Outlined.DeleteForever, t("Delete now"), tint = c.danger) }
                    }
                }
            }
        }
    }
    purging?.let { tr ->
        ConfirmDialog(tf("Delete “%@” for good?", tr.title), t("This can't be undone."), t("Delete on all devices"), { ActivityLog.ui("Delete for good confirmed"); scope.launch { runCatching { model.core.purge(listOf(tr.id)) } } }, { purging = null })
    }
}
