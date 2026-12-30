import Foundation
import Observation
import StoreKit

/// FaveShare's one auto-renewable subscription: $0.99 a month with a one-month free trial for new
/// subscribers (an App Store introductory offer). The iPhone and Mac App Store apps are one
/// universal purchase, so a subscription bought on either unlocks both for the same Apple ID.
///
/// Checked on the device only, with StoreKit 2's Apple-signed transactions; there is no server.
/// Without an active subscription the library stays viewable and shareable; adding favorites and
/// syncing need it (`allowsPaidFeatures`).
@MainActor
@Observable
public final class Subscription {
    /// The product in App Store Connect (subscription group "FaveShare").
    nonisolated public static let monthlyID = "com.localpocket.faveshare.monthly"
    nonisolated public static let productIDs: [String] = [monthlyID]

    /// Standard Apple EULA (Terms of Use) and FaveShare's privacy policy, shown on the paywall.
    public static let termsURL = URL(string: "https://www.apple.com/legal/internet-services/itunes/dev/stdeula/")!
    public static let privacyURL = URL(string: "https://faveshare.wiseengage.ai/privacy.html")!

    public enum State: Equatable, Sendable {
        /// Not known yet (the first moment after launch).
        case checking
        case active(expires: Date?, inTrial: Bool)
        case inactive
    }

    public private(set) var state: State {
        didSet {
            if state != oldValue { onChange?(allowsPaidFeatures) }
            ActivityLog.setSubscription(logDescription)
        }
    }

    /// The state for the activity log ("active (trial, until 2026-12-31)", "none", …).
    public var logDescription: String {
        switch state {
        case .checking: return "checking"
        case .inactive: return "none"
        case .active(let expires, let inTrial):
            var s = alwaysUnlocked ? "unlocked" : (inTrial ? "active (trial)" : "active")
            if let expires { s += " until \(ISO8601DateFormatter().string(from: expires))" }
            return s
        }
    }
    /// Called on the main actor whenever the state changes, with `allowsPaidFeatures`.
    @ObservationIgnored public var onChange: ((Bool) -> Void)?
    /// Builds that never charge: the direct-download Mac app, demo/mock data, UI tests.
    public let alwaysUnlocked: Bool

    @ObservationIgnored private var updatesTask: Task<Void, Never>?
    @ObservationIgnored private var started = false
    /// A fixed state for tests and screenshots: StoreKit is never asked.
    @ObservationIgnored private let isForced: Bool
    @ObservationIgnored private let source: EntitlementSource
    /// The newest verified transaction for our product that this app saw itself: a purchase made
    /// in its paywall, or one `Transaction.updates` delivered (renewal, refund, a purchase on
    /// another device, or the same purchase again). Right after a purchase StoreKit's
    /// `currentEntitlements` and `Transaction.latest` can still be empty for a while (TestFlight
    /// and sandbox especially), so this one counts too, while it is not expired or refunded.
    @ObservationIgnored private var justPurchased: EntitlementFact?

    /// `forced`: a fixed state for tests and screenshots (`-LPSubscription active|inactive`).
    /// `source`: where entitlements come from (StoreKit; a stub in tests).
    public init(alwaysUnlocked: Bool, forced: State? = nil, source: EntitlementSource = StoreKitEntitlements()) {
        self.alwaysUnlocked = alwaysUnlocked
        self.source = source
        self.isForced = forced != nil
        if let forced {
            state = forced
            started = true          // never asks StoreKit
        } else {
            state = alwaysUnlocked ? .active(expires: nil, inTrial: false) : .checking
        }
    }

    /// True while paid features may be used. Also true while still checking, so nothing flashes
    /// locked at launch; a real "inactive" answer arrives within a moment.
    public var allowsPaidFeatures: Bool {
        if alwaysUnlocked { return true }
        return state != .inactive
    }

    public var isInTrial: Bool {
        if case .active(_, true) = state { return true }
        return false
    }

    /// Listen for purchases, renewals, refunds and Family Sharing changes, and read the current
    /// entitlement. Call once at launch.
    public func start() {
        ActivityLog.setSubscription(logDescription)
        guard !started, !alwaysUnlocked else { return }
        started = true
        updatesTask = Task { [weak self] in
            for await result in Transaction.updates {
                var fact: EntitlementFact?
                if case .verified(let t) = result {
                    await t.finish()
                    fact = EntitlementFact(t)
                }
                await self?.storeReported(fact)
            }
        }
        Task { await refresh() }
        watch()
    }

    /// StoreKit delivered a transaction by itself (renewal, refund, a purchase on another device,
    /// or the purchase just made here, delivered again). That transaction is the newest word on
    /// our product: it replaces what this app knew, so a refund ends access and a renewal or the
    /// same purchase keeps it, even while StoreKit's own lists have not caught up. Before this,
    /// any update threw the just-made purchase away, and with `currentEntitlements` still empty
    /// the app fell back to "Not subscribed" until it was restarted.
    /// `fact` nil (unverified, or another product): only StoreKit's lists are read again.
    func storeReported(_ fact: EntitlementFact? = nil) async {
        if let fact, Self.productIDs.contains(fact.productID) {
            justPurchased = fact
            _ = countAtOnce(fact)
        }
        await refresh()
    }

