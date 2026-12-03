package com.localpocket.android

import android.app.Application
import android.os.Build
import android.provider.Settings as SysSettings
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner
import com.localpocket.android.l10n.Tr
import com.localpocket.android.model.AppModel
import com.localpocket.android.model.DeviceNames
import com.localpocket.android.platform.*
import com.localpocket.core.ActivityLog
import com.localpocket.core.CoreError
import com.localpocket.core.DeviceKind
import com.localpocket.core.MemorySecretStore
import com.localpocket.core.RustFaveCore
import com.localpocket.shared.Strings
import com.localpocket.shared.state.SubscriptionState
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import java.io.File

/** Everything that lives as long as the process: the core, the coordinator, the app model. */
class AppHolder(
    val core: RustFaveCore,
    val coordinator: SyncCoordinator,
    val model: AppModel,
    val thumbnails: ThumbnailService,
    val clipboard: ClipboardAccess,
)

/**
 * The Application owns the core (not the activity, design §4), so rotation and the share
 * activity reuse it, and WorkManager jobs find it. Starts lazily on first use.
 */
class FaveApp : Application() {
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    @Volatile var holder: AppHolder? = null; private set
    @Volatile var startError: String? = null; private set

    /** Test hook: launch options (fresh data dir, forced onboarding, mock). */
    var options: LaunchOptions = LaunchOptions()

    override fun onCreate() {
        super.onCreate()
        LanguagePrefs.apply(this)
        runBlocking { runCatching { Strings.installCoreTranslations(mac = false) } }
        Tr.install(LanguagePrefs.effectiveLocale(this))
        startActivityLog()
        ProcessLifecycleOwner.get().lifecycle.addObserver(object : DefaultLifecycleObserver {
            override fun onStart(owner: LifecycleOwner) { ActivityLog.info("life", "foreground"); scope.launch { holder?.let { h -> h.coordinator.enterForeground(); h.model.didBecomeActive() } } }
            override fun onStop(owner: LifecycleOwner) {
                ActivityLog.info("life", "background")
                val h = holder ?: return
                h.model.didEnterBackground()
                scope.launch { h.coordinator.enterBackground() }
                BackgroundSync.finishInFlight(this@FaveApp)
                BackgroundSync.schedulePeriodic(this@FaveApp)
            }
        })
    }

    /** The activity log folder (docs/activity-log.md): `<filesDir>/logs`. */
    val logDir: File get() = File(filesDir, "logs")

    /** Starts the activity log before the core (process "app"; the share card runs in this process too). */
    fun startActivityLog() {
        if (ActivityLog.isStarted) return
        val ok = ActivityLog.start(logDir, ActivityLog.header(headerInfo()))
        if (ok) ActivityLog.info("start", "FaveShare started (process app)")
    }

    fun headerInfo(): ActivityLog.HeaderInfo {
        val model = listOfNotNull(Build.MANUFACTURER?.takeIf { it.isNotBlank() }, Build.MODEL).joinToString(" ").ifEmpty { "Android" }
        val name = runCatching { SysSettings.Global.getString(contentResolver, SysSettings.Global.DEVICE_NAME) }.getOrNull() ?: Build.MODEL ?: "Android"
        return ActivityLog.HeaderInfo(BuildConfig.VERSION_NAME, BuildConfig.VERSION_CODE.toString(), if (BuildConfig.DEBUG) "Android debug" else "Android",
            "Android", "${Build.VERSION.RELEASE} (API ${Build.VERSION.SDK_INT})", model, name,
            LanguagePrefs.effectiveLocale(this))
    }

    val libraryDir: File get() = if (options.freshData) File(cacheDir, "LocalPocket-fresh") else File(noBackupFilesDir, "LocalPocket")

