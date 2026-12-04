import AppKit
import SwiftUI
import Observation
import LocalPocketKit
import LocalPocketPlatform
import LocalPocketRustCore

/// Owns the core, the view models and the platform services, and routes core events to the models.
@MainActor
@Observable
final class AppEnvironment {
    static let shared = AppEnvironment(core: CoreProvider.makeCore(), pasteboard: LaunchOptions.pasteboard)

    @ObservationIgnored let core: any LocalPocketCore
    let toasts: ToastCenter
    let status: SyncStatusModel
    let library: LibraryModel
    let history: HistoryModel
    let devices: DevicesModel
    let settings: SettingsModel
    let quick: QuickPanelModel
    let simulator: DebugSimulator
    let clipboard: ClipboardMonitor
    /// File › Import from Apple Notes…
    let notesImport: NotesImportModel
    /// File › Import from Reminders…
    let remindersImport: RemindersImportModel
    /// Activity logs my other devices send here (`<data dir>/received-logs`).
    let receivedLogs: ReceivedLogs
    /// $0.99/month with a free first month (Mac App Store build); gates adding favorites and sync.
    /// The direct-download build and mock/test runs are always unlocked.
    let subscription: Subscription
    var showPaywall = false { didSet { if showPaywall && !oldValue { ActivityLog.screen("Subscription (paywall)") } } }

    @ObservationIgnored private(set) var quickPanel: QuickPanelController?
    @ObservationIgnored private let hotKeys = HotKeyCenter()
    /// Bonjour advertiser + browser + network monitor (real core only; nil with MockCore and in tests).
    private(set) var sync: SyncCoordinator?
    /// Network monitor for MockCore runs (the coordinator owns one for the real core).
    @ObservationIgnored private var mockNetwork: NetworkMonitor?
    @ObservationIgnored private var eventTask: Task<Void, Never>?
    @ObservationIgnored private var cachedSettings = CoreSettings()
    /// Captured from SwiftUI so AppKit code (menu bar, Dock, quick panel) can reopen the window.
    @ObservationIgnored var openWindowAction: OpenWindowAction?
    private(set) var started = false
    /// Re-reads the subscription whenever the app becomes active (see `start`).
    @ObservationIgnored private var activeObserver: NSObjectProtocol?
    @ObservationIgnored private var lifecycleObservers: [NSObjectProtocol] = []