    /// Re-reads the entitlement: StoreKit's on-device lists (work offline) and, when online, the
    /// App Store's own status for this Apple ID. The status is what makes a subscription bought on
    /// the other device (iPhone ↔ Mac, one universal purchase) show here by itself: the on-device
    /// lists can miss it for a long time, until StoreKit syncs or the user taps Restore Purchases.
    /// Called at launch, after StoreKit events, each time the app comes to the foreground, and by
    /// `watch` while not subscribed.
    public func refresh() async {
        guard !alwaysUnlocked, !isForced else { return }
        let entitled = await source.entitled()
        let latest = await source.latest()
        let store = await source.subscribed()
        state = Self.decide(entitled: entitled + store, latest: latest, purchased: justPurchased, now: Date())
    }

    // MARK: Checking again while not subscribed

    /// How often `watch` checks while not subscribed: often while FaveShare is in front (the user
    /// may be subscribing on the other device right now), rarely in the background (the Mac app
    /// keeps running from the menu bar, and sync stays off until the subscription shows).
    nonisolated public static let foregroundRecheck: Duration = .seconds(30)
    nonisolated public static let backgroundRecheck: Duration = .seconds(300)
    /// Whether FaveShare is in front; set by the app (the Mac: NSApp.isActive).
    @ObservationIgnored public var isInForeground: @MainActor () -> Bool = { true }
    @ObservationIgnored private var watchTask: Task<Void, Never>?
    @ObservationIgnored private var lastCheck = ContinuousClock.now

    /// While not subscribed, reads the entitlement again every `foreground` (in front) or
    /// `background` (otherwise). Stops checking once subscribed (a lapse is caught by StoreKit's
    /// updates and the foreground refresh). Started by `start()`; tests pass short intervals.
    func watch(foreground: Duration = foregroundRecheck, background: Duration = backgroundRecheck) {
        guard !alwaysUnlocked, !isForced else { return }
        watchTask?.cancel()
        lastCheck = .now
        watchTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: foreground)
                guard !Task.isCancelled, let self else { return }
                if case .active = self.state { self.lastCheck = .now; continue }
                let due = self.isInForeground() ? foreground : background
                guard ContinuousClock.now - self.lastCheck >= due else { continue }
                self.lastCheck = .now
                await self.refresh()
            }
        }
    }

    /// Stops `watch` (tests; the apps keep it for their lifetime).
    func stopWatching() {
        watchTask?.cancel()
        watchTask = nil
    }

    /// The paywall's purchase finished (`onInAppPurchaseCompletion`). With that modifier the app
    /// must finish the transaction itself; the verified transaction counts at once, even before
    /// `currentEntitlements` lists it. `buyAgain` starts the same purchase once more (see
    /// `handlePurchase`). True when the user is subscribed now, so the paywall can close.
    public func purchaseCompleted(_ result: Result<Product.PurchaseResult, any Error>,
                                  buyAgain: () async -> Result<Product.PurchaseResult, any Error>) async -> Bool {
        await handlePurchase(await Self.finish(result)) { await Self.finish(await buyAgain()) }
    }

    /// Logs a purchase result, finishes its transaction and returns it (nil: nothing was bought).
    private static func finish(_ result: Result<Product.PurchaseResult, any Error>) async -> EntitlementFact? {
        switch result {
        case .success(.success(.verified(let t))):
            let end = t.expirationDate.map { " until \(ISO8601DateFormatter().string(from: $0))" } ?? ""
            ActivityLog.info("purchase", "Purchase completed (verified)\(end)")
            await t.finish()
            return EntitlementFact(t)
        case .success(.success(.unverified(_, let e))): ActivityLog.warn("purchase", "Purchase unverified: \(e.localizedDescription)")
        case .success(.userCancelled): ActivityLog.info("purchase", "Purchase cancelled")
        case .success(.pending): ActivityLog.info("purchase", "Purchase pending")
        case .success: ActivityLog.info("purchase", "Purchase result unknown")
        case .failure(let e): ActivityLog.warn("purchase", "Purchase failed: \(e.localizedDescription)")
        }
        return nil
    }

    /// What a finished purchase means. When an earlier subscription has ended, StoreKit can report
    /// success but hand back that old transaction and sell nothing (seen in TestFlight on the Mac,
    /// 31 Dec 2026: the paywall closed and the app stayed "Not subscribed"). The old one is
    /// finished by then, so the same purchase is started once more; Apple asks the user to confirm
    /// it like any other. True when subscribed now.
    func handlePurchase(_ bought: EntitlementFact?, buyAgain: () async -> EntitlementFact?) async -> Bool {
        guard let bought else { await refresh(); return isActive }
        if countAtOnce(bought) { Task { await refresh() }; return true }
        await refresh()
        if isActive { return true }
        ActivityLog.warn("purchase", "StoreKit returned an old transaction instead of a purchase; buying once more")
        guard let second = await buyAgain() else { await refresh(); return isActive }
        if countAtOnce(second) { Task { await refresh() }; return true }
        await refresh()
        return isActive
    }

    private var isActive: Bool {
        if case .active = state { return true }
        return false
    }

    /// A valid transaction for our product subscribes the user right away. StoreKit's lists are read
    /// afterwards: they can take minutes to answer. False: it grants nothing (expired, refunded,
    /// another product).
    private func countAtOnce(_ fact: EntitlementFact) -> Bool {
        guard !alwaysUnlocked, !isForced else { return isActive }
        let now = Self.decide(entitled: [], latest: nil, purchased: fact, now: Date())
        guard case .active = now else { return false }
        justPurchased = fact
        state = now
        return true
    }

    /// The rule: an entitlement StoreKit lists for our product counts (also in the billing grace
    /// period, when its expiry date has passed but Apple still grants access); otherwise the
    /// newest transaction, or a purchase just made here, counts while it has not expired.
    nonisolated static func decide(entitled: [EntitlementFact], latest: EntitlementFact?, purchased: EntitlementFact?,
                                   now: Date) -> State {
        let ours = { (f: EntitlementFact) in Subscription.productIDs.contains(f.productID) && !f.revoked }
        if let f = entitled.first(where: ours) {
            return .active(expires: f.expirationDate, inTrial: f.introductory)
        }
        for f in [latest, purchased].compactMap({ $0 }) where ours(f) {
            if let end = f.expirationDate, end <= now { continue }
            return .active(expires: f.expirationDate, inTrial: f.introductory)
        }
        return .inactive
    }

    /// "Restore Purchases": syncs transactions with the App Store (may ask the user to sign in).
    public func restore() async {
        ActivityLog.ui("Tapped Restore Purchases")
        do { try await AppStore.sync() } catch { ActivityLog.warn("purchase", "Restore failed: \(error.localizedDescription)") }
        await refresh()
        ActivityLog.info("purchase", "Restore finished: \(logDescription)")
    }

    /// Parses `-LPSubscription active|trial|inactive` (Debug and UI tests).
    public static func forcedState(_ value: String?) -> State? {
        switch value?.lowercased() {
        case "active": return .active(expires: nil, inTrial: false)
        case "trial": return .active(expires: nil, inTrial: true)
        case "inactive": return .inactive
        default: return nil
        }
    }
}

