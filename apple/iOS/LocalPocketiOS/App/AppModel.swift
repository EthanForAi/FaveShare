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
    /// $0.99/month with a free first month; gates adding favorites and sync.
    let subscription: Subscription
    /// Add › Reminders.
    let remindersImport: RemindersImportModel
    @ObservationIgnored private let ingestor: InboxIngestor
    @ObservationIgnored private var eventsTask: Task<Void, Never>?
    @ObservationIgnored private var inboxObserver: InboxSignal.Observer?
    @ObservationIgnored private var startTask: Task<Void, Never>?
    #if LP_DEMO
    /// Debug: remote control for the cross-device end-to-end test (`-LPE2EDir`).
    @ObservationIgnored private var e2eAgent: E2EAgent?
    /// Debug: cross-platform test agent (`-LPXPDir`, scripts/xp/).
    @ObservationIgnored private var xpAgent: XPAgent?
    #endif

    // Observed state
    var groupState: GroupState?
    var syncStatus = SyncStatus(phase: .idle, onlinePeers: 0, totalPeers: 0, pendingChanges: 0)
    var settings = Settings()
    var collections: [CollectionInfo] = []
    /// Counts for the collection chips (All, Unsorted, each collection).
    var counts: LibraryCounts?
    /// Bumped on `libraryChanged`; views re-query when it changes.
    var libraryVersion = 0
    var historyVersion = 0
    /// favoriteId → 0…1 while downloading.
    var transfers: [String: Double] = [:]
    /// Downloads that stopped and will resume later, with the reason (detail screen).
    var pausedTransfers: [String: TransferPauseReason] = [:]
    /// Downloads the user asked for (Download button, Keep offline). Only these toast when they finish;
    /// small files that download automatically arrive quietly.
    @ObservationIgnored private var requestedDownloads: Set<String> = []
    /// Items that just arrived from another device (highlighted briefly).
    var arrived: Set<String> = []
    var toast: Toast?
    var tab: AppTab = .favorites
    var favoritesPath: [String] = []
    var showAddSheet = false
    var showPaywall = false
    var onboarding: OnboardingEntry?
    /// Demo: a simulated Mac linked to this iPhone's MockCore.
    var demoMac: DemoMac?
    /// Devices on this Wi-Fi that can be invited.
    var nearby: [NearbyDevice] = []
    /// An invitation another device sent here (shown as a sheet over everything).
    var incomingInvite: IncomingInvite?
    /// The invitation this iPhone sent, while it waits and once it was answered.
    var outgoing: Outgoing?

    /// Someone nearby asks to join this iPhone's shared group (shown as a sheet over everything).
    var incomingJoin: IncomingJoinRequest?
    /// The "Ask to join" request this iPhone sent, while it waits and once it was answered.
    var outgoingJoin: OutgoingJoin?

    struct OutgoingJoin: Identifiable, Hashable {
        var request: OutgoingJoinRequest
        /// What the Nearby list called the device ("MacBook Air").
        var model: String
        var outcome: InviteOutcome?
        var id: UInt64 { request.id }
    }

    struct Outgoing: Identifiable, Hashable {
        var invite: OutgoingInvite
        /// What the Nearby list called the device ("iPhone 17").
        var model: String
        /// "Add my device" (else invited to the shared group).
        var mine = false
        var outcome: InviteOutcome?
        /// The device's own name, once it joined.
        var answeredName: String?
        var id: UInt64 { invite.id }
    }

    /// Running on the in-memory `MockCore` (UI tests, screenshots, demo tools).
    var isMock: Bool { core is MockCore }

    init(core: any LocalPocketCore, coordinator: SyncCoordinator? = nil, group: AppGroup = .shared(), launch: LaunchOptions = .current) {
        self.core = core
        self.coordinator = coordinator ?? SyncCoordinator(core: core)
        self.group = group
        self.launch = launch
        self.ingestor = InboxIngestor(group: group, importer: CoreAdapter(core))
        let forced = Subscription.forcedState(launch.subscription)
        // Demo data is unlocked unless a state is forced, or `-LPSubscription store` asks StoreKit
        // for real (StoreKit testing in UI tests).
        let askStore = launch.subscription == "store"
        // Personal installs straight to the owner's phone (built with `LP_UNLOCKED`, like the Mac's
        // direct-download build) can't buy anything without a Sandbox account, so they're unlocked.
        // App Store and TestFlight builds never set it.
        #if LP_UNLOCKED
        let personalInstall = true
        #else
        let personalInstall = false
        #endif
        self.subscription = Subscription(alwaysUnlocked: (personalInstall || launch.useMock) && forced == nil && !askStore, forced: forced)
        let mock = core is MockCore
        let ledger = (mock ? FileManager.default.temporaryDirectory.appendingPathComponent("FaveShare-demo-\(UUID().uuidString)", isDirectory: true)
                           : URL.applicationSupportDirectory).appendingPathComponent("reminders-import.json")
        self.remindersImport = RemindersImportModel(core: core, source: mock ? DemoRemindersSource() : EventKitRemindersSource(), ledgerURL: ledger)
        remindersImport.requirePaid = { [unowned self] in self.requirePaid() }
        remindersImport.onFinished = { [unowned self] in
            await self.reloadAll()
            self.libraryVersion += 1
        }
    }

    /// Tells the Share Extension whether saving is allowed (it reads `entitlement.json` in the
    /// App Group). Skipped while StoreKit is still checking.
    func shareEntitlement() {
        let entitlement: SharedEntitlement
        if subscription.alwaysUnlocked {
            entitlement = SharedEntitlement(allowed: true, until: nil)
        } else {
            switch subscription.state {
            case .checking: return
            case .active(let expires, _): entitlement = SharedEntitlement(allowed: true, until: expires)
            case .inactive: entitlement = SharedEntitlement(allowed: false, until: nil)
            }
        }
        try? group.writeEntitlement(entitlement)
    }

    /// True when paid features may be used; otherwise opens the subscription screen.
    @discardableResult
    func requirePaid() -> Bool {
        if subscription.allowsPaidFeatures { return true }
        showPaywall = true
        return false
    }

    // MARK: Lifecycle

    /// First launch work: subscribe to events, load state, decide on onboarding.
    /// Safe to call more than once; every caller waits until the first run has finished (scene
    /// activation must not read the clipboard before onboarding has been decided).
    func start() async {
        if let t = startTask { await t.value; return }
        let t = Task { await self.performStart() }
        startTask = t
        await t.value
    }

    private func performStart() async {
        let stream = core.events()
        eventsTask = Task { [weak self] in
            for await e in stream { self?.handle(e) }
        }
        #if LP_DEMO
        if launch.simulateMac, let phone = core as? MockCore { demoMac = DemoMac(phone: phone) }
        if launch.offWiFi { coordinator.networkOverride = false }
        #endif
        subscription.onChange = { [weak self] allowed in
            self?.coordinator.syncEntitled = allowed
            self?.shareEntitlement()
        }
        coordinator.syncEntitled = subscription.allowsPaidFeatures
        subscription.start()
        shareEntitlement()
        coordinator.start()
        inboxObserver = InboxSignal.Observer { [weak self] in
            Task { @MainActor in await self?.ingestInbox() }
        }
        await reloadAll()
        if launch.forceOnboarding || groupState?.hasGroup == false { onboarding = .welcome }
        if groupState?.removedFromGroup == true { onboarding = .removed }
        applyLaunchScreen()
        #if LP_DEMO
        e2eAgent = E2EAgent.startIfRequested(model: self)
        if let path = UserDefaults.standard.string(forKey: "LPXPDir"), !path.isEmpty {
            let agent = XPAgent(dir: URL(fileURLWithPath: path, isDirectory: true), core: core, platform: "iphone",
                                onChange: { [weak self] in
                                    await self?.reloadAll()
                                    self?.libraryVersion += 1
                                }, extra: { [weak self] op, a in try await self?.xpExtra(op, a) })
            agent.start()
            xpAgent = agent
        }
        #endif
    }

    /// Scene became active (also right after launch).
    func didBecomeActive() async {
        await start()
        await coordinator.enterForeground()
        if incomingInvite == nil { incomingInvite = await core.pendingInvite() }
        if incomingJoin == nil { incomingJoin = await core.pendingJoinRequest() }
        await reloadNearby()
        await ingestInbox()
        if onboarding == nil { await checkClipboardOnOpen() }
    }

    /// Scene went to the background: let the core finish its batch inside a background-task window.
    func didEnterBackground() {
        let app = UIApplication.shared
        let box = BackgroundTaskBox()
        box.id = app.beginBackgroundTask(withName: "FaveShare sync") { box.end() }
        Task {
            await coordinator.enterBackground()
            box.end()
        }
        scheduleRefresh()
    }

    /// `BGAppRefreshTask`: best effort, one short sync round (architecture §10.3).
    func backgroundRefresh() async {
        await ingestInbox()
        if coordinator.networkAllowed && !coordinator.isForeground {
            // The phone core makes no new connections while in the background, so open the gate for one
            // short round, wait until it settles (or ~20 s), then close it again unless the app came forward.
            await core.setForeground(true)
            await core.syncNow()
            let deadline = Date().addingTimeInterval(20)
            try? await Task.sleep(for: .seconds(2))
            while Date() < deadline {
                let s = await core.syncStatus()
                if s.phase != .syncing && s.pendingChanges == 0 { break }
                try? await Task.sleep(for: .milliseconds(500))
            }
            if !coordinator.isForeground { await core.setForeground(false) }
        }
        scheduleRefresh()
    }

    private func scheduleRefresh() {
        let req = BGAppRefreshTaskRequest(identifier: Self.refreshTaskId)
        req.earliestBeginDate = Date(timeIntervalSinceNow: 15 * 60)
        try? BGTaskScheduler.shared.submit(req)   // unavailable in the simulator; ignored
    }

    // MARK: Events

    /// Internal (not private) so unit tests can feed events the mock core never sends.
    func handle(_ e: CoreEvent) {
        switch e {
        case .libraryChanged:
            libraryVersion += 1
            Task { await reloadCollections() }
            Task { await reloadCounts() }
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
            if let fid, total > 0 {
                transfers[fid] = min(1, Double(done) / Double(total))
                pausedTransfers[fid] = nil
            }
        case let .transferFinished(fid, ok):
            var requested = true
            if let fid {
                transfers[fid] = nil
                pausedTransfers[fid] = nil
                requested = requestedDownloads.remove(fid) != nil
            }
            libraryVersion += 1
            // Small files download on their own; only the ones the user asked for get a toast (failures always do).
            if requested || !ok {
                show(ok ? String(localized: "Downloaded and checked. Ready offline.") : String(localized: "The download didn't finish. It will try again."),
                     icon: ok ? "checkmark.seal.fill" : "exclamationmark.triangle.fill", tint: ok ? LP.mint : LP.tang)
            }
        case let .transferPaused(fid, reason):
            var requested = fid == nil
            if let fid {
                transfers[fid] = nil
                pausedTransfers[fid] = reason
                requested = requestedDownloads.contains(fid)
            }
            libraryVersion += 1
            guard requested else { break }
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
            show(String(localized: "Update FaveShare on \(name) to keep syncing."), icon: "arrow.triangle.2.circlepath", tint: LP.tang)
        case .removedFromGroup:
            Task {
                await reloadGroup()
                // A device that leaves on its own hears this too while its last session ends
                // (the core removes itself first); show "removed" only if the core still says so.
                if groupState?.removedFromGroup == true { onboarding = .removed }
            }
        case .nearbyChanged:
            Task { await reloadNearby() }
        case let .inviteReceived(inv):
            incomingInvite = inv
        case let .inviteClosed(id):
            if incomingInvite?.id == id { incomingInvite = nil }
        case let .inviteAnswered(id, outcome, name):
            guard outgoing?.invite.id == id else { break }
            outgoing?.outcome = outcome
            outgoing?.answeredName = name
            if outcome == .joined {
                Task { await reloadGroup(); await reloadNearby() }
                // Invited from the welcome screen: the group exists now.
                if onboarding != nil { onboarding = nil }
            }
        case let .joinRequestReceived(req):
            incomingJoin = req
        case let .joinRequestClosed(id):
            if incomingJoin?.id == id { incomingJoin = nil }
        case let .joinRequestAnswered(id, outcome):
            guard outgoingJoin?.request.id == id else { break }
            outgoingJoin?.outcome = outcome
            if outcome == .joined {
                Task { await reloadAll(); await reloadNearby() }
                // Asked from the welcome screen: this iPhone is in the shared group now.
                if onboarding != nil { onboarding = nil }
            }
        }
    }

    // MARK: Nearby invites

    func reloadNearby() async {
        let list = await core.nearbyDevices()
        if list != nearby { nearby = list }
    }

    /// Invite a nearby device; the sheet shows the number until it answers.
    func invite(_ d: NearbyDevice, mine: Bool = false) async {
        guard requirePaid() else { return }
        do {
            let inv = try await core.invite(nearbyId: d.id, mine: mine)
            outgoing = Outgoing(invite: inv, model: d.model, mine: mine)
        } catch {
            showError(error)
            await reloadNearby()
        }
    }

    /// `invitation`: the one the sheet showed (closing the sheet may already have cleared `outgoing`).
    func cancelOutgoing(_ invitation: Outgoing? = nil) async {
        if let o = invitation ?? outgoing, o.outcome == nil { await core.cancelInvite(id: o.invite.id) }
        if invitation == nil || outgoing?.id == invitation?.id { outgoing = nil }
    }

    /// Answer the invitation on screen. Returns true when it was handled.
    func answerInvite(_ inv: IncomingInvite, accept: Bool, name: String) async -> Bool {
        let n = name.trimmingCharacters(in: .whitespacesAndNewlines)
        do {
            try await core.answerInvite(id: inv.id, accept: accept, name: n.isEmpty ? nil : n)
            if incomingInvite?.id == inv.id { incomingInvite = nil }
            guard accept else { return true }
            await reloadAll()
            onboarding = nil
            tab = .devices
            show(inv.mine ? String(localized: "This iPhone is now linked with \(inv.fromName)")
                          : String(localized: "You joined \(inv.personName ?? inv.fromName)'s shared group"), icon: inv.mine ? "iphone.and.arrow.forward" : "person.2.fill", tint: LP.mint)
            return true
        } catch {
            if incomingInvite?.id == inv.id { incomingInvite = nil }
            showError(error)
            return false
        }
    }

    // MARK: Ask to join

    /// Nearby devices whose shared group this iPhone can ask to join.
    var joinable: [NearbyDevice] { nearby.filter(\.canAskToJoin) }

    /// Ask a nearby member to let this person join its shared group, as `name` (else my name in the team).
    func askToJoin(_ d: NearbyDevice, name: String? = nil) async {
        guard requirePaid() else { return }
        let typed = name?.trimmingCharacters(in: .whitespacesAndNewlines)
        let n = (typed?.isEmpty ?? true) ? groupState?.myPersonName : typed
        do {
            let req = try await core.askToJoin(nearbyId: d.id, name: n)
            outgoingJoin = OutgoingJoin(request: req, model: d.model)
        } catch {
            showError(error)
            await reloadNearby()
        }
    }

    /// `shown`: the request the sheet showed (closing the sheet may already have cleared `outgoingJoin`).
    func cancelOutgoingJoin(_ shown: OutgoingJoin? = nil) async {
        if let o = shown ?? outgoingJoin, o.outcome == nil { await core.cancelJoinRequest(id: o.request.id) }
        if shown == nil || outgoingJoin?.id == shown?.id { outgoingJoin = nil }
    }

    /// Accept (they join as a new person) or decline the request on screen. Returns true when handled.
    func answerJoinRequest(_ req: IncomingJoinRequest, accept: Bool) async -> Bool {
        if accept && !requirePaid() { return false }
        do {
            try await core.answerJoinRequest(id: req.id, accept: accept)
            if incomingJoin?.id == req.id { incomingJoin = nil }
            if accept {
                await reloadGroup()
                show(String(localized: "\(req.fromName) joined your shared group"), icon: "person.2.fill", tint: LP.mint)
            }
            return true
        } catch {
            if incomingJoin?.id == req.id { incomingJoin = nil }
            showError(error)
            return false
        }
    }

    /// What the asking screen says when the answer came.
    func joinOutcomeText(_ o: InviteOutcome, model: String) -> String {
        switch o {
        case .joined: return String(localized: "You joined the shared group on \(model)")
        case .declined: return String(localized: "\(model) said no this time")
        case .busy: return String(localized: "\(model) is answering someone else. Try again in a moment.")
        case .alreadyMember: return String(localized: "You're already in this group")
        case .noAnswer: return String(localized: "No answer from \(model). Make sure FaveShare is open on it, then try again.")
        case .failed: return String(localized: "Couldn't join through \(model). Try again.")
        }
    }

    /// Creates the group: no password to pick (the core gets a random one nobody needs).
    /// Returns an error message, or nil when done.
    func createGroup(personName: String?) async -> String? {
        let n = personName?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        do {
            try await core.createGroup(password: GroupSecret.random(), personName: n.isEmpty ? nil : n)
            await reloadGroup()
            return nil
        } catch {
            return (error as? LocalizedError)?.errorDescription ?? String(localized: "Something went wrong. Try again.")
        }
    }

    /// One of my own devices (no person id counts as mine). A teammate's devices go only with
    /// "Remove <person>".
    static func isMine(_ d: DeviceInfo, in g: GroupState?) -> Bool {
        let me = g?.myPersonId ?? ""
        return (d.personId ?? me) == me
    }

    /// What the inviting screen says when the answer came.
    func outcomeText(_ o: InviteOutcome, name: String, mine: Bool = false) -> String {
        switch o {
        case .joined: return mine ? String(localized: "\(name) is now one of your devices") : String(localized: "\(name) joined your shared group")
        case .declined: return String(localized: "\(name) said no this time")
        case .busy: return String(localized: "\(name) is answering another invitation. Try again in a moment.")
        case .alreadyMember: return String(localized: "\(name) is already in your group")
        case .noAnswer: return String(localized: "No answer from \(name). Make sure FaveShare is open on it, then try again.")
        case .failed: return String(localized: "\(name) couldn't be added. Try again.")
        }
    }

    func reloadAll() async {
        settings = await core.settings()
        syncStatus = await core.syncStatus()
        await reloadGroup()
        await reloadCollections()
        await reloadCounts()
    }

    func reloadCounts() async {
        guard let c = try? await core.counts() else { return }
        if c != counts { counts = c }
    }

    func reloadGroup() async {
        let wasInGroup = groupState?.hasGroup == true
        groupState = try? await core.groupState()
        syncStatus = await core.syncStatus()
        // Left the group (Leave this group): back to the welcome screen to join or create one.
        if wasInGroup, let g = groupState, !g.hasGroup, !g.removedFromGroup, onboarding == nil {
            onboarding = .welcome
        }
        // The removed screen while the core says neither removed nor in a group (it left on its own).
        if let g = groupState, !g.hasGroup, !g.removedFromGroup, onboarding == .removed { onboarding = .welcome }
        await nameThisDeviceIfGeneric()
    }

    /// iOS gives apps only "iPhone" as the device name, so every iPhone looked the same to the
    /// others. Name it after its model and owner ("Wen's iPhone 15") unless the user named it.
    private func nameThisDeviceIfGeneric() async {
        guard let g = groupState, g.hasGroup, let me = g.members.first(where: \.isThisDevice) else { return }
        let person = g.myPersonName
        let bareModel = DeviceModel.marketingName
        let replaceable = DeviceModel.isGeneric(me.name)
            || (me.name == bareModel && !(person?.trimmingCharacters(in: .whitespaces).isEmpty ?? true))
        guard replaceable, let name = DeviceModel.defaultName(person: person), name != me.name else { return }
        try? await core.renameThisDevice(name)
    }

    /// Devices › one of my devices › Remove from group.
    func removeDevice(_ d: DeviceInfo) async {
        guard Self.isMine(d, in: groupState) else { return }
        do {
            try await core.removeMember(deviceId: d.id)
            show(String(localized: "\(d.name) removed from your sync group"), icon: "person.crop.circle.badge.minus", tint: LP.coral)
        } catch { showError(error) }
    }

    /// Share a collection with the team, or make it "Only me" (withdraws it from teammates).
    func setCollectionTeam(_ c: CollectionInfo, team: Bool) async {
        do {
            try await core.setCollectionTeam(id: c.id, team: team)
            await reloadCollections()
            show(team ? String(localized: "“\(c.name)” is shared with your team") : String(localized: "“\(c.name)” is Only me now"),
                 icon: team ? "person.2.fill" : "lock.fill")
        } catch { showError(error) }
    }

    /// Renames this iPhone everywhere in the group.
    func renameThisDevice(_ raw: String) async {
        let name = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty else { return }
        do {
            try await core.renameThisDevice(name)
            await reloadGroup()
            show(String(localized: "This iPhone is now “\(name)”"), icon: "iphone")
        } catch { showError(error) }
    }

    /// Makes a new collection (Only me) and returns its id, or nil when it failed.
    func createCollection(named raw: String) async -> String? {
        let name = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty else { return nil }
        do {
            let id = try await core.createCollection(name: name, parentId: nil)
            await reloadCollections()
            show(String(localized: "Collection “\(name)” created"), icon: "folder.fill")
            return id
        } catch { showError(error); return nil }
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
        if let id = try? await core.recordClip(clip) {
            historyVersion += 1
            await ClipThumbnails.attach(clipId: id, core: core)
        }
    }

    /// From the Paste button (no prompt).
    func recordPasted(_ content: PastedContent) async {
        do {
            let id = try await core.recordClip(content.asClip)
            historyVersion += 1
            if let id { await ClipThumbnails.attach(clipId: id, core: core) }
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

    /// Asks the core for a favorite's file (iPhone on-demand). Progress and the result arrive as events.
    func download(_ id: String) async {
        // Without the subscription sync is off (not Wi-Fi): offer the subscription instead of "wait for Wi-Fi".
        guard requirePaid() else { return }
        guard coordinator.networkAllowed else {
            show(String(localized: "Downloads wait for Wi-Fi."), icon: "wifi.exclamationmark", tint: LP.tang)
            return
        }
        requestedDownloads.insert(id)
        pausedTransfers[id] = nil
        if transfers[id] == nil { transfers[id] = 0 }
        do {
            let state = try await core.ensureLocal(favoriteId: id)
            // Already here (or finished before we got back): nothing more will arrive for it.
            var local = state == .local || state == .none
            if !local, let d = try? await core.favorite(id: id) { local = d.summary.localState == .local }
            if local {
                transfers[id] = nil
                requestedDownloads.remove(id)
                libraryVersion += 1
            }
        } catch {
            transfers[id] = nil
            requestedDownloads.remove(id)
            showError(error)
        }
    }

    /// Keep offline on → the file is fetched now (on Wi-Fi) and never evicted; off → it may be evicted later.
    func setKeepOffline(_ id: String, keep: Bool, isRemote: Bool) async {
        do {
            try await core.setKeepOffline(favoriteId: id, keep: keep)
        } catch CoreError.networkNotAllowed {
            show(String(localized: "Kept offline. It downloads on Wi-Fi."), icon: "wifi.exclamationmark", tint: LP.tang)
            return
        } catch {
            showError(error)
            return
        }
        if keep && isRemote {
            if coordinator.networkAllowed { await download(id) } else {
                show(String(localized: "Kept offline. It downloads on Wi-Fi."), icon: "wifi.exclamationmark", tint: LP.tang)
            }
        }
        libraryVersion += 1
    }

    /// Manual address (Bonjour blocked on this network): remember the device and connect to it.
    func connect(to endpoint: PeerEndpoint) async {
        do {
            try await core.addPeer(host: endpoint.host, port: endpoint.port)
            await core.syncNow()
            show(String(localized: "Connecting to \(endpoint.host):\(String(endpoint.port))…"), icon: "network")
        } catch { showError(error) }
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
        case "paywall": showPaywall = true
        case "onboarding": onboarding = .welcome
        case "removed": onboarding = .removed
        // Nearby invites (screenshots, MockCore): an invitation here, or the number while waiting.
        case "invite":
            tab = .devices
            (core as? MockCore)?.simulateIncomingInvite()
        case "inviting":
            tab = .devices
            outgoing = Outgoing(invite: OutgoingInvite(id: 1, number: 47), model: "iPhone 17")
        case "invite-mine":
            tab = .devices
            (core as? MockCore)?.simulateIncomingInvite(mine: true)
        case "nearby":
            onboarding = .welcome
        // Ask to join (MockCore): a request here, or the number while waiting.
        case "join-request":
            tab = .devices
            (core as? MockCore)?.simulateIncomingJoinRequest()
        case "asking":
            tab = .devices
            outgoingJoin = OutgoingJoin(request: OutgoingJoinRequest(id: 1, number: 58), model: "MacBook Air")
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

#if LP_DEMO
extension AppModel {
    /// iPhone-only cross-platform agent ops: how Devices shows each member's kind, and moving the UI
    /// to a tab for a screenshot.
    fileprivate func xpExtra(_ op: String, _ a: [String: Any]) async throws -> Any? {
        switch op {
        case "kinds":
            await reloadAll()
            return (groupState?.members ?? []).map { m in
                ["id": m.id, "kind": m.kind.rawValue, "kindName": m.kind.displayName, "symbol": m.kind.symbol,
                 "symbolExists": UIImage(systemName: m.kind.symbol) != nil, "line": Fmt.memberLine(m)] as [String: Any]
            }
        case "ui":
            if let tab = a["tab"] as? String, let t = AppTab(rawValue: tab) {
                favoritesPath = []
                self.tab = t
            }
            try? await Task.sleep(for: .milliseconds(900))
            return [:] as [String: Any]
        default:
            return nil
        }
    }
}
#endif
