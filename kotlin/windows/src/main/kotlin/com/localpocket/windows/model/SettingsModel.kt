package com.localpocket.windows.model

import com.localpocket.core.ActivityLog
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.localpocket.core.FaveCore
import com.localpocket.core.FavoriteQuery
import com.localpocket.core.FavoriteSummary
import com.localpocket.core.Settings
import com.localpocket.core.StorageReport
import com.localpocket.windows.f
import com.localpocket.windows.platform.AppPrefs
import com.localpocket.windows.platform.HotKeyShortcut
import com.localpocket.windows.platform.StartAtLogin
import com.localpocket.windows.t
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** Settings window and the Settings screen (the Mac's SettingsModel). */
class SettingsModel(
    private val core: FaveCore,
    private val toasts: Toasts,
    private val prefs: AppPrefs,
    private val login: StartAtLogin,
) {
    var onChange: () -> Unit = {}
    /** Registers the hotkey; false when another app has it. */
    var applyHotKey: (HotKeyShortcut) -> Boolean = { true }

    var settings by mutableStateOf(Settings()); private set
    var storage by mutableStateOf<StorageReport?>(null); private set
    var loginOn by mutableStateOf(false); private set
    var hotKey by mutableStateOf(prefs.get(AppPrefs.HOTKEY)?.let { HotKeyShortcut.parse(it) } ?: HotKeyShortcut.quickPanelDefault); private set
    var hotKeyError by mutableStateOf<String?>(null); private set
    var isRecordingHotKey by mutableStateOf(false)
    var cleaning by mutableStateOf(false); private set
    /** Activity log size on disk (Settings › Activity log). */
    var logBytes by mutableStateOf(0L); private set
    var confirmClearLog by mutableStateOf(false)
    var language by mutableStateOf(prefs.get(AppPrefs.LANGUAGE) ?: "system"); private set
    val languageAtLaunch = language

    companion object {
        val retentionChoices = listOf(1, 7, 30, 90, 0)
        val cacheChoices = listOf(200, 500, 1024, 2048)
        val clipFileChoices = listOf(10, 30, 60)

        fun retentionLabel(days: Int) = when (days) {
            0 -> t("Forever")
            1 -> t("1 day")
            else -> f("%lld days", days)
        }
        fun cacheLabel(mb: Int) = Fmt.bytes(mb.toLong() * 1_048_576)

        /** The 21 app languages with their own names ("system" = follow Windows). */
        val languages = listOf(
            "system" to "", "en" to "English", "ar" to "العربية", "de" to "Deutsch", "es" to "Español", "fr" to "Français",
            "hi" to "हिन्दी", "id" to "Bahasa Indonesia", "it" to "Italiano", "ja" to "日本語", "ko" to "한국어", "ms" to "Bahasa Melayu",
            "nl" to "Nederlands", "pl" to "Polski", "pt-BR" to "Português (Brasil)", "ru" to "Русский", "th" to "ไทย", "tr" to "Türkçe",
            "uk" to "Українська", "vi" to "Tiếng Việt", "zh-Hans" to "简体中文", "zh-Hant" to "繁體中文",
        )
    }

    fun refreshLog() { logBytes = ActivityLog.info()?.totalBytes ?: 0L }

    /** "Export activity log…": Save dialog, default `FaveShare-log-<device>-<YYYY-MM-DD-HHmm>.txt`. */
    fun exportLog(desktop: com.localpocket.windows.platform.DesktopActions, deviceName: String): java.io.File? {
        ActivityLog.ui("Export activity log…")
        val target = desktop.saveAs(t("Export activity log…"), ActivityLog.exportFileName(deviceName))
        if (target == null) { ActivityLog.ui("Export activity log cancelled"); return null }
        val out = ActivityLog.export(target.absoluteFile.parentFile, target.name)
        refreshLog()
        if (out == null || !out.exists()) { toasts.show(t("Couldn't export the activity log."), Toasts.Style.ERROR); return null }
        toasts.show(f("Saved “%@”", out.name), Toasts.Style.SUCCESS)
        return out
    }

    fun requestClearLog() { ActivityLog.ui("Clear activity log…"); confirmClearLog = true }

    fun clearLog() {
        confirmClearLog = false
        ActivityLog.ui("Clear activity log confirmed")
        ActivityLog.clear()
        refreshLog()
        toasts.show(t("Activity log cleared"), Toasts.Style.SUCCESS)
    }

    suspend fun refresh() {
        refreshLog()
        runCatching { core.settings() }.getOrNull()?.let { settings = it }
        storage = runCatching { core.storageReport() }.getOrNull()
        loginOn = login.isOn
    }

    suspend fun update(change: (Settings) -> Settings) {
        val s = change(settings)
        if (s == settings) return
        ActivityLog.settingsDiff(settings, s).forEach { ActivityLog.ui("Setting $it") }
        settings = s
        try { core.updateSettings(s) } catch (e: Exception) { toasts.show(e) }
        onChange()
    }

    fun setLogin(on: Boolean) {
        ActivityLog.ui("Setting start at login: $on")
        if (!login.set(on)) toasts.show(t("Windows didn't allow that. Try again from the installed app."), Toasts.Style.WARNING)
        loginOn = login.isOn
    }

    fun changeHotKey(s: HotKeyShortcut) {
        ActivityLog.ui("Setting quick panel shortcut: ${s.display}")
        isRecordingHotKey = false
        if (applyHotKey(s)) {
            hotKey = s
            hotKeyError = null
            prefs.set(AppPrefs.HOTKEY, s.display)
        } else {
            hotKeyError = f("%@ is used by another app. Try a different shortcut.", s.display)
            applyHotKey(hotKey)
        }
    }

    fun resetHotKey() = changeHotKey(HotKeyShortcut.quickPanelDefault)

    suspend fun addExcludedApp(name: String) {
        val n = name.trim().substringAfterLast('\\').substringAfterLast('/')
        if (n.isEmpty()) return
        val exe = if (n.lowercase().endsWith(".exe")) n else "$n.exe"
        update { s -> if (s.excludedApps.any { it.equals(exe, true) }) s else s.copy(excludedApps = s.excludedApps + exe) }
    }

    suspend fun removeExcludedApp(id: String) = update { it.copy(excludedApps = it.excludedApps - id) }

    suspend fun runCleanup() {
        ActivityLog.ui("Clean up now")
        cleaning = true
        try {
            core.runMaintenance()
            storage = runCatching { core.storageReport() }.getOrNull()
            toasts.show(t("Cleaned up. Favorites were not touched."), Toasts.Style.SUCCESS)
        } catch (e: Exception) { toasts.show(e) } finally { cleaning = false }
    }

    fun changeLanguage(code: String) {
        ActivityLog.ui("Language set to ${code.ifEmpty { "system" }}")
        language = code
        prefs.set(AppPrefs.LANGUAGE, if (code == "system") null else code)
    }
}

/** The quick panel's search and keyboard (the Mac's QuickPanelModel). */
class QuickPanelModel(private val core: FaveCore, private val scope: CoroutineScope) {
    companion object { const val MAX_RESULTS = 8 }

    enum class Key { UP, DOWN, ENTER, ESCAPE }
    sealed interface Outcome {
        data object None : Outcome
        data object Moved : Outcome
        data class Pick(val item: FavoriteSummary) : Outcome
        data object Close : Outcome
    }

    var query by mutableStateOf(""); private set
    var results by mutableStateOf<List<FavoriteSummary>>(emptyList()); private set
    var index by mutableStateOf(0)
    var presentation by mutableStateOf(0); private set
    private var job: Job? = null

    val selected: FavoriteSummary? get() = results.getOrNull(index)

    fun updateQuery(q: String) {
        if (q == query) return
        query = q
        index = 0
        schedule(true)
    }

    fun handle(key: Key): Outcome = when (key) {
        Key.UP -> if (results.isEmpty()) Outcome.None else { index = maxOf(0, index - 1); Outcome.Moved }
        Key.DOWN -> if (results.isEmpty()) Outcome.None else { index = minOf(results.size - 1, index + 1); Outcome.Moved }
        Key.ENTER -> selected?.let { Outcome.Pick(it) } ?: Outcome.None
        Key.ESCAPE -> Outcome.Close
    }

    fun prepare() {
        presentation++
        if (query.isNotEmpty()) query = "" else index = 0
        index = 0
        schedule(false)
    }

    suspend fun search() {
        val q = query
        val page = runCatching { core.favorites(FavoriteQuery(text = q.trim(), limit = MAX_RESULTS)) }.getOrNull() ?: return
        if (q != query) return
        results = page
        index = minOf(index, maxOf(0, page.size - 1))
    }

    private fun schedule(delayed: Boolean) {
        job?.cancel()
        job = scope.launch { if (delayed) delay(60); search() }
    }
}
