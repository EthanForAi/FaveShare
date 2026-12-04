package com.localpocket.windows.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.focusable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.RemoveCircle
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.key.*
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.localpocket.shared.theme.Fave
import com.localpocket.shared.theme.FaveShape
import com.localpocket.windows.AppEnv
import com.localpocket.windows.Version
import com.localpocket.windows.f
import com.localpocket.windows.model.Fmt
import com.localpocket.windows.model.SettingsModel
import com.localpocket.windows.platform.HotKeyShortcut
import com.localpocket.windows.t
import kotlinx.coroutines.launch

/** Settings (window and sidebar screen): History, quick panel, sync, general, storage. No subscription section (D12). */
@Composable
fun SettingsScreen(env: AppEnv, embedded: Boolean) {
    val m = env.settings
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    LaunchedEffect(Unit) { m.refresh() }
    LaunchedEffect(embedded) { com.localpocket.core.ActivityLog.screen(if (embedded) "Settings" else "Settings window content") }
    val s = m.settings
    Box(Modifier.fillMaxSize()) {
    Column(Modifier.fillMaxSize().background(if (embedded) c.surface else c.bg).testTag("settings")) {
        if (embedded) ScreenHeader(t("Settings"))
        Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState())) {
        Column(Modifier.widthIn(max = 760.dp).padding(start = 20.dp, end = 20.dp, top = if (embedded) 4.dp else 20.dp, bottom = 20.dp),
            verticalArrangement = Arrangement.spacedBy(20.dp)) {
            Group(t("Clipboard History")) {
                SRow(t("Record clipboard History"), t("History is never shared with others in your group.")) {
                    Toggle(s.historyEnabled, tag = "settings.history") { v -> scope.launch { m.update { it.copy(historyEnabled = v) } } }
                }
                SDivider()
                SRow(t("Share the clipboard with my devices"), t("What you copy shows up in History on your other devices. Images and files up to 200 MB download by themselves; click Download for bigger ones."), enabled = s.historyEnabled) {
                    Toggle(s.clipboardSync, enabled = s.historyEnabled, tag = "settings.clipboardSync") { v -> scope.launch { m.update { it.copy(clipboardSync = v) } } }
                }
                SDivider()
                SRow(t("Put items sent from your other devices on the clipboard"), enabled = s.historyEnabled) {
                    Toggle(s.sentToClipboard, enabled = s.historyEnabled, tag = "settings.sentToClipboard") { v -> scope.launch { m.update { it.copy(sentToClipboard = v) } } }
                }
                SDivider()
                SRow(t("Put what I copy on my phone on this Mac's clipboard"), t("Text and links arrive when you open FaveShare on the phone."), enabled = s.clipboardSync && s.historyEnabled) {
                    Toggle(s.desktopClipToClipboard, enabled = s.clipboardSync && s.historyEnabled, tag = "settings.phoneClipToClipboard") { v -> scope.launch { m.update { it.copy(desktopClipToClipboard = v) } } }
                }
                SDivider()
                SRow(t("Keep downloaded clipboard files for"), enabled = s.clipboardSync && s.historyEnabled) {
                    MenuButton(f("%lld minutes", s.clipFileMinutes), SettingsModel.clipFileChoices.map { n -> MenuEntry.Item(f("%lld minutes", n)) { scope.launch { m.update { it.copy(clipFileMinutes = n) } } } }, tag = "settings.clipFiles")
                }
                SDivider()
                SRow(t("Keep History for")) {
                    MenuButton(SettingsModel.retentionLabel(s.historyRetentionDays), SettingsModel.retentionChoices.map { d -> MenuEntry.Item(SettingsModel.retentionLabel(d)) { scope.launch { m.update { it.copy(historyRetentionDays = d) } } } }, tag = "settings.retention")
                }
                SDivider()
                SRow(t("Temporary image cache")) {
                    MenuButton(SettingsModel.cacheLabel(s.historyCacheLimitMB), SettingsModel.cacheChoices.map { mb -> MenuEntry.Item(SettingsModel.cacheLabel(mb)) { scope.launch { m.update { it.copy(historyCacheLimitMB = mb) } } } }, tag = "settings.cache")
                }
                SDivider()
                SRow(t("Skip passwords and private copies"), t("Password managers mark what they copy as private, and FaveShare skips it. It can't catch everything, so pause History when you need to.")) {
                    Toggle(s.skipConcealed, tag = "settings.skipConcealed") { v -> scope.launch { m.update { it.copy(skipConcealed = v) } } }
                }
                SDivider()
                ExcludedApps(env)
            }
            Group(t("Quick panel")) { HotKeyRow(env) }
            Group(t("Sync")) {
                SRow(t("Pause sync"), t("Changes wait on this Mac until you resume.")) {
                    Toggle(s.syncPaused, tag = "settings.pauseSync") { v -> scope.launch { m.update { it.copy(syncPaused = v) }; env.status.refresh() } }
                }
                SDivider()
                SRow(t("Network")) { Txt(t("Wi-Fi or Ethernet only"), 13f, color = c.muted) }
            }
            Group(t("General")) {
                SRow(t("Open FaveShare at login"), t("Keeps History and sync running in the background.")) {
                    Toggle(m.loginOn, tag = "settings.login") { m.setLogin(it) }
                }
                SDivider()
                SRow(t("Language")) {
                    val current = SettingsModel.languages.firstOrNull { it.first == m.language }?.second?.ifEmpty { null } ?: t("Follow system")
                    MenuButton(current, SettingsModel.languages.map { (code, native) -> MenuEntry.Item(native.ifEmpty { t("Follow system") }) { m.changeLanguage(code) } }, tag = "settings.language")
                }
                if (m.language != m.languageAtLaunch) {
                    SDivider()
                    SRow(t("Restart FaveShare to switch language"), titleColor = c.tang) { Pill(t("Restart now"), PillKind.PRIMARY) { env.restart() } }
                }
                SDivider()
                SRow(t("Version")) { Txt("${Version.APP} · Windows", 13f, color = c.muted) }
            }
            Storage(env)
            ActivityLogGroup(env)
            Box(Modifier.padding(horizontal = 4.dp)) { TrustFootnote() }
        }
        }
    }
    if (m.confirmClearLog) ConfirmDialog(t("Clear the activity log?"), t("This deletes the log files on this device. Your favorites and History stay."),
        listOf(DialogButton(t("Clear"), destructive = true, tag = "settings.clearLog.confirm") { m.clearLog() }), { m.confirmClearLog = false }, tag = "clearLog")
    }
}

