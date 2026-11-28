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
import com.localpocket.core.CoreError
import com.localpocket.core.StorageReport
import com.localpocket.core.TrashItem
import com.localpocket.shared.state.SubscriptionState
import com.localpocket.shared.theme.Fave
import kotlinx.coroutines.launch

/** Settings: language, subscription, clipboard, auto-download, storage, Recently Deleted, about. */
@Composable
fun SettingsScreen(model: AppModel) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    val platform = LocalPlatform.current
    var report by remember { mutableStateOf<StorageReport?>(null) }
    var cleaning by remember { mutableStateOf(false) }
    var page by remember { mutableStateOf<String?>(null) }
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
            NavRow(Icons.Outlined.Language, t("Language"), LanguagePrefs.choices.firstOrNull { it == platform.languageTag }?.let { if (it.isEmpty()) t("Follow system") else LanguagePrefs.nativeName(it) } ?: t("Follow system"), "settings.language") { page = "language" }
        }
        SubscriptionSection(model)
        Section(t("History"), t("FaveShare reads your latest copy once each time you open it, so iPhone may ask to allow paste. The Paste button in History never asks.")) {
            ToggleRow(Icons.Outlined.ContentPaste, t("Check clipboard when opening"), s.checkClipboardOnOpen, "settings.clipboard") { v -> model.updateSettings { it.copy(checkClipboardOnOpen = v) } }
        }
        Section(t("Clipboard"), t("What you copy shows up in History on your other devices, never on anyone else's. Images and files download only when you tap them there, and the downloaded copy is deleted after the time you pick.")) {
            ToggleRow(Icons.Outlined.Devices, t("Share with my devices"), s.clipboardSync, "settings.clipboardSync") { v -> model.updateSettings { it.copy(clipboardSync = v) } }
            Hairline()
            PickerRow(Icons.Outlined.Timer, t("Keep downloaded files"), listOf(10, 30, 60).map { it to tf("%lld minutes", it) }, s.clipFileMinutes, s.clipboardSync, "settings.clipMinutes") { v ->
                model.updateSettings { it.copy(clipFileMinutes = v) }
            }
        }
        Section(t("Files on this iPhone"), t("Bigger files arrive as a preview and download when you open them or turn on Keep offline. Downloads use Wi-Fi only.")) {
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
                scope.launch {
                    cleaning = true
                    try { model.core.runMaintenance(); model.show(t("Cleaned up")) } catch (e: CoreError) { model.showError(e) }
                    report = runCatching { model.core.storageReport() }.getOrNull()
                    cleaning = false
                }
            }
            Hairline()
            NavRow(Icons.Outlined.Delete, t("Recently Deleted"), null, "settings.trash") { page = "trash" }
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
private fun ToggleRow(icon: ImageVector, label: String, value: Boolean, tag: String, onChange: (Boolean) -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Icon(icon, null, tint = Fave.colors.primary)
        Txt(label, Ty.body, modifier = Modifier.weight(1f))
        Switch(value, onChange, Modifier.testTag(tag), colors = SwitchDefaults.colors(checkedTrackColor = Fave.colors.primary))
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

/** Settings › Subscription (hidden on unlocked builds). */
@Composable
private fun SubscriptionSection(model: AppModel) {
    val sub = model.subscription
    if (sub.alwaysUnlocked) return
    val platform = LocalPlatform.current
    val scope = rememberCoroutineScope()
    val state by sub.state.collectAsState()
    var restoring by remember { mutableStateOf(false) }
    Section(t("Subscription"), t("One subscription covers your iPhone and Mac, after a free first month. Without it your favorites stay viewable and shareable; saving new ones and syncing are paused.")) {
        Row { Txt(t("Status"), Ty.body, modifier = Modifier.weight(1f)); Txt(statusText(state), Ty.body, Fave.colors.muted, Modifier.testTag("subscription.status")) }
        Hairline()
        if (state is SubscriptionState.State.Active) NavRow(Icons.Outlined.ManageAccounts, t("Manage Subscription"), null, "subscription.manage", chevron = false) { platform.manageSubscription() }
        else NavRow(Icons.Outlined.Star, t("Start Free Month"), null, "subscription.start", chevron = false) { model.showPaywall = true }
        Hairline()
        NavRow(Icons.Outlined.Restore, if (restoring) t("Restoring…") else t("Restore Purchases"), null, "subscription.restore", chevron = false, enabled = !restoring) {
            scope.launch { restoring = true; sub.restore(); restoring = false }
        }
        ReviewCodeButton(model)
    }
}

/** Play reviewers can't buy or start trials: a low-key button for the code built into the release. */
@Composable
fun ReviewCodeButton(model: AppModel) {
    val review = model.subscription.review ?: return
    val state by model.subscription.state.collectAsState()
    if (!review.enabled || state is SubscriptionState.State.Active || state is SubscriptionState.State.Review) return
    var open by remember { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.Center) {
        TextButton({ open = true }, Modifier.testTag("review.open")) { Text(t("Have a review code?"), style = Ty.foot, color = Fave.colors.muted) }
    }
    if (open) ReviewCodeDialog(model) { open = false }
}

@Composable
private fun ReviewCodeDialog(model: AppModel, onDismiss: () -> Unit) {
    val scope = rememberCoroutineScope()
    var code by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    AlertDialog(onDismiss, containerColor = Fave.colors.surface, title = { Txt(t("Review code"), Ty.headline) },
        text = { Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Field(code, { code = it; error = null }, t("Review code"), tag = "review.field", mono = true, capitalizeChars = true, autoCorrect = false)
            error?.let { Txt(it, Ty.foot, Fave.colors.danger, Modifier.testTag("review.error")) }
        } },
        confirmButton = { TextButton({
            scope.launch {
                when (model.subscription.submitReviewCode(code)) {
                    is com.localpocket.shared.state.ReviewUnlock.Result.Unlocked -> onDismiss()
                    is com.localpocket.shared.state.ReviewUnlock.Result.LockedOut -> error = t("Too many tries. Try again in a minute.")
                    else -> error = t("That code didn't work.")
                }
            }
        }, Modifier.testTag("review.ok")) { Text(t("Unlock"), color = Fave.colors.primary, style = Ty.subSemi) } },
        dismissButton = { TextButton(onDismiss) { Text(t("Cancel"), color = Fave.colors.primary, style = Ty.sub) } })
}

