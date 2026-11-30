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
        didSet { if state != oldValue { onChange?(allowsPaidFeatures) } }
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
        }
        await refresh()
    }

    /// Re-reads the entitlement from StoreKit (works offline from the on-device cache). Called at
    /// launch, after StoreKit events, and each time the app comes to the foreground.
    public func refresh() async {
        guard !alwaysUnlocked, !isForced else { return }
        let entitled = await source.entitled()
        let latest = await source.latest()
        state = Self.decide(entitled: entitled, latest: latest, purchased: justPurchased, now: Date())
    }

    /// The paywall's purchase finished (`onInAppPurchaseCompletion`). With that modifier the app
    /// must finish the transaction itself; the verified transaction counts at once, even before
    /// `currentEntitlements` lists it.
    public func purchaseCompleted(_ result: Result<Product.PurchaseResult, any Error>) async {
        if case .success(.success(let verification)) = result, case .verified(let t) = verification {
            await t.finish()
            await recordPurchase(EntitlementFact(t))
        } else {
            await refresh()
        }
    }

    /// A verified purchase of `fact` just went through.
    func recordPurchase(_ fact: EntitlementFact) async {
        if Self.productIDs.contains(fact.productID) && !fact.revoked {
            justPurchased = fact
        }
        await refresh()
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
        try? await AppStore.sync()
        await refresh()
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
}
