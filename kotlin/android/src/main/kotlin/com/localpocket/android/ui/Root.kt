package com.localpocket.android.ui

import androidx.activity.compose.BackHandler
import androidx.compose.animation.*
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import com.localpocket.android.l10n.t
import com.localpocket.android.model.AppModel
import com.localpocket.android.model.AppTab
import com.localpocket.android.model.ToastTone
import com.localpocket.shared.theme.Fave
import com.localpocket.shared.theme.FaveTheme

/** What screens need from Android (pickers, share, clipboard, camera) — fakes in UI tests. */
interface Platform {
    fun copyText(text: String)
    /** Copies a favorite's file (as a content URI) to the clipboard. */
    fun copyFile(path: String, filename: String?, mime: String?)
    fun shareText(text: String)
    fun shareFile(path: String, filename: String?, mime: String?)
    /**
     * One share sheet for several History clips ([com.localpocket.core.ClipSharePlan]): the text
     * (null = none) and the files, each under its name. One text alone or one file alone go
     * through [shareText] / [shareFile].
     */
    fun shareMany(text: String?, files: List<SharedFile>) {
        when {
            files.isEmpty() -> text?.let(::shareText)
            files.size == 1 && text == null -> files[0].let { shareFile(it.path, it.filename, it.mime) }
        }
    }
    /** Opens a file in another app (PDF, documents); false when no app can. */
    fun viewFile(path: String, filename: String?, mime: String?): Boolean
    fun openUrl(url: String)
    fun pickPhotos(onPicked: (List<String>) -> Unit)
    fun pickFiles(onPicked: (List<String>) -> Unit)
    fun readClipboard(): com.localpocket.android.platform.PastedContent?
    fun openAppSettings()
    fun setLanguage(tag: String)
    val languageTag: String
    val versionName: String
}

/** A file to share: where it is here, the name the other app sees, its type. */
data class SharedFile(val path: String, val filename: String?, val mime: String?)

val LocalPlatform = staticCompositionLocalOf<Platform> { error("no platform") }

@Composable
fun FaveRoot(model: AppModel, platform: Platform) {
    val dark = androidx.compose.foundation.isSystemInDarkTheme()
    SystemBarIcons(dark)
    FaveTheme(dark = dark) {
        CompositionLocalProvider(LocalPlatform provides platform) {
            Box(Modifier.fillMaxSize().background(Fave.colors.bg)) {
                AnimatedContent(model.onboarding, label = "root") { entry ->
                    if (entry != null) OnboardingFlow(model, entry) else MainTabs(model)
                }
                ToastLayer(model)
            }
            model.incomingInvite?.let { LogScreen("Invitation prompt"); InvitePromptSheet(model, it) }
            model.outgoing?.let { LogScreen("Inviting sheet"); InvitingSheet(model, it) }
            model.incomingJoin?.let { LogScreen("Join request prompt"); JoinRequestPromptSheet(model, it) }
            model.outgoingJoin?.let { LogScreen("Asking to join sheet"); AskingToJoinSheet(model, it) }
            val depth = model.favoritesPath.size
            LaunchedEffect(depth) { if (depth > 0) com.localpocket.core.ActivityLog.screen("Favorite detail ${model.favoritesPath.last().take(8)}") }
        }
    }
}

/**
 * Status- and navigation-bar icons follow the theme the screens are drawn with: dark icons on the
 * light background, light icons in dark mode. The app draws edge to edge, so without this the
 * icons kept the window default (white) and vanished on the light Favorites background.
 */
@Composable
fun SystemBarIcons(dark: Boolean) {
    val view = androidx.compose.ui.platform.LocalView.current
    if (view.isInEditMode) return
    val window = view.context.findActivity()?.window ?: return
    DisposableEffect(window, dark) {
        androidx.core.view.WindowInsetsControllerCompat(window, view).run {
            isAppearanceLightStatusBars = !dark
            isAppearanceLightNavigationBars = !dark
        }
        onDispose {}
    }
}

private tailrec fun android.content.Context.findActivity(): android.app.Activity? = when (this) {
    is android.app.Activity -> this
    is android.content.ContextWrapper -> baseContext.findActivity()
    else -> null
}