fun statusText(s: SubscriptionState.State): String = when (s) {
    SubscriptionState.State.Checking -> t("Checking…")
    SubscriptionState.State.Inactive -> t("Not subscribed")
    is SubscriptionState.State.Review -> tf("Unlocked for review until %@", java.text.DateFormat.getDateInstance(java.text.DateFormat.MEDIUM).apply { timeZone = java.util.TimeZone.getTimeZone("UTC") }.format(java.util.Date(s.untilMs)))
    is SubscriptionState.State.Active -> {
        val d = s.expiresAtMs?.let { java.text.DateFormat.getDateInstance(java.text.DateFormat.MEDIUM).format(java.util.Date(it)) }
        when {
            s.inTrial && d != null -> tf("Free month until %@", d)
            s.inTrial -> t("Free month")
            d != null -> tf("Renews %@", d)
            else -> t("Subscribed")
        }
    }
}

/** The subscription screen: offer, price from Google Play, Subscribe, Restore, Terms and Privacy. */
@Composable
fun PaywallSheet(model: AppModel, onDismiss: () -> Unit) {
    val c = Fave.colors
    val platform = LocalPlatform.current
    val scope = rememberCoroutineScope()
    val state by model.subscription.state.collectAsState()
    LaunchedEffect(state) { if (state is SubscriptionState.State.Active || state is SubscriptionState.State.Review) onDismiss() }
    FaveSheet(onDismiss, full = true) {
        Column(Modifier.fillMaxWidth().testTag("paywall"), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(14.dp)) {
            Icon(Icons.Filled.Collections, null, Modifier.size(52.dp), tint = c.primary)
            Txt(t("Save once. Share anywhere."), Ty.title2)
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Point(Icons.Filled.AddCircle, t("Save photos, videos, files and replies"))
                Point(Icons.Filled.Sync, t("Sync your Mac and iPhone over your Wi-Fi"))
                Point(Icons.Filled.Lock, t("No account, no cloud, end-to-end encrypted"))
            }
            Txt(t("Try it free for a month. Cancel anytime in Settings."), Ty.foot, c.muted)
            platform.priceText?.let { Txt(tf("1 month free, then %@ a month", it), Ty.subSemi) }
        }
        BigButton(t("Start Free Month"), { scope.launch { if (!platform.buy()) model.show(t("Google Play isn't available right now. Try again later."), com.localpocket.android.model.ToastTone.WARN) } }, tag = "paywall.buy")
        LinkButton(t("Restore Purchases"), { scope.launch { model.subscription.restore() } }, tag = "paywall.restore")
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.Center) {
            TextButton({ platform.openUrl("https://play.google.com/about/play-terms/") }) { Text(t("Terms of Use"), style = Ty.foot, color = c.muted) }
            TextButton({ platform.openUrl(SubscriptionState.PRIVACY_URL) }) { Text(t("Privacy Policy"), style = Ty.foot, color = c.muted) }
        }
        ReviewCodeButton(model)
    }
}

@Composable
private fun Point(icon: ImageVector, text: String) = Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
    Icon(icon, null, Modifier.size(18.dp), tint = Fave.colors.primary); Txt(text, Ty.sub)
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
                    Row(Modifier.fillMaxWidth().heightIn(min = 44.dp).clickable { platform.setLanguage(tag); onBack() }.padding(horizontal = 10.dp).testTag("language.${tag.ifEmpty { "system" }}"),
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
                        PillButton(t("Restore"), { scope.launch { runCatching { model.core.restore(listOf(tr.id)) }; model.show(t("Restored on all your devices")) } }, tag = "trash.restore")
                        IconButton({ purging = tr }, Modifier.testTag("trash.purge")) { Icon(Icons.Outlined.DeleteForever, t("Delete now"), tint = c.danger) }
                    }
                }
            }
        }
    }
    purging?.let { tr ->
        ConfirmDialog(tf("Delete “%@” for good?", tr.title), t("This can't be undone."), t("Delete on all devices"), { scope.launch { runCatching { model.core.purge(listOf(tr.id)) } } }, { purging = null })
    }
}