@Composable
private fun Group(title: String, content: @Composable ColumnScope.() -> Unit) {
    val c = Fave.colors
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Txt(title, 11f, FontWeight.SemiBold, c.muted, modifier = Modifier.padding(horizontal = 4.dp))
        Column(Modifier.fillMaxWidth().background(c.surface, RoundedCornerShape(FaveShape.radiusL)).border(FaveShape.hairline, c.line, RoundedCornerShape(FaveShape.radiusL)), content = content)
    }
}

@Composable
private fun SRow(title: String, detail: String? = null, enabled: Boolean = true, titleColor: Color = Fave.colors.ink, control: @Composable RowScope.() -> Unit) {
    Row(Modifier.fillMaxWidth().heightIn(min = 42.dp).padding(horizontal = 14.dp, vertical = 10.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Column(Modifier.weight(1f).alpha(if (enabled) 1f else 0.5f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Txt(title, 13f, color = titleColor)
            if (detail != null) Txt(detail, 12f, color = Fave.colors.muted)
        }
        control()
    }
}

@Composable
private fun SDivider() { Divider(Modifier.padding(start = 14.dp)) }

@Composable
private fun ExcludedApps(env: AppEnv) {
    val m = env.settings
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    var adding by remember { mutableStateOf(false) }
    var name by remember { mutableStateOf("") }
    SRow(t("Don't record copies from"), t("For example your password manager or banking app.")) {
        Pill(t("Add App…"), tag = "settings.addApp") { adding = true }
    }
    if (adding) Row(Modifier.padding(start = 26.dp, end = 14.dp, bottom = 9.dp), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        Field(name, { name = it }, "KeePass.exe", Modifier.weight(1f), mono = true, tag = "settings.appName", onSubmit = { scope.launch { m.addExcludedApp(name); name = ""; adding = false } })
        Pill(t("Exclude"), PillKind.PRIMARY, enabled = name.isNotBlank(), tag = "settings.exclude") { scope.launch { m.addExcludedApp(name); name = ""; adding = false } }
    }
    for (id in m.settings.excludedApps) Row(Modifier.padding(start = 26.dp, end = 14.dp, bottom = 9.dp).testTag("excluded.$id"), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        Txt(id, 13f, modifier = Modifier.weight(1f))
        Box(Modifier.clickable { scope.launch { m.removeExcludedApp(id) } }.semantics { contentDescription = f("Stop excluding %@", id) }.testTag("excluded.remove.$id")) { Ic(Icons.Filled.RemoveCircle, c.coral, 16.dp) }
    }
}

@Composable
private fun HotKeyRow(env: AppEnv) {
    val m = env.settings
    val c = Fave.colors
    val focus = remember { FocusRequester() }
    SRow(t("Shortcut"), t("Opens the quick panel from any app.")) {
        Box(Modifier.focusRequester(focus).focusable().onPreviewKeyEvent { e ->
            if (!m.isRecordingHotKey || e.type != KeyEventType.KeyDown) return@onPreviewKeyEvent false
            if (e.key == Key.Escape) { m.isRecordingHotKey = false; return@onPreviewKeyEvent true }
            val awt = e.key.nativeKeyCode
            HotKeyShortcut.fromKeyPress(awt, e.isCtrlPressed, e.isAltPressed, e.isShiftPressed, e.isMetaPressed)?.let { m.changeHotKey(it) }
            true
        }) {
            Pill(if (m.isRecordingHotKey) t("Type a shortcut…") else m.hotKey.display, if (m.isRecordingHotKey) PillKind.PRIMARY else PillKind.GHOST, tag = "settings.hotkey") {
                m.isRecordingHotKey = !m.isRecordingHotKey
                if (m.isRecordingHotKey) runCatching { focus.requestFocus() }
            }
        }
        if (m.hotKey != HotKeyShortcut.quickPanelDefault) Pill(t("Reset"), PillKind.TEXT, tag = "settings.hotkeyReset") { m.resetHotKey() }
    }
    m.hotKeyError?.let { Txt(it, 12f, color = c.danger, modifier = Modifier.padding(start = 14.dp, end = 14.dp, bottom = 10.dp).testTag("settings.hotkeyError")) }
}

@Composable
private fun Storage(env: AppEnv) {
    val m = env.settings
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    Group(t("Storage on this Mac")) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            val r = m.storage
            if (r != null) {
                val total = maxOf(1L, r.favoritesBytes + r.historyCacheBytes + r.trashBytes + r.partialBytes + r.databaseBytes)
                Bar(t("Favorites"), r.favoritesBytes, total, c.primary, t("Kept until you delete them"))
                Bar(t("History cache"), r.historyCacheBytes, maxOf(r.historyCacheLimitBytes, 1), c.sky, f("%@ of %@ · cleared after 7 days", Fmt.bytes(r.historyCacheBytes), Fmt.bytes(r.historyCacheLimitBytes)))
                Bar(t("Recently deleted"), r.trashBytes, total, c.coral, t("Freed after 30 days or when you empty it"))
                Bar(t("Transfers in progress"), r.partialBytes, total, c.tang, null)
                Bar(t("Database"), r.databaseBytes, total, c.mint, null)
            }
        }
        SDivider()
        SRow(t("Cleanup removes old History, expired cache and leftover temporary files. Favorites are never touched.")) {
            Pill(if (m.cleaning) t("Cleaning…") else t("Clean up now"), enabled = !m.cleaning, tag = "settings.cleanup") { scope.launch { m.runCleanup() } }
        }
    }
}

