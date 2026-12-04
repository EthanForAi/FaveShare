package com.localpocket.windows

import com.localpocket.core.ActivityLog
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.localpocket.core.CoreEvent
import com.localpocket.core.FaveCore
import com.localpocket.core.RustFaveCore
import com.localpocket.core.Settings
import com.localpocket.core.TransferPauseReason
import com.localpocket.windows.model.DevicesModel
import com.localpocket.windows.model.Fmt
import com.localpocket.windows.model.HistoryModel
import com.localpocket.windows.model.LibraryModel
import com.localpocket.windows.model.QuickPanelModel
import com.localpocket.windows.model.SettingsModel
import com.localpocket.windows.model.SidebarItem
import com.localpocket.windows.model.SyncStatusModel
import com.localpocket.windows.model.Toasts
import com.localpocket.windows.platform.*
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.withLock
import java.io.File

/** The platform services the app uses; Windows implementations on Windows, dev/fake ones elsewhere. */
class Services(
    val clipboardSource: ClipboardSource,
    val clipboardWriter: ClipboardWriter,
    val hotKeys: HotKeyService,
    val runKey: RunKey,
    val desktop: DesktopActions,
    val network: NetworkWatcher,
    val advertiser: ServiceAdvertiser,
    val browser: ServiceBrowser,
    val thumbnails: ThumbnailMaker,
    /** The installed launcher (Run key, Send to); null for dev runs and tests. */
    val executable: String?,
    /** Watch the clipboard for History. */
    val watchClipboard: Boolean,
    /** Taskbar flash for an incoming invitation or join request (the Mac's Dock bounce). */
    val attention: AttentionRequester = NoAttention(),
) {
    companion object {
        /** Real services on Windows; on the Mac: AWT clipboard (watcher off unless -Dlp.clipboard=on), no hotkey, in-memory Run key, JmDNS. */
        fun platform(scope: CoroutineScope): Services {
            val (adv, browser) = platformDiscovery()
            if (Os.isWindows && !Os.isTest) {
                val clip = WindowsClipboard()
                return Services(clip, clip, WindowsHotKeyService(), WindowsRunKey(), SystemDesktopActions(), InterfaceNetworkWatcher(scope),
                    adv, browser, PlatformThumbnails(), StartAtLogin.currentExecutable(), watchClipboard = true, attention = TaskbarFlash())
            }
            val clip = AwtClipboard()
            return Services(clip, clip, NoHotKeyService(), MemoryRunKey(), SystemDesktopActions(), InterfaceNetworkWatcher(scope),
                adv, browser, PlatformThumbnails(), null, watchClipboard = System.getProperty("lp.clipboard") == "on")
        }

        /** Everything in memory: UI tests, snapshots, integration tests. */
        fun fakes(clipboard: MemoryClipboard = MemoryClipboard(), desktop: DesktopActions = RecordingDesktopActions(), network: NetworkWatcher = FixedNetworkWatcher(true),
                  attention: AttentionRequester = NoAttention()) =
            Services(clipboard, clipboard, NoHotKeyService(), MemoryRunKey(), desktop, network, NoAdvertiser(), NoBrowser(), ImageIoThumbnails(), null, watchClipboard = false, attention = attention)
    }
}

/**
 * Everything for one core: models, services, event handling, quick panel and window state —
 * the Windows AppEnvironment. Created once in main() (or per test).
 */