    /// `subscription` and `pasteboard` are for unit tests (a forced subscription state, a private
    /// pasteboard); the app passes neither.
    init(core: any LocalPocketCore, subscription: Subscription? = nil, pasteboard: NSPasteboard = .general) {
        self.core = core
        let toasts = ToastCenter()
        let status = SyncStatusModel(core: core)
        self.toasts = toasts
        self.status = status
        self.library = LibraryModel(core: core, toasts: toasts, status: status)
        self.history = HistoryModel(core: core, toasts: toasts, status: status)
        self.devices = DevicesModel(core: core, toasts: toasts)
        self.settings = SettingsModel(core: core, toasts: toasts)
        self.quick = QuickPanelModel(core: core)
        self.simulator = DebugSimulator(macCore: core)
        // Notes' own storage (PDFs, photos, scans) needs Full Disk Access: direct-download build only.
        let notesStorage: (any NotesStorage)? = BuildFlavor.fullFileAccess ? (core is MockCore ? DemoNotesStorage() as any NotesStorage : AppleNotesStorage()) : nil
        self.notesImport = NotesImportModel(core: core, source: core is MockCore ? DemoNotesSource() : AppleNotesSource(),
                                            ledgerURL: LaunchOptions.dataDirectory.appendingPathComponent("notes-import.json"),
                                            storage: notesStorage)
        self.remindersImport = RemindersImportModel(core: core, source: core is MockCore ? DemoRemindersSource() : EventKitRemindersSource(),
                                                    ledgerURL: LaunchOptions.dataDirectory.appendingPathComponent("reminders-import.json"))
        self.receivedLogs = ReceivedLogs(dataDirectory: LaunchOptions.dataDirectory)
        let forced = Subscription.forcedState(LaunchOptions.subscription)
        let askStore = LaunchOptions.subscription == "store"   // StoreKit even on demo data
        self.subscription = subscription ?? Subscription(
            alwaysUnlocked: Self.alwaysUnlocked(fullFileAccess: BuildFlavor.fullFileAccess, mock: core is MockCore, forced: forced, askStore: askStore),
            forced: forced)
        var settingsBox: (() -> CoreSettings)?
        let history = self.history
        self.clipboard = ClipboardMonitor(pasteboard: pasteboard, settings: { settingsBox?() ?? CoreSettings() },
                                          record: { clip in await history.record(clip) })
        settingsBox = { [unowned self] in self.cachedSettings }
        let batchCore = core
        clipboard.onChange = { change in Task { await batchCore.clipboardChanged(change: change) } }
        library.pasteboard = pasteboard
        history.pasteboard = pasteboard
        history.importFiles = { [unowned self] urls in await self.library.importFiles(urls) }
        let requirePaid: () -> Bool = { [unowned self] in self.requirePaid() }
        library.requirePaid = requirePaid
        history.requirePaid = requirePaid
        devices.requirePaid = requirePaid
        notesImport.requirePaid = requirePaid
        notesImport.onFinished = { [unowned self] in
            await self.library.refreshCounts()
            await self.library.reload()
        }
        remindersImport.requirePaid = requirePaid
        remindersImport.onFinished = { [unowned self] in
            await self.library.refreshCounts()
            await self.library.reload()
        }
        settings.onChange = { [unowned self] in
            self.cachedSettings = self.settings.settings
            self.clipboard.updateAccess()
            Task { await self.status.refresh() }
        }
        settings.applyHotKey = { [unowned self] s in self.registerHotKey(s) }
        simulator.onChange = { [unowned self] in Task { await self.refreshAll() } }
    }

    /// Builds that never charge: the direct download and demo data, unless a launch argument fixes
    /// the state (`-LPSubscription active|trial|inactive`) or asks StoreKit (`store`).
    static func alwaysUnlocked(fullFileAccess: Bool, mock: Bool, forced: Subscription.State?, askStore: Bool) -> Bool {
        (fullFileAccess || mock) && forced == nil && !askStore
    }

    /// True when paid features may be used; otherwise opens the subscription screen.
    @discardableResult
    func requirePaid() -> Bool {
        if subscription.allowsPaidFeatures { return true }
        showPaywall = true
        openMainWindow()
        return false
    }

    /// Starts listening to the core and, outside tests, the platform services.
    func start() {
        guard !started else { return }
        started = true
        subscription.onChange = { [weak self] allowed in self?.sync?.syncEntitled = allowed }
        subscription.isInForeground = { NSApp?.isActive ?? false }
        subscription.start()
        // Coming back to FaveShare (from the App Store sheet, System Settings…): read the
        // subscription again, so a purchase, renewal or cancellation shows without a restart.
        lifecycleObservers = [
            NotificationCenter.default.addObserver(forName: NSApplication.didResignActiveNotification, object: nil, queue: .main) { _ in
                ActivityLog.info("life", "Background (another app active)")
            },
        ]
        activeObserver = NotificationCenter.default.addObserver(forName: NSApplication.didBecomeActiveNotification,
                                                                object: nil, queue: .main) { [weak self] _ in
            ActivityLog.info("life", "Foreground")
            Task { @MainActor in await self?.subscription.refresh() }
        }
        subscribe()
        Task {
            cachedSettings = await core.settings()
            await refreshAll()
            await library.reload()
            // Not in a group yet (or removed): open on the start page, like the iPhone's welcome.
            if !devices.group.hasGroup || devices.group.removedFromGroup, AppRuntime.snapshotDirectory == nil, !AppRuntime.isTesting {
                library.sidebar = .devices
            }
        }
        guard !AppRuntime.isTesting else { return }
        DragOut.cleanup()
        if AppRuntime.snapshotDirectory == nil { clipboard.start() }
        startSync()
        quickPanel = QuickPanelController(env: self)
        if AppRuntime.selfTestDirectory == nil { registerHotKey(settings.hotKey) }
    }

