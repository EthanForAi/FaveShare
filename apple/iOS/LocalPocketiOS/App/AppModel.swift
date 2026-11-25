import SwiftUI
import UIKit
import BackgroundTasks
import LocalPocketKit
import LocalPocketPlatform
import LocalPocketInbox
import LocalPocketUI

enum AppTab: String, Hashable { case favorites, history, devices, settings }

/// Where onboarding starts.
enum OnboardingEntry: Equatable { case welcome, removed }

/// A short message at the top of the screen, optionally with an action ("Undo").
struct Toast: Identifiable, Equatable {
    let id = UUID()
    var message: String
    var icon: String = "checkmark.circle.fill"
    var tint: Color = .clear
    var actionTitle: String?
    var action: (@MainActor () -> Void)?
    static func == (a: Toast, b: Toast) -> Bool { a.id == b.id }
}

/// App-wide state. The UI holds no business rules: it observes the core (via events) and sends commands.
@MainActor
@Observable
final class AppModel {
    static let refreshTaskId = "com.localpocket.ios.refresh"

    let core: any LocalPocketCore
    let coordinator: SyncCoordinator
    let group: AppGroup
    let launch: LaunchOptions
    @ObservationIgnored private let ingestor: InboxIngestor
    @ObservationIgnored private var eventsTask: Task<Void, Never>?
    @ObservationIgnored private var inboxObserver: InboxSignal.Observer?
    @ObservationIgnored private var launched = false

    // Observed state
    var groupState: GroupState?
    var syncStatus = SyncStatus(phase: .idle, onlinePeers: 0, totalPeers: 0, pendingChanges: 0)
    var settings = Settings()
    var collections: [CollectionInfo] = []
    /// Bumped on `libraryChanged`; views re-query when it changes.
    var libraryVersion = 0
    var historyVersion = 0
    /// favoriteId → 0…1 while downloading.
    var transfers: [String: Double] = [:]
    /// Items that just arrived from another device (highlighted briefly).
    var arrived: Set<String> = []
    var toast: Toast?
    var tab: AppTab = .favorites
    var favoritesPath: [String] = []
    var showAddSheet = false
    var onboarding: OnboardingEntry?
    /// Demo: a simulated Mac linked to this iPhone's MockCore.
    var demoMac: DemoMac?

    init(core: any LocalPocketCore, coordinator: SyncCoordinator? = nil, group: AppGroup = .shared(), launch: LaunchOptions = .current) {
        self.core = core
        self.coordinator = coordinator ?? SyncCoordinator(core: core)
        self.group = group
        self.launch = launch
        self.ingestor = InboxIngestor(group: group, importer: CoreAdapter(core))
    }

    // MARK: Lifecycle

    /// First launch work: subscribe to events, load state, decide on onboarding.
    func start() async {
        guard !launched else { return }
        launched = true
        let stream = core.events()
        eventsTask = Task { [weak self] in
            for await e in stream { self?.handle(e) }
        }
        #if LP_DEMO
        if launch.simulateMac, let phone = core as? MockCore { demoMac = DemoMac(phone: phone) }
        if launch.offWiFi { coordinator.networkOverride = false }
        #endif
        coordinator.start()
        inboxObserver = InboxSignal.Observer { [weak self] in
            Task { @MainActor in await self?.ingestInbox() }
        }
        await reloadAll()
        if launch.forceOnboarding || groupState?.hasGroup == false { onboarding = .welcome }
        if groupState?.removedFromGroup == true { onboarding = .removed }
        applyLaunchScreen()
    }

    /// Scene became active (also right after launch).
    func didBecomeActive() async {
        await start()
        await coordinator.enterForeground()
        await ingestInbox()
        if onboarding == nil { await checkClipboardOnOpen() }
    }

    /// Scene went to the background: let the core finish its batch inside a background-task window.
    func didEnterBackground() {
        let app = UIApplication.shared
        let box = BackgroundTaskBox()
        box.id = app.beginBackgroundTask(withName: "LocalPocket sync") { box.end() }
        Task {
            await coordinator.enterBackground()
            box.end()
        }
        scheduleRefresh()
    }

    /// `BGAppRefreshTask`: best effort, one short sync round (architecture §10.3).
    func backgroundRefresh() async {
        await ingestInbox()
        if coordinator.networkAllowed { await core.syncNow() }
        scheduleRefresh()
    }

    private func scheduleRefresh() {
        let req = BGAppRefreshTaskRequest(identifier: Self.refreshTaskId)
        req.earliestBeginDate = Date(timeIntervalSinceNow: 15 * 60)
        try? BGTaskScheduler.shared.submit(req)   // unavailable in the simulator; ignored
    }

