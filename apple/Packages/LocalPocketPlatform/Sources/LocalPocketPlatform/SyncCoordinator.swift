import Foundation
import Observation
import LocalPocketKit

/// Wires the network monitor, Bonjour advertiser and browser to a core, and to app lifecycle.
///
/// Rules:
/// - The core always hears the current network rule (`setNetworkAllowed`).
/// - Advertising and browsing run only while the app is in the foreground **and** sync is allowed.
/// - The advertisement follows `core.discoveryInfo()`; it is refreshed on network changes and on
///   core `membersChanged` / `syncStatusChanged` events (the group tag rotates, a group is joined…).
/// - Browse results (minus our own advertisement) go to `core.peersChanged` and to `discovered`
///   for onboarding ("Finding your Mac").
@MainActor
@Observable
public final class SyncCoordinator {
    /// Sync may run on the current network (after `networkOverride`).
    public private(set) var networkAllowed = false
    /// What the monitor reports, before any override.
    public private(set) var monitorAllowed = false
    /// Demo/testing: force the network rule ("Leave Wi-Fi"). nil = follow the monitor.
    public var networkOverride: Bool? { didSet { if networkOverride != oldValue { Task { await self.applyNetwork() } } } }
    /// False while the FaveShare subscription is inactive: sync then behaves as if this device were
    /// off the network (no advertising, browsing or sessions). The library itself is untouched.
    public var syncEntitled = true { didSet { if syncEntitled != oldValue { Task { await self.applyNetwork() } } } }
    public private(set) var browserState: BrowserState = .idle {
        didSet {
            guard browserState != oldValue else { return }
            ActivityLog.change("bonjour", key: "browser", "Browser: \(Self.describe(browserState))", level: Self.logLevel(browserState))
            if browserState == .permissionDenied { ActivityLog.change("perm", key: "localNetwork", "Local network: denied", level: .warn) }
            if browserState == .browsing { ActivityLog.change("perm", key: "localNetwork", "Local network: allowed") }
        }
    }
    /// FaveShare devices nearby (excluding this one).
    public private(set) var discovered: [PeerEndpoint] = []
    /// What is being advertised now, nil when not advertising.
    public private(set) var advertised: DiscoveryInfo?
    public private(set) var isForeground = false
    public private(set) var isStarted = false

    @ObservationIgnored private let core: SyncControllable
    @ObservationIgnored private let monitor: NetworkPathProviding
    @ObservationIgnored private let advertiser: ServiceAdvertising
    @ObservationIgnored private let browser: ServiceBrowsing
    @ObservationIgnored private var eventsTask: Task<Void, Never>?
    @ObservationIgnored private var browsing = false

    public init(core: SyncControllable, monitor: NetworkPathProviding, advertiser: ServiceAdvertising, browser: ServiceBrowsing) {
        self.core = core
        self.monitor = monitor
        self.advertiser = advertiser
        self.browser = browser
    }

    /// Real platform services for a core.
    public convenience init(core: any LocalPocketCore) {
        self.init(core: CoreAdapter(core), monitor: NetworkMonitor(), advertiser: BonjourAdvertiser(), browser: BonjourBrowser())
    }

    /// Start monitoring. Call once at launch; then drive `enterForeground` / `enterBackground`.
    public func start() {
        guard !isStarted else { return }
        isStarted = true
        browser.onStateChange = { [weak self] st in self?.browserState = st }
        browser.onResults = { [weak self] services in self?.handle(services) }
        monitor.start { [weak self] allowed in
            guard let self else { return }
            self.monitorAllowed = allowed
            Task { await self.applyNetwork() }
        }
        let stream = core.events()
        eventsTask = Task { [weak self] in
            for await e in stream {
                switch e {
                case .membersChanged, .syncStatusChanged, .removedFromGroup:
                    await self?.refreshAdvertisement()
                default: break
                }
            }
        }
    }

    /// Stop everything (tests, sign-out).
    public func shutdown() {
        eventsTask?.cancel()
        eventsTask = nil
        monitor.stop()
        stopDiscovery()
        isStarted = false
    }

    /// App became active: tell the core, advertise and browse, sync.
    public func enterForeground() async {
        isForeground = true
        await core.setForeground(true)
        await applyNetwork()
        if networkAllowed { await core.syncNow() }
    }