    /// Discovery and the network rule. The Mac stays "in the foreground" for its whole life: the
    /// desktop profile keeps syncing while the window is closed, so `enterBackground()` is never
    /// called (it would stop advertising and iPhones could not find this Mac).
    private func startSync() {
        if core is MockCore {
            let net = NetworkMonitor(policy: .desktop)
            net.start { [weak self] allowed in
                guard let self else { return }
                Task {
                    await self.core.setNetworkAllowed(allowed)
                    await self.status.refresh()
                }
            }
            mockNetwork = net
            return
        }
        let coordinator = SyncCoordinator(core: core)
        coordinator.syncEntitled = subscription.allowsPaidFeatures
        coordinator.start()
        sync = coordinator
        devices.sync = coordinator
        status.sync = coordinator
        Task {
            await coordinator.enterForeground()
            await status.refresh()
            await devices.refresh()
        }
    }

    /// Stops advertising, browsing and the network monitor (on quit; the core is shut down by the
    /// app delegate).
    func stopDiscovery() {
        sync?.shutdown()
        mockNetwork?.stop()
    }

    @discardableResult
    private func registerHotKey(_ s: HotKeyShortcut) -> Bool {
        hotKeys.register(s) { [weak self] in self?.quickPanel?.toggle() }
    }

    func refreshAll() async {
        await status.refresh()
        await devices.refresh()
        await history.refresh()
        await settings.refresh()
        cachedSettings = settings.settings
        clipboard.updateAccess()
        await library.reload(keepLoaded: true)
    }

    private func subscribe() {
        let stream = core.events()
        eventTask = Task { [weak self] in
            for await event in stream {
                guard let self else { return }
                self.handle(event)
            }
        }
    }

    func handle(_ event: CoreEvent) {
        switch event {
        case .libraryChanged:
            library.libraryChanged()
            Task {
                await status.refresh()
                // A favorite deleted or restored (Favorites, another device) turns History's star off or on.
                await history.refresh()
            }
        case .historyChanged:
            Task {
                await applyPhoneClip()
                await history.refresh()
                await library.refreshCounts()
            }
        case .membersChanged:
            Task {
                await status.refresh()
                await devices.refresh()
                library.libraryChanged()
            }
        case .syncStatusChanged:
            Task {
                await status.refresh()
                await devices.refresh()
            }
        case .itemArrived(let id, let title, let from):
            library.markArrived(id)
            toasts.show(String(localized: "“\(Fmt.short(title, 26))” arrived from \(from)"), style: .success)
        case .transferProgress(let id, let done, let total):
            library.transferProgress(favoriteId: id, done: done, total: total)
        case .transferFinished(let id, let ok):
            library.transferFinished(favoriteId: id, ok: ok)
        case .transferPaused(let id, let reason):
            library.transferPaused(favoriteId: id, reason: reason)
            if case .noSpace(let needed) = reason {
                toasts.show(String(localized: "Download paused. Free up \(ByteCountFormatter.string(fromByteCount: needed, countStyle: .file)) on this Mac."), style: .warning)
            }
        case .versionMismatch(let name):
            devices.versionMismatchDevice = name
            toasts.show(String(localized: "Update FaveShare on \(name) to keep syncing."), style: .warning)
        case .removedFromGroup:
            toasts.show(String(localized: "This Mac was removed from your sync group."), style: .warning)
            Task {
                await devices.refresh()
                await status.refresh()
            }
        case .nearbyChanged:
            Task { await devices.reloadNearby() }
        case .inviteReceived(let inv):
            ActivityLog.info("invite", "Invitation received (\(inv.mine ? "my devices" : "shared group"))")
            devices.incomingInvite = inv
            // An invitation lasts two minutes: bring the window forward so it is seen.
            openMainWindow()
            if !AppRuntime.isTesting { NSApp.requestUserAttention(.informationalRequest) }
        case .inviteClosed(let id):
            if devices.incomingInvite?.id == id { devices.incomingInvite = nil }
        case .inviteAnswered(let id, let outcome, let name):
            devices.inviteAnswered(id: id, outcome: outcome, name: name)
            if outcome == .joined { Task { await status.refresh() } }
        case .joinRequestReceived(let req):
            devices.incomingJoin = req
            // A request lasts two minutes, like an invitation: bring the window forward.
            openMainWindow()
            if !AppRuntime.isTesting { NSApp.requestUserAttention(.informationalRequest) }
        case .joinRequestClosed(let id):
            if devices.incomingJoin?.id == id { devices.incomingJoin = nil }
        case .joinRequestAnswered(let id, let outcome):
            devices.joinRequestAnswered(id: id, outcome: outcome)
            if outcome == .joined { Task { await status.refresh() } }
        case .sentItemsArrived(_, let fromName, let clipIds):
            Task { await sentItemsArrived(clipIds: clipIds, fromName: fromName) }
        case .peerInOtherGroup(let address):
            // An address entered by hand reached a device of another group (it never syncs
            // from there).
            toasts.show(String(localized: "The device at \(CoreEvent.host(ofAddress: address)) is in another group. Add it with Add my device."),
                        style: .warning)
        }
    }

