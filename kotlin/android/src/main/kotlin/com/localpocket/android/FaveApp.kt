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
    val billing: PlayBilling?,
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
        ProcessLifecycleOwner.get().lifecycle.addObserver(object : DefaultLifecycleObserver {
            override fun onStart(owner: LifecycleOwner) { scope.launch { holder?.let { h -> h.coordinator.enterForeground(); h.model.didBecomeActive() } } }
            override fun onStop(owner: LifecycleOwner) {
                val h = holder ?: return
                scope.launch { h.coordinator.enterBackground() }
                BackgroundSync.finishInFlight(this@FaveApp)
                BackgroundSync.schedulePeriodic(this@FaveApp)
            }
        })
    }

    val libraryDir: File get() = if (options.freshData) File(cacheDir, "LocalPocket-fresh") else File(noBackupFilesDir, "LocalPocket")

    /** Starts the core once. Returns null (and sets [startError]) when the library can't be opened. */
    @Synchronized
    fun ensureStarted(): AppHolder? {
        holder?.let { return it }
        return try {
            val model = Build.MODEL ?: "Android"
            val name = options.deviceName ?: DeviceNames.initial(runCatching { SysSettings.Global.getString(contentResolver, SysSettings.Global.DEVICE_NAME) }.getOrNull(), model)
            if (options.freshData) libraryDir.deleteRecursively()
            val secrets = if (options.freshData) MemorySecretStore() else KeystoreSecretStore(File(noBackupFilesDir, "secrets"))
            val core = RustFaveCore.start(libraryDir, name, DeviceKind.ANDROID, secrets, RustFaveCore.Profile.PHONE,
                RustFaveCore.Options(listenPort = options.listenPort, modelName = model))
            val coordinator = SyncCoordinator(core, scope, AndroidNetworkMonitor(this), NsdAdvertiser(this), NsdBrowser(this))
            val unlocked = BuildConfig.LP_UNLOCKED || options.unlocked
            val billing = if (unlocked) null else PlayBilling(this)
            val sub = SubscriptionState(alwaysUnlocked = unlocked && options.subscription == null, forced = SubscriptionState.forcedState(options.subscription), billing = billing,
                review = if (unlocked) null else com.localpocket.shared.state.ReviewUnlock(BuildConfig.LP_REVIEW_CODE, BuildConfig.LP_REVIEW_UNTIL, com.localpocket.android.platform.ReviewPrefs(this)))
            val clipboard = ClipboardAccess(this)
            val thumbs = ThumbnailService(core, scope)
            val app = AppModel(core, scope, coordinator, sub,
                readClipboardIfChanged = if (options.noClipboardCheck) null else { skip -> clipboard.readIfChanged(skip) },
                attachClipThumbnail = { id -> ClipThumbs.attach(core, id) },
                afterImport = { thumbs.backfill() },
                modelName = model)
            sub.start(scope)
            coordinator.start()
            scope.launch {
                sub.state.collect { coordinator.syncEntitled = sub.allowsPaidFeatures }
            }
            thumbs.backfill()
            for ((h, p) in options.staticPeers) scope.launch { runCatching { core.addPeer(h, p) } }
            if (BuildConfig.DEBUG && options.xpAgent) {
                // Cross-platform test agent (scripts/xp/): commands arrive in files/xp via `adb exec-in run-as`.
                com.localpocket.shared.xp.XpAgent(File(filesDir, "xp"), core, "android", scope, onChange = { app.reloadAll() }).start()
            }
            AppHolder(core, coordinator, app, thumbs, billing, clipboard).also { holder = it; startError = null }
        } catch (e: CoreError) {
            startError = e.message; null
        } catch (e: Throwable) {
            startError = e.message ?: e.toString(); null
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

/** Launch options for tests and screenshots (intent extras on MainActivity, or set by instrumentation). */
data class LaunchOptions(
    val freshData: Boolean = false,
    val forceOnboarding: Boolean = false,
    val noClipboardCheck: Boolean = false,
    val unlocked: Boolean = false,
    /** active | trial | inactive */
    val subscription: String? = null,
    val listenPort: Int? = null,
    val staticPeers: List<Pair<String, Int>> = emptyList(),
    /** Debug: run the cross-platform test agent on `files/xp` (`--ez lp.xp true`). */
    val xpAgent: Boolean = false,
    /** Debug: device name instead of the system one (`--es lp.name ...`). */
    val deviceName: String? = null,
)