@Composable
fun MainTabs(model: AppModel) {
    val c = Fave.colors
    Scaffold(
        containerColor = c.bg,
        bottomBar = {
            if (model.favoritesPath.isEmpty() || model.tab != AppTab.FAVORITES) NavigationBar(containerColor = c.surface, tonalElevation = 0.dp) {
                fun item(tab: AppTab, label: String, icon: ImageVector, tag: String): @Composable RowScope.() -> Unit = {
                    NavigationBarItem(model.tab == tab, { if (model.tab == tab && tab == AppTab.FAVORITES) model.favoritesPath.clear(); model.tab = tab },
                        { Icon(icon, null) }, Modifier.testTag(tag), label = { Text(label) },
                        colors = NavigationBarItemDefaults.colors(selectedIconColor = c.primary, selectedTextColor = c.primary, indicatorColor = c.primarySoft,
                            unselectedIconColor = c.muted, unselectedTextColor = c.muted))
                }
                item(AppTab.FAVORITES, t("Favorites"), Icons.Filled.Star, "tab.favorites")()
                item(AppTab.HISTORY, t("History"), Icons.Filled.Schedule, "tab.history")()
                item(AppTab.DEVICES, t("Devices"), Icons.Filled.Devices, "tab.devices")()
                item(AppTab.SETTINGS, t("Settings"), Icons.Filled.Settings, "tab.settings")()
            }
        },
    ) { pad ->
        Box(Modifier.padding(pad).consumeWindowInsets(pad)) {
            when (model.tab) {
                AppTab.FAVORITES -> FavoritesTab(model)
                AppTab.HISTORY -> HistoryScreen(model)
                AppTab.DEVICES -> DevicesScreen(model)
                AppTab.SETTINGS -> SettingsScreen(model)
            }
        }
    }
    BackHandler(model.tab != AppTab.FAVORITES && model.favoritesPath.isEmpty()) { model.tab = AppTab.FAVORITES }
}

/** Top toast, ink background, opposite-appearance content. */
@Composable
fun ToastLayer(model: AppModel) {
    val c = Fave.colors
    Box(Modifier.fillMaxWidth().statusBarsPadding().padding(top = 4.dp)) {
        AnimatedVisibility(model.toast != null, enter = slideInVertically { -it } + fadeIn(), exit = slideOutVertically { -it } + fadeOut()) {
            val toast = model.toast ?: return@AnimatedVisibility
            val inverse = if (c.isDark) com.localpocket.shared.theme.FaveColors.Light else com.localpocket.shared.theme.FaveColors.Dark
            val tint = when (toast.tone) {
                ToastTone.OK -> inverse.mint; ToastTone.SUN -> inverse.sun; ToastTone.WARN -> inverse.tang
                ToastTone.ERROR -> inverse.coral; ToastTone.INFO -> inverse.sky; ToastTone.MUTED -> inverse.muted
            }
            val icon = when (toast.tone) {
                ToastTone.OK -> Icons.Filled.CheckCircle; ToastTone.SUN -> Icons.Filled.Star; ToastTone.WARN -> Icons.Filled.Warning
                ToastTone.ERROR -> Icons.Filled.Error; ToastTone.INFO -> Icons.Filled.Info; ToastTone.MUTED -> Icons.Filled.Info
            }
            Row(Modifier.padding(horizontal = 14.dp).fillMaxWidth().shadow(16.dp, RadiusL).background(c.ink, RadiusL)
                .clickable { if (toast.action == null) model.toast = null }.padding(horizontal = 16.dp, vertical = 10.dp).testTag("toast"),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Icon(icon, null, tint = tint)
                Txt(toast.message, Ty.sub.copy(fontWeight = androidx.compose.ui.text.font.FontWeight.Medium), inverse.ink, Modifier.weight(1f).testTag("toast.text"))
                if (toast.actionTitle != null && toast.action != null) {
                    TextButton({ toast.action.invoke(); model.toast = null }, Modifier.testTag("toast.action")) { Text(toast.actionTitle, color = c.primaryOnInk, style = Ty.subSemi) }
                }
            }
        }
    }
}

/** Writes "screen <name>" to the activity log once when this enters the composition. */
@Composable
fun LogScreen(name: String) {
    LaunchedEffect(name) { com.localpocket.core.ActivityLog.screen(name) }
}

/** Shown when the library can't be opened. */
@Composable
fun StartupErrorView(message: String, retry: () -> Unit) {
    LogScreen("Startup error")
    LaunchedEffect(message) { com.localpocket.core.ActivityLog.error("error", "Library couldn't open: $message") }
    val dark = androidx.compose.foundation.isSystemInDarkTheme()
    SystemBarIcons(dark)
    FaveTheme(dark = dark) {
        Column(Modifier.fillMaxSize().background(Fave.colors.bg).padding(28.dp), verticalArrangement = Arrangement.spacedBy(16.dp, Alignment.CenterVertically),
            horizontalAlignment = Alignment.CenterHorizontally) {
            LogoMark(64.dp)
            Txt(t("FaveShare couldn't open your library"), Ty.title2)
            Txt(message, Ty.sub, Fave.colors.muted)
            BigButton(t("Try again"), { com.localpocket.core.ActivityLog.ui("Try again (startup)"); retry() })
        }
    }
}

@Suppress("unused") private val keepColor = Color.Unspecified
