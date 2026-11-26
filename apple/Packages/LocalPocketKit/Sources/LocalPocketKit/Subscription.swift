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
    public static let monthlyID = "com.localpocket.faveshare.monthly"
    public static let productIDs: [String] = [monthlyID]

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

    /// `forced`: a fixed state for tests and screenshots (`-LPSubscription active|inactive`).
    public init(alwaysUnlocked: Bool, forced: State? = nil) {
        self.alwaysUnlocked = alwaysUnlocked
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
                if case .verified(let t) = result { await t.finish() }
                await self?.refresh()
            }
        }
        Task { await refresh() }
    }

    /// Re-reads the entitlement from StoreKit (works offline from the on-device cache).
    public func refresh() async {
        guard !alwaysUnlocked else { return }
        var found: State = .inactive
        for await result in Transaction.currentEntitlements {
            guard case .verified(let t) = result,
                  Self.productIDs.contains(t.productID),
                  t.revocationDate == nil else { continue }
            if let end = t.expirationDate, end < Date() { continue }
            found = .active(expires: t.expirationDate, inTrial: t.offerType == .introductory)
        }
        state = found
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