class AppEnv(
    val core: FaveCore,
    val services: Services,
    val prefs: AppPrefs,
    val scope: CoroutineScope,
    val dataDir: File? = null,
) {
    val toasts = Toasts(scope)
    val status = SyncStatusModel(core)
    val library = LibraryModel(core, toasts, status, services.clipboardWriter, services.desktop, scope)
    val history = HistoryModel(core, toasts, status, services.clipboardWriter, services.desktop, scope)
    val devices = DevicesModel(core, toasts)
    val login = StartAtLogin(services.runKey, prefs, services.executable)
    val settings = SettingsModel(core, toasts, prefs, login)
    val quick = QuickPanelModel(core, scope)
    private var cachedSettings = Settings()
    val clipboard = ClipboardMonitor(services.clipboardSource, { cachedSettings }, { history.record(it) },
        onChange = { seq -> scope.launch { core.clipboardChanged(seq) } })
    var sync: SyncCoordinator? = null; private set

    /** When the user last copied through FaveShare (Copy, Ctrl+C; Unix ms, 0 = never). */
    @Volatile var lastUserCopyMs: Long = 0; private set
    /** Tests: the clock for [lastUserCopyMs]. */
    var now: () -> Long = { System.currentTimeMillis() }

    /**
     * The last change made here: another app's copy (the watcher) or the user's copy through
     * FaveShare, whichever is later. What the phone → clipboard step passes to the core, so an
     * older copy from my phone never replaces either (`lp_store::phone_clip`).
     */
    val localChangeMs: Long get() = maxOf(clipboard.lastForeignChangeMs, lastUserCopyMs)

    init {
        history.onUserCopy = { lastUserCopyMs = now() }
        library.onUserCopy = { lastUserCopyMs = now() }
    }
    val thumbnails: ThumbnailJobs? = (core as? RustFaveCore)?.let { ThumbnailJobs(it, services.thumbnails, scope) }

    // Window state
    private var mainVisibleState by mutableStateOf(true)
    var mainWindowVisible: Boolean
        get() = mainVisibleState
        set(v) { if (v != mainVisibleState) ActivityLog.info("life", if (v) "main window shown" else "main window hidden (running in the tray)"); mainVisibleState = v }
    private var settingsVisibleState by mutableStateOf(false)
    var settingsWindowVisible: Boolean
        get() = settingsVisibleState
        set(v) { if (v != settingsVisibleState) ActivityLog.screen(if (v) "Settings window" else "Settings window closed"); settingsVisibleState = v }
    private var quickVisibleState by mutableStateOf(false)
    var quickPanelVisible: Boolean
        get() = quickVisibleState
        set(v) { if (v != quickVisibleState) ActivityLog.screen(if (v) "Quick panel" else "Quick panel closed"); quickVisibleState = v }
    /** Bumped to bring the main window to the front. */
    var focusRequests by mutableStateOf(0); private set
    var hotKeyRegistered by mutableStateOf(false); private set
    var started = false; private set
    private var events: Job? = null
    /** Called on quit (Main closes the core and exits). */
    var onQuit: () -> Unit = {}

    init {
        settings.onChange = {
            cachedSettings = settings.settings
            clipboard.updateAccess()
            scope.launch { status.refresh() }
        }
        settings.applyHotKey = { s -> registerHotKey(s) }
        library.onImported = { thumbnails?.kick() }
    }

    /** Starts event handling, sync, the clipboard watcher and the hotkey (not in tests unless asked). */
    fun start(startSync: Boolean = true) {
        if (started) return
        started = true
        subscribe()
        scope.launch {
            cachedSettings = runCatching { core.settings() }.getOrDefault(Settings())
            refreshAll()
            library.reload()
            if (!devices.group.hasGroup || devices.group.removedFromGroup) library.select(SidebarItem.Devices)
            thumbnails?.kick()
        }
        if (services.watchClipboard) clipboard.start(scope)
        if (startSync) {
            val c = SyncCoordinator(core, services.network, services.advertiser, services.browser, scope)
            sync = c
            devices.sync = c
            c.start()
        }
        hotKeyRegistered = registerHotKey(settings.hotKey)
        login.applyDefault()
        if (Os.isWindows) SendToShortcut.ensure(services.executable, prefs)
    }

    fun stop() {
        events?.cancel()
        clipboard.stop()
        sync?.shutdown()
        services.hotKeys.close()
    }

    private fun registerHotKey(s: HotKeyShortcut): Boolean =
        services.hotKeys.register(s) { scope.launch { toggleQuickPanel() } }

    suspend fun refreshAll() {
        status.refresh()
        devices.refresh()
        history.refresh()
        settings.refresh()
        cachedSettings = settings.settings
        clipboard.updateAccess()
        library.reload(keepLoaded = true)
    }

    private fun subscribe() {
        events = scope.launch { core.events().collect { handle(it) } }
    }

    fun handle(e: CoreEvent) {
        when (e) {
            // A favorite deleted or restored changes History's star too.
            CoreEvent.LibraryChanged -> { library.libraryChanged(); scope.launch { status.refresh(); history.refresh() }; thumbnails?.kick() }
            CoreEvent.HistoryChanged -> scope.launch { applyPhoneClip(); history.refresh(); library.refreshCounts() }
            CoreEvent.MembersChanged -> scope.launch { status.refresh(); devices.refresh(); library.libraryChanged() }
            CoreEvent.SyncStatusChanged -> scope.launch { status.refresh(); devices.refresh() }
            is CoreEvent.ItemArrived -> {
                library.markArrived(e.id)
                toasts.show(f("“%@” arrived from %@", Fmt.short(e.title, 26), e.fromDevice), Toasts.Style.SUCCESS)
            }
            is CoreEvent.TransferProgress -> library.transferProgress(e.favoriteId, e.done, e.total)
            is CoreEvent.TransferFinished -> library.transferFinished(e.favoriteId, e.ok)
            is CoreEvent.TransferPaused -> {
                library.transferPaused(e.favoriteId, e.reason)
                val r = e.reason
                if (r is TransferPauseReason.NoSpace) toasts.show(f("Download paused. Free up %@ on this Mac.", Fmt.bytes(r.neededBytes)), Toasts.Style.WARNING)
            }
            is CoreEvent.VersionMismatch -> {
                devices.versionMismatchDevice = e.deviceName
                toasts.show(f("Update FaveShare on %@ to keep syncing.", e.deviceName), Toasts.Style.WARNING)
            }
            CoreEvent.RemovedFromGroup -> {
                toasts.show(t("This Mac was removed from your sync group."), Toasts.Style.WARNING)
                scope.launch { devices.refresh(); status.refresh() }
            }
            CoreEvent.NearbyChanged -> scope.launch { devices.reloadNearby() }
            // An address entered by hand reached a device of another group (it never syncs from there).
            is CoreEvent.PeerInOtherGroup ->
                toasts.show(f("The device at %@ is in another group. Add it with Add my device.", e.host), Toasts.Style.WARNING)
            // An invitation lasts two minutes: bring the window forward and flash the taskbar button
            // (Windows often keeps a background app from taking the focus).
            is CoreEvent.InviteReceived -> { ActivityLog.screen("Invitation prompt"); devices.incomingInvite = e.invite; openMainWindow(); services.attention.request() }
            is CoreEvent.InviteClosed -> if (devices.incomingInvite?.id == e.id) devices.incomingInvite = null
            is CoreEvent.InviteAnswered -> {
                devices.inviteAnswered(e.id, e.outcome, e.name)
                if (e.outcome == com.localpocket.core.InviteOutcome.JOINED) scope.launch { status.refresh(); devices.refresh(); devices.reloadNearby() }
            }
            // A request lasts two minutes, like an invitation: bring the window forward and flash.
            is CoreEvent.JoinRequestReceived -> { ActivityLog.screen("Join request prompt"); devices.incomingJoin = e.request; openMainWindow(); services.attention.request() }
            is CoreEvent.JoinRequestClosed -> if (devices.incomingJoin?.id == e.id) devices.incomingJoin = null
            is CoreEvent.JoinRequestAnswered -> {
                if (devices.joinRequestAnswered(e.id, e.outcome)) scope.launch { status.refresh(); devices.refresh(); devices.reloadNearby() }
            }
            // "Send to …" from my phone: History, the clipboard when the setting is on, a toast.
            is CoreEvent.SentItemsArrived -> scope.launch {
                val on = runCatching { core.settings() }.getOrDefault(cachedSettings).sentToClipboard
                history.sentArrived(e.fromName, e.clipIds, on)
                library.refreshCounts()
            }
        }
    }

    private val phoneClipLock = kotlinx.coroutines.sync.Mutex()

    /**
     * On every History change: text just copied on one of my phones goes on this PC's clipboard
     * (the core decides which, and only once). One at a time.
     */
    suspend fun applyPhoneClip(): Boolean = phoneClipLock.withLock {
        // A copy made here a moment ago (not polled yet) counts as newer.
        clipboard.checkNow()
        history.applyPhoneClip(localChangeMs)
    }

    // Windows and panel

    fun openMainWindow() { mainWindowVisible = true; focusRequests++ }

    fun show(item: SidebarItem) { openMainWindow(); library.select(item) }

    fun openSettings() { settingsWindowVisible = true }

    fun showQuickPanel() { quick.prepare(); quickPanelVisible = true }
    fun hideQuickPanel() { quickPanelVisible = false }
    fun toggleQuickPanel() { if (quickPanelVisible) hideQuickPanel() else showQuickPanel() }

    suspend fun pickFromQuickPanel(item: com.localpocket.core.FavoriteSummary) {
        hideQuickPanel()
        library.copy(listOf(item.id))
    }

    suspend fun toggleSyncPaused() {
        ActivityLog.ui("Toggle Pause Sync")
        settings.update { it.copy(syncPaused = !it.syncPaused) }
        status.refresh()
        toasts.show(if (settings.settings.syncPaused) t("Sync paused") else t("Sync resumed"))
    }

    /** A second launch handed over files ("Send to → FaveShare") or asked for the window. */
    fun handleLaunch(r: LaunchRequest) {
        ActivityLog.info("send", "second launch handed over ${r.files.size} file(s)")
        if (!r.background) openMainWindow()
        if (r.files.isNotEmpty()) scope.launch { library.importFiles(r.files.map(::File)) }
    }

    fun quit() { ActivityLog.ui("Quit FaveShare"); ActivityLog.info("life", "quit"); onQuit() }

    /** Called by "Restart now" after a language change. */
    var onRestart: () -> Unit = {}
    fun restart() { onRestart() }
}