/// One transaction, reduced to what `Subscription.decide` needs.
public struct EntitlementFact: Equatable, Sendable {
    public var productID: String
    public var expirationDate: Date?
    public var revoked: Bool
    public var introductory: Bool

    public init(productID: String, expirationDate: Date?, revoked: Bool, introductory: Bool) {
        self.productID = productID; self.expirationDate = expirationDate
        self.revoked = revoked; self.introductory = introductory
    }

    init(_ t: Transaction) {
        self.init(productID: t.productID, expirationDate: t.expirationDate,
                  revoked: t.revocationDate != nil, introductory: t.offerType == .introductory)
    }
}

/// Where `Subscription` reads entitlements from.
public protocol EntitlementSource: Sendable {
    /// What the customer is entitled to now (verified transactions only).
    func entitled() async -> [EntitlementFact]
    /// The newest verified transaction for the monthly product, if any.
    func latest() async -> EntitlementFact?
    /// What the App Store itself says now about this Apple ID's subscription (needs the network):
    /// the subscriptions that grant access (subscribed, or in the billing grace period). Includes
    /// one bought on another device before this device's StoreKit has synced it. Empty when
    /// offline, not subscribed, or the App Store can't be asked.
    func subscribed() async -> [EntitlementFact]
}

/// StoreKit 2 on the device.
public struct StoreKitEntitlements: EntitlementSource {
    public init() {}

    public func entitled() async -> [EntitlementFact] {
        var out: [EntitlementFact] = []
        for await result in Transaction.currentEntitlements {
            if case .verified(let t) = result { out.append(EntitlementFact(t)) }
        }
        return out
    }

    public func latest() async -> EntitlementFact? {
        guard let result = await Transaction.latest(for: Subscription.monthlyID),
              case .verified(let t) = result else { return nil }
        return EntitlementFact(t)
    }

    /// Gives up after `timeout` (a slow or captive network must not hold up a refresh or the
    /// share sheet); the on-device lists still count then.
    public func subscribed() async -> [EntitlementFact] {
        await withTaskGroup(of: [EntitlementFact]?.self) { group in
            group.addTask { await Self.askAppStore() }
            group.addTask { try? await Task.sleep(for: .seconds(6)); return nil }
            let first = await group.next() ?? nil
            group.cancelAll()
            return first ?? []
        }
    }

    private static func askAppStore() async -> [EntitlementFact] {
        guard let product = try? await Product.products(for: Subscription.productIDs).first,
              let group = product.subscription?.subscriptionGroupID,
              let statuses = try? await Product.SubscriptionInfo.status(for: group) else { return [] }
        return statuses.compactMap { status in
            guard status.state == .subscribed || status.state == .inGracePeriod,
                  case .verified(let t) = status.transaction else { return nil }
            return EntitlementFact(t)
        }
    }
}