    @ObservationIgnored private var phoneClipRunning = false
    @ObservationIgnored private var phoneClipAskAgain = false

    /// On every History change: text just copied on one of my phones goes on this Mac's
    /// clipboard (the core decides which, and only once). One at a time; a change during a
    /// run asks again after it.
    func applyPhoneClip() async {
        if phoneClipRunning { phoneClipAskAgain = true; return }
        phoneClipRunning = true
        defer { phoneClipRunning = false }
        repeat {
            phoneClipAskAgain = false
            // A copy made here a moment ago (not polled yet) counts as newer.
            clipboard.checkNow()
            await history.applyPhoneClip(localChangeMs: clipboard.lastForeignChangeMs)
        } while phoneClipAskAgain
    }

    /// Items another of my devices sent here: activity logs go to `received-logs` (not History
    /// or the clipboard); the rest land in History and maybe on the clipboard.
    func sentItemsArrived(clipIds: [String], fromName: String) async {
        let logs = await receivedLogs.take(clipIds: clipIds, fromName: fromName, core: core)
        if !logs.rest.isEmpty {
            let on = await core.settings().sentToClipboard
            await history.sentItemsArrived(clipIds: logs.rest, fromName: fromName, toClipboard: on)
        } else {
            await history.refresh()
        }
        // After the History toast, so this one is what stays on screen.
        if !logs.saved.isEmpty {
            toasts.show(String(localized: "Activity log from \(fromName) saved"), style: .success)
        }
        await library.refreshCounts()
    }

    // MARK: Window and panel

    func openMainWindow() {
        // A unit-test host never brings itself forward (the person at the Mac keeps their focus).
        guard !AppRuntime.isTesting else { return }
        NSApp.activate(ignoringOtherApps: true)
        if let w = NSApp.windows.first(where: { $0.identifier?.rawValue == WindowID.main && $0.canBecomeMain }) {
            w.makeKeyAndOrderFront(nil)
        } else {
            openWindowAction?(id: WindowID.main)
        }
    }

    func show(_ item: SidebarItem) {
        openMainWindow()
        library.sidebar = item
    }

    func toggleSyncPaused() async {
        await settings.update { $0.syncPaused.toggle() }
        await status.refresh()
        toasts.show(settings.settings.syncPaused ? String(localized: "Sync paused") : String(localized: "Sync resumed"))
    }
}

enum WindowID {
    static let main = "main"
}