/** Activity log (docs/activity-log.md): export with the Save dialog, clear with a confirmation. */
@Composable
private fun ActivityLogGroup(env: AppEnv) {
    val m = env.settings
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Group(t("Activity log")) {
            SRow(Fmt.bytes(m.logBytes)) {
                Pill(t("Clear activity log"), PillKind.TEXT, tint = Fave.colors.danger, tag = "settings.clearLog") { m.requestClearLog() }
                Pill(t("Export activity log…"), tag = "settings.exportLog") { m.exportLog(env.services.desktop, env.devices.group.members.firstOrNull { it.isThisDevice }?.name ?: com.localpocket.windows.platform.Os.computerName()) }
            }
        }
        Txt(t("Records what you do in FaveShare and what it does, to help fix problems. Stays on this device until you share it. Never includes the content of your favorites."),
            11.5f, color = Fave.colors.muted, modifier = Modifier.padding(horizontal = 4.dp).testTag("settings.logFootnote"))
    }
}

@Composable
private fun Bar(title: String, bytes: Long, of: Long, tint: Color, note: String?) {
    val c = Fave.colors
    Column(verticalArrangement = Arrangement.spacedBy(5.dp)) {
        Row { Txt(title, 13f, modifier = Modifier.weight(1f)); Txt(Fmt.bytes(bytes), 13f, color = c.muted) }
        BoxWithConstraints(Modifier.fillMaxWidth().height(6.dp).background(c.line, CircleShape)) {
            val frac = minOf(1f, bytes.toFloat() / maxOf(of, 1).toFloat())
            Box(Modifier.width(maxOf(if (bytes > 0) 6.dp else 0.dp, maxWidth * frac)).fillMaxHeight().background(tint, CircleShape))
        }
        if (note != null) Txt(note, 11.5f, color = c.muted)
    }
}