    /** Starts the core once. Returns null (and sets [startError]) when the library can't be opened. */
    @Synchronized
    fun ensureStarted(): AppHolder? {
        holder?.let { return it }
        startActivityLog()
        return try {
            val model = Build.MODEL ?: "Android"
            val name = options.deviceName ?: DeviceNames.initial(runCatching { SysSettings.Global.getString(contentResolver, SysSettings.Global.DEVICE_NAME) }.getOrNull(), model)
            if (options.freshData) libraryDir.deleteRecursively()
            val secrets = if (options.freshData) MemorySecretStore() else KeystoreSecretStore(File(noBackupFilesDir, "secrets"))
            val core = RustFaveCore.start(libraryDir, name, DeviceKind.ANDROID, secrets, RustFaveCore.Profile.PHONE,
                RustFaveCore.Options(listenPort = options.listenPort, modelName = model))
            val coordinator = SyncCoordinator(core, scope, AndroidNetworkMonitor(this), NsdAdvertiser(this), NsdBrowser(this))
            // Android is free, like Windows (design D12): no store, always unlocked.
            val sub = freeSubscription()
            val clipboard = ClipboardAccess(this)
            val thumbs = ThumbnailService(core, scope)
            val app = AppModel(core, scope, coordinator, sub,
                readClipboardIfChanged = if (options.noClipboardCheck) null else { skip -> clipboard.readIfChanged(skip) },
                attachClipThumbnail = { id -> ClipThumbs.attach(core, id) },
                afterImport = { thumbs.backfill() },
                modelName = model,
                writeSentToClipboard = { plan -> SentClipboard.write(this, clipboard, plan) })
            sub.start(scope)
            coordinator.start()
            thumbs.backfill()
            for ((h, p) in options.staticPeers) scope.launch { runCatching { core.addPeer(h, p) } }
            if (BuildConfig.DEBUG && options.xpAgent) {
                // Cross-platform test agent (scripts/xp/): commands arrive in files/xp via `adb exec-in run-as`.
                com.localpocket.shared.xp.XpAgent(File(filesDir, "xp"), core, "android", scope, onChange = { app.reloadAll() }).start()
            }
            AppHolder(core, coordinator, app, thumbs, clipboard).also { holder = it; startError = null }
        } catch (e: CoreError) {
            startError = e.message; ActivityLog.error("start", "Core didn't start: ${e.message}"); null
        } catch (e: Throwable) {
            startError = e.message ?: e.toString(); ActivityLog.error("start", "Core didn't start: $startError"); null
        }
    }

    /** Tests: stop the core and forget it, so the next ensureStarted() opens the library again. */
    @Synchronized
    fun shutdownForTests() {
        val h = holder ?: return
        h.coordinator.shutdown()
        runBlocking { h.core.shutdown() }
        holder = null
    }
}

/**
 * Writes a "Send to …" arrival (and a clip just copied on my computer, [com.localpocket.android.model.DesktopClipboard]) to the clipboard exactly like History's Copy (MainActivity's
 * copyText / copyFile): text as plain text, files as content URIs of a named copy.
 */
object SentClipboard {
    fun write(context: android.content.Context, clipboard: ClipboardAccess, plan: com.localpocket.shared.state.SentItems.Plan): Boolean = when (plan) {
        is com.localpocket.shared.state.SentItems.Plan.Text -> { clipboard.copyText(plan.text); true }
        is com.localpocket.shared.state.SentItems.Plan.Picture -> {
            val f = ShareOut.namedCopy(context, plan.path, plan.name)
            clipboard.copyUri(ShareOut.uri(context, f), f.name); true
        }
        is com.localpocket.shared.state.SentItems.Plan.Files -> {
            val uris = plan.files.map { r -> ShareOut.namedCopy(context, r.path, r.name).let { f -> ShareOut.uri(context, f) to f.name } }
            // One file: its name is the label (what paste targets show); several: the app name.
            clipboard.copyUris(uris, uris.singleOrNull()?.second ?: "FaveShare"); true
        }
        com.localpocket.shared.state.SentItems.Plan.Nothing -> false
    }
}

/** Android is free (design D12): the same always-unlocked state Windows uses, no store behind it. */
fun freeSubscription(): SubscriptionState = SubscriptionState(alwaysUnlocked = true)

/** Launch options for tests and screenshots (intent extras on MainActivity, or set by instrumentation). */
data class LaunchOptions(
    val freshData: Boolean = false,
    val forceOnboarding: Boolean = false,
    val noClipboardCheck: Boolean = false,
    val listenPort: Int? = null,
    val staticPeers: List<Pair<String, Int>> = emptyList(),
    /** Debug: run the cross-platform test agent on `files/xp` (`--ez lp.xp true`). */
    val xpAgent: Boolean = false,
    /** Debug: device name instead of the system one (`--es lp.name ...`). */
    val deviceName: String? = null,
)