    // MARK: Events

    private func handle(_ e: CoreEvent) {
        switch e {
        case .libraryChanged:
            libraryVersion += 1
            Task { await reloadCollections() }
        case .historyChanged:
            historyVersion += 1
        case .membersChanged:
            Task { await reloadGroup() }
        case .syncStatusChanged:
            Task { syncStatus = await core.syncStatus() }
        case let .itemArrived(id, title, from):
            arrived.insert(id)
            libraryVersion += 1
            show(String(localized: "“\(title)” arrived from \(from)"), icon: "sparkles", tint: LP.sun)
            Task {
                try? await Task.sleep(for: .seconds(2.2))
                arrived.remove(id)
            }
        case let .transferProgress(fid, done, total):
            if let fid, total > 0 { transfers[fid] = Double(done) / Double(total) }
        case let .transferFinished(fid, ok):
            if let fid { transfers[fid] = nil }
            libraryVersion += 1
            show(ok ? String(localized: "Downloaded and checked. Ready offline.") : String(localized: "The download didn't finish. It will try again."),
                 icon: ok ? "checkmark.seal.fill" : "exclamationmark.triangle.fill", tint: ok ? LP.mint : LP.tang)
        case let .transferPaused(fid, reason):
            if let fid { transfers[fid] = nil }
            libraryVersion += 1
            switch reason {
            case .noSpace(let needed):
                show(String(localized: "Download paused. Free up \(ByteCountFormatter.string(fromByteCount: needed, countStyle: .file)) on this iPhone."),
                     icon: "externaldrive.badge.exclamationmark", tint: LP.tang)
            case .networkNotAllowed:
                show(String(localized: "Download paused until you're on Wi-Fi."), icon: "wifi.exclamationmark", tint: LP.tang)
            case .disconnected:
                break
            }
        case let .versionMismatch(name):
            show(String(localized: "Update LocalPocket on \(name) to keep syncing."), icon: "arrow.triangle.2.circlepath", tint: LP.tang)
        case .removedFromGroup:
            onboarding = .removed
            Task { await reloadGroup() }
        }
    }

    func reloadAll() async {
        settings = await core.settings()
        syncStatus = await core.syncStatus()
        await reloadGroup()
        await reloadCollections()
    }

    func reloadGroup() async {
        groupState = try? await core.groupState()
        syncStatus = await core.syncStatus()
    }

    func reloadCollections() async {
        guard let c = try? await core.collections() else { return }
        if c != collections { collections = c }
        // Snapshot for the Share Extension's collection picker.
        let snap = CollectionsSnapshot(collections: c.map { .init(id: $0.id, name: $0.name, colorIndex: $0.colorIndex) })
        try? snap.save(to: group)
    }

    // MARK: Inbox

    func ingestInbox() async {
        let report = await ingestor.ingest()
        guard !report.isEmpty else { return }
        if !report.imported.isEmpty {
            let n = report.imported.count
            show(n == 1 ? String(localized: "Saved from the share sheet") : String(localized: "Saved \(n) shared items"), icon: "square.and.arrow.down.fill")
            libraryVersion += 1
        }
        if let f = report.failures.first(where: { $0.kept }) { showError(f.error) }
    }

    // MARK: Clipboard (iPhone History, TC45)

    /// Reads the clipboard once when the app opens, only if it changed and holds something useful.
    /// The non-prompting checks run first so iOS shows its paste prompt only when there is new content.
    func checkClipboardOnOpen() async {
        guard settings.checkClipboardOnOpen, settings.historyEnabled, !launch.noClipboardCheck else { return }
        guard let clip = ClipboardReader.readIfChanged() else { return }
        if (try? await core.recordClip(clip)) != nil { historyVersion += 1 }
    }

    /// From the Paste button (no prompt).
    func recordPasted(_ content: PastedContent) async {
        do {
            _ = try await core.recordClip(content.asClip)
            historyVersion += 1
        } catch { showError(error) }
    }

    // MARK: Commands

    func syncNow() async {
        await coordinator.syncNow()
        syncStatus = await core.syncStatus()
    }

    func updateSettings(_ change: (inout Settings) -> Void) {
        var s = settings
        change(&s)
        settings = s
        Task {
            do { try await core.updateSettings(s) } catch { showError(error) }
        }
    }