    /// App moved to the background. Call inside a background-task window: the core uses it to
    /// finish the current batch and save progress.
    public func enterBackground() async {
        isForeground = false
        stopDiscovery()
        await core.setForeground(false)
    }

    /// Manual "Sync now" / pull to refresh.
    public func syncNow() async {
        await core.syncNow()
    }

    /// Re-query `discoveryInfo()` and update the advertisement.
    public func refreshAdvertisement() async {
        let info = discoveryWanted ? await core.discoveryInfo() : nil
        // State may have changed during the await.
        let wanted = discoveryWanted ? info : nil
        if wanted != advertised {
            if let w = wanted {
                ActivityLog.change("bonjour", key: "advertiser", "Advertising \(w.instanceName) port \(w.port) \(Self.flags(w.txt))")
            } else {
                ActivityLog.change("bonjour", key: "advertiser", "Advertising stopped")
            }
            advertiser.update(wanted)
            advertised = wanted
        }
    }

    // MARK: Internals

    /// Advertise and browse only between `start()` and `shutdown()`, in the foreground, while sync
    /// is allowed. Without the first condition a late network callback or a subscription change
    /// after `shutdown()` would start discovery again.
    private var discoveryWanted: Bool { isStarted && isForeground && networkAllowed }

    private func applyNetwork() async {
        let allowed = (networkOverride ?? monitorAllowed) && syncEntitled
        networkAllowed = allowed
        ActivityLog.change("net", key: "allowed", "Network allowed: \(allowed ? "yes" : "no") (network \(monitorAllowed ? "ok" : "not allowed")\(networkOverride.map { ", override \($0 ? "on" : "off")" } ?? "")\(syncEntitled ? "" : ", subscription inactive"))")
        await core.setNetworkAllowed(allowed)
        await refreshAdvertisement()
        updateBrowser()
    }

    private func updateBrowser() {
        let want = discoveryWanted
        if want && !browsing {
            browsing = true
            browser.start(serviceType: advertised?.serviceType ?? DiscoveryTXT.serviceType)
        } else if !want && browsing {
            browsing = false
            browser.stop()
            discovered = []
            Task { await core.peersChanged([]) }
        }
    }

    private func stopDiscovery() {
        if advertised != nil {
            advertiser.update(nil); advertised = nil
            ActivityLog.change("bonjour", key: "advertiser", "Advertising stopped")
        }
        if browsing { browsing = false; browser.stop() }
        discovered = []
    }

    private func handle(_ services: [DiscoveredService]) {
        let own = advertised?.instanceName
        let peers = services.filter { $0.instanceName != own }.map(\.endpoint)
        discovered = peers
        ActivityLog.change("bonjour", key: "peers", Self.summary(peers))
        Task { await core.peersChanged(peers) }
    }

    // MARK: Activity log

    /// "2 peers: a1b2c3 iphone K7Q g s i -j; …" — instance, kind, short code, has group/shared tag,
    /// accepts invites (i) and join requests (j). No names or content.
    nonisolated static func summary(_ peers: [PeerEndpoint]) -> String {
        guard !peers.isEmpty else { return "Peers: none" }
        let items = peers.map { p in
            [ActivityLog.short(p.instanceName ?? "?"), p.kind.rawValue, p.shortCode ?? "-",
             p.groupTag != nil ? "g" : "-g", p.sharedTag != nil ? "s" : "-s",
             p.acceptsInvites ? "i" : "-i", p.acceptsJoinRequests ? "j" : "-j"].joined(separator: " ")
        }
        return "Peers: \(peers.count): " + items.joined(separator: "; ")
    }

    nonisolated static func flags(_ txt: [String: String]) -> String {
        "txt keys \(txt.keys.sorted().joined(separator: ","))"
    }

    nonisolated static func describe(_ s: BrowserState) -> String {
        switch s {
        case .idle: return "idle"
        case .browsing: return "ready"
        case .permissionDenied: return "permission denied"
        case .waiting(let e): return "waiting (\(e))"
        case .failed(let e): return "failed (\(e))"
        }
    }

    nonisolated static func logLevel(_ s: BrowserState) -> ActivityLog.Level {
        switch s {
        case .permissionDenied, .waiting: return .warn
        case .failed: return .error
        default: return .info
        }
    }
}