    /// "Saved. On its way to your Mac." with honest wording for offline / no group.
    func savedMessage() -> String {
        let peers = groupState?.members.filter { !$0.isThisDevice } ?? []
        guard let other = peers.first else { return String(localized: "Saved to Favorites") }
        if !coordinator.networkAllowed { return String(localized: "Saved. It will reach your \(other.name) on Wi-Fi.") }
        if !other.online { return String(localized: "Saved. It reaches your \(other.name) when it's nearby.") }
        return String(localized: "Saved. On its way to your \(other.name).")
    }

    func otherDeviceName() -> String {
        groupState?.members.first { !$0.isThisDevice }?.name ?? String(localized: "Mac")
    }

    func delete(id: String, title: String) async {
        do {
            try await core.delete(ids: [id])
            show(String(localized: "Deleted on both devices"), icon: "trash.fill", tint: LP.coral, actionTitle: String(localized: "Undo")) { [weak self] in
                Task { try? await self?.core.restore(ids: [id]) }
            }
        } catch { showError(error) }
    }

    func setPinned(_ id: String, _ pinned: Bool) async {
        do {
            try await core.setPinned(id: id, pinned: pinned)
            show(pinned ? String(localized: "Pinned on all your devices") : String(localized: "Unpinned"), icon: pinned ? "pin.fill" : "pin.slash", tint: LP.sun)
        } catch { showError(error) }
    }

    func download(_ id: String) async {
        guard coordinator.networkAllowed else {
            show(String(localized: "Downloads wait for Wi-Fi."), icon: "wifi.exclamationmark", tint: LP.tang)
            return
        }
        transfers[id] = 0
        do { try await core.ensureLocal(favoriteId: id) } catch {
            transfers[id] = nil
            showError(error)
        }
    }

    // MARK: Toasts

    func show(_ message: String, icon: String = "checkmark.circle.fill", tint: Color = LP.mint, actionTitle: String? = nil, action: (@MainActor () -> Void)? = nil) {
        let t = Toast(message: message, icon: icon, tint: tint, actionTitle: actionTitle, action: action)
        withAnimation(LP.spring) { toast = t }
        UIAccessibility.post(notification: .announcement, argument: message)
        Task {
            try? await Task.sleep(for: .seconds(actionTitle == nil ? 2.6 : 4.5))
            if toast?.id == t.id { withAnimation(LP.spring) { toast = nil } }
        }
    }

    func showError(_ error: Error) {
        let text = (error as? LocalizedError)?.errorDescription ?? String(localized: "Something went wrong. Try again.")
        show(text, icon: "exclamationmark.triangle.fill", tint: LP.coral)
    }

    // MARK: Launch screen (UI tests and screenshots)

    private func applyLaunchScreen() {
        guard let s = launch.screen else { return }
        switch s {
        case "history": tab = .history
        case "devices": tab = .devices
        case "settings": tab = .settings
        case "add": showAddSheet = true
        case "onboarding": onboarding = .welcome
        case "removed": onboarding = .removed
        default:
            if s.hasPrefix("detail:") { favoritesPath = [String(s.dropFirst("detail:".count))] }
        }
    }
}

/// Holds a background task id so the expiration handler and the work can both end it once.
@MainActor
final class BackgroundTaskBox {
    var id: UIBackgroundTaskIdentifier = .invalid
    func end() {
        guard id != .invalid else { return }
        UIApplication.shared.endBackgroundTask(id)
        id = .invalid
    }
}

/// A simulated Mac for demos and UI work: a second MockCore linked to the iPhone's MockCore.
@MainActor
final class DemoMac {
    let core: MockCore
    let endpoint = PeerEndpoint(host: "macbook.local", port: 47_600, name: "MacBook", kind: .mac, shortCode: "4F2K", groupTag: nil)
    private(set) var wifi = true
    private var notes = 0

    init(phone: MockCore) {
        core = MockCore(deviceName: "MacBook", kind: .mac)
        MockCore.link(phone, core)
    }

    func addNote() async {
        notes += 1
        let samples = ["Office hours: Mon–Fri 9:00–18:00. Closed on public holidays.",
                       "Bank transfer details are on the invoice. Please quote the order number.",
                       "Thanks for your order! It ships tomorrow and you'll get a tracking link."]
        _ = try? await core.createText(title: String(localized: "Note from the Mac \(notes)"), body: samples[(notes - 1) % samples.count],
                                       kind: .text, collectionId: "c0000000000000000000000000000002")
    }

    func setWiFi(_ on: Bool) async {
        wifi = on
        await core.setNetworkAllowed(on)
    }

    func removeIPhone(_ phoneId: String) async {
        try? await core.removeMember(deviceId: phoneId)
    }
}
