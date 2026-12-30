import XCTest
import StoreKit
@testable import LocalPocketKit

/// `Subscription` without a StoreKit session: constants, the state × alwaysUnlocked × forced
/// matrix, `forcedState` parsing, and the guards that keep unlocked / forced instances away from
/// StoreKit. Nothing here calls `refresh()` or `restore()` on an instance that would ask the store.
@MainActor
final class SubscriptionTests: XCTestCase {

    func testProductConstants() {
        // Case: the product id list and the legal links.
        // Expected: one monthly product; Apple's standard EULA; FaveShare's privacy page.
        XCTAssertEqual(Subscription.monthlyID, "com.localpocket.faveshare.monthly")
        XCTAssertEqual(Subscription.productIDs, ["com.localpocket.faveshare.monthly"])
        XCTAssertEqual(Subscription.termsURL.absoluteString, "https://www.apple.com/legal/internet-services/itunes/dev/stdeula/")
        XCTAssertEqual(Subscription.privacyURL.absoluteString, "https://faveshare.wiseengage.ai/privacy.html")
    }

    func testInitialStateMatrix() {
        // Case: every combination of alwaysUnlocked (yes/no) and forced state (none, checking,
        // active, active in trial, active with an expiry date, inactive).
        // Expected: per row, the stored state, whether paid features are allowed, whether it is a trial, and alwaysUnlocked as given.
        // - no forced state: unlocked builds start active, store builds start checking;
        // - a forced state is stored as given;
        // - paid features are refused only for (not unlocked, inactive);
        // - the trial flag follows the state alone.
        let expiry = Date(timeIntervalSince1970: 1_800_000_000)
        typealias S = Subscription.State
        let table: [(label: String, unlocked: Bool, forced: S?, state: S, allows: Bool, trial: Bool)] = [
            ("store build, nothing forced", false, nil, .checking, true, false),
            ("unlocked build, nothing forced", true, nil, .active(expires: nil, inTrial: false), true, false),
            ("store, forced checking", false, .checking, .checking, true, false),
            ("unlocked, forced checking", true, .checking, .checking, true, false),
            ("store, forced active", false, .active(expires: nil, inTrial: false), .active(expires: nil, inTrial: false), true, false),
            ("unlocked, forced active", true, .active(expires: nil, inTrial: false), .active(expires: nil, inTrial: false), true, false),
            ("store, forced trial", false, .active(expires: nil, inTrial: true), .active(expires: nil, inTrial: true), true, true),
            ("unlocked, forced trial", true, .active(expires: nil, inTrial: true), .active(expires: nil, inTrial: true), true, true),
            ("store, forced active with expiry", false, .active(expires: expiry, inTrial: false), .active(expires: expiry, inTrial: false), true, false),
            ("store, forced trial with expiry", false, .active(expires: expiry, inTrial: true), .active(expires: expiry, inTrial: true), true, true),
            ("store, forced inactive", false, .inactive, .inactive, false, false),
            ("unlocked, forced inactive", true, .inactive, .inactive, true, false),
        ]
        for row in table {
            let s = Subscription(alwaysUnlocked: row.unlocked, forced: row.forced)
            XCTAssertEqual(s.state, row.state, row.label)
            XCTAssertEqual(s.allowsPaidFeatures, row.allows, row.label)
            XCTAssertEqual(s.isInTrial, row.trial, row.label)
            XCTAssertEqual(s.alwaysUnlocked, row.unlocked, row.label)
        }
    }

    func testForcedStateParsing() {
        // Case: the `-LPSubscription` launch value in different spellings, and values that are not states.
        // Expected: active / trial / inactive in any letter case; nil for anything else (including
        // "store", padded or empty input and nil).
        typealias S = Subscription.State
        let table: [(String?, S?)] = [
            ("active", .active(expires: nil, inTrial: false)), ("ACTIVE", .active(expires: nil, inTrial: false)),
            ("Active", .active(expires: nil, inTrial: false)),
            ("trial", .active(expires: nil, inTrial: true)), ("TRIAL", .active(expires: nil, inTrial: true)),
            ("inactive", .inactive), ("InActive", .inactive),
            (nil, nil), ("", nil), ("store", nil), ("checking", nil), ("expired", nil), (" active", nil), ("active ", nil),
            ("yes", nil), ("1", nil), ("in-active", nil),
        ]
        for (value, expected) in table {
            XCTAssertEqual(Subscription.forcedState(value), expected, "\"\(value ?? "nil")\"")
        }
    }

    func testStateEquality() {
        // Case: states that differ in case, expiry date or trial flag.
        // Expected: equal only when all three match.
        typealias S = Subscription.State
        let d1 = Date(timeIntervalSince1970: 1), d2 = Date(timeIntervalSince1970: 2)
        XCTAssertEqual(S.checking, .checking)
        XCTAssertEqual(S.inactive, .inactive)
        XCTAssertNotEqual(S.checking, .inactive)
        XCTAssertEqual(S.active(expires: d1, inTrial: true), .active(expires: d1, inTrial: true))
        XCTAssertNotEqual(S.active(expires: d1, inTrial: true), .active(expires: d2, inTrial: true))
        XCTAssertNotEqual(S.active(expires: d1, inTrial: true), .active(expires: d1, inTrial: false))
        XCTAssertNotEqual(S.active(expires: nil, inTrial: false), .active(expires: d1, inTrial: false))
        XCTAssertNotEqual(S.active(expires: nil, inTrial: false), .checking)
    }

    func testOnChangeIsNotCalledByInit() {
        // Case: create subscriptions in each starting state and only then attach `onChange`.
        // Expected: nothing is reported for the starting state (0 calls).
        var calls: [Bool] = []
        for s in [Subscription(alwaysUnlocked: true), Subscription(alwaysUnlocked: false),
                  Subscription(alwaysUnlocked: false, forced: .inactive), Subscription(alwaysUnlocked: false, forced: .active(expires: nil, inTrial: true))] {
            s.onChange = { calls.append($0) }
        }
        XCTAssertEqual(calls, [])
    }

    func testStartDoesNothingForAlwaysUnlockedBuilds() async {
        // Case: start() (twice) and refresh() on an always-unlocked subscription.
        // Expected: the state stays active without expiry, paid features stay allowed, onChange is
        // never called (StoreKit is not asked).
        let s = Subscription(alwaysUnlocked: true)
        var calls: [Bool] = []
        s.onChange = { calls.append($0) }
        s.start()
        s.start()
        await s.refresh()
        for _ in 0..<20 { await Task.yield() }
        XCTAssertEqual(s.state, .active(expires: nil, inTrial: false))
        XCTAssertTrue(s.allowsPaidFeatures)
        XCTAssertFalse(s.isInTrial)
        XCTAssertEqual(calls, [])
    }

    func testRefreshKeepsAForcedStateOnAlwaysUnlockedBuilds() async {
        // Case: always-unlocked with a forced inactive state; refresh() is called.
        // Expected: the forced state is kept (the refresh guard returns first), features stay allowed, 0 onChange calls.
        let s = Subscription(alwaysUnlocked: true, forced: .inactive)
        var calls: [Bool] = []
        s.onChange = { calls.append($0) }
        await s.refresh()
        XCTAssertEqual(s.state, .inactive)
        XCTAssertTrue(s.allowsPaidFeatures)
        XCTAssertEqual(calls, [])
    }

    func testStartDoesNothingForForcedStates() async {
        // Case: start() (twice) on store-build subscriptions with a forced active, trial and inactive state.
        // Expected: each keeps exactly its forced state and never calls onChange: a forced
        // subscription never asks StoreKit at start.
        typealias S = Subscription.State
        let forced: [S] = [.active(expires: nil, inTrial: false), .active(expires: nil, inTrial: true), .inactive, .checking]
        for state in forced {
            let s = Subscription(alwaysUnlocked: false, forced: state)
            var calls: [Bool] = []
            s.onChange = { calls.append($0) }
            s.start()
            s.start()
            for _ in 0..<50 { await Task.yield() }
            XCTAssertEqual(s.state, state, "\(state)")
            XCTAssertEqual(calls, [], "\(state)")
        }
    }

    // MARK: Entitlement rule and the purchase path (no StoreKit: a stub source)

    private final class StubSource: EntitlementSource, @unchecked Sendable {
        var entitledFacts: [EntitlementFact] = []
        var latestFact: EntitlementFact?
        func entitled() async -> [EntitlementFact] { entitledFacts }
        func latest() async -> EntitlementFact? { latestFact }
        func subscribed() async -> [EntitlementFact] { [] }
    }

    private func fact(_ id: String = Subscription.monthlyID, expires: Date?, revoked: Bool = false, trial: Bool = false) -> EntitlementFact {
        EntitlementFact(productID: id, expirationDate: expires, revoked: revoked, introductory: trial)
    }

    func testDecideTable() {
        // Case: every combination the rule distinguishes, at a fixed "now".
        // Expected: per row the exact state.
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        let future = now.addingTimeInterval(86_400), past = now.addingTimeInterval(-60)
        typealias S = Subscription.State
        let rows: [(String, [EntitlementFact], EntitlementFact?, EntitlementFact?, S)] = [
            ("nothing at all", [], nil, nil, .inactive),
            ("entitled, renews in a day", [fact(expires: future)], nil, nil, .active(expires: future, inTrial: false)),
            ("entitled free month", [fact(expires: future, trial: true)], nil, nil, .active(expires: future, inTrial: true)),
            ("entitled with a past expiry (billing grace period): Apple still grants it", [fact(expires: past)], nil, nil, .active(expires: past, inTrial: false)),
            ("entitled but refunded", [fact(expires: future, revoked: true)], nil, nil, .inactive),
            ("entitled to another product only", [fact("com.other", expires: future)], nil, nil, .inactive),
            ("not listed yet, newest transaction valid", [], fact(expires: future), nil, .active(expires: future, inTrial: false)),
            ("not listed, newest transaction expired", [], fact(expires: past), nil, .inactive),
            ("not listed, newest transaction refunded", [], fact(expires: future, revoked: true), nil, .inactive),
            ("not listed, nothing newest, just purchased (free month)", [], nil, fact(expires: future, trial: true), .active(expires: future, inTrial: true)),
            ("just purchased but already expired", [], nil, fact(expires: past), .inactive),
            ("no expiry date (non-expiring)", [], fact(expires: nil), nil, .active(expires: nil, inTrial: false)),
            ("entitled wins over newest", [fact(expires: future, trial: true)], fact(expires: past), nil, .active(expires: future, inTrial: true)),
        ]
        for (label, entitled, latest, purchased, want) in rows {
            XCTAssertEqual(Subscription.decide(entitled: entitled, latest: latest, purchased: purchased, now: now), want, label)
        }
    }

    func testAPurchaseCountsWhileStoreKitStillListsNothing() async {
        // Case (the reported bug): not subscribed; the user buys the free month in the paywall;
        // right afterwards StoreKit's entitlement list and newest transaction are still empty.
        // Expected: active in trial at once, paid features allowed, onChange called with true;
        // a later refresh with StoreKit still empty keeps it active.
        let src = StubSource()
        let sub = Subscription(alwaysUnlocked: false, source: src)
        var changes: [Bool] = []
        sub.onChange = { changes.append($0) }
        await sub.refresh()
        XCTAssertEqual(sub.state, .inactive)
        XCTAssertFalse(sub.allowsPaidFeatures)
        let end = Date().addingTimeInterval(30 * 86_400)
        await sub.recordPurchase(fact(expires: end, trial: true))
        XCTAssertEqual(sub.state, .active(expires: end, inTrial: true))
        XCTAssertTrue(sub.allowsPaidFeatures)
        XCTAssertTrue(sub.isInTrial)
        XCTAssertEqual(changes, [false, true])
        await sub.refresh()
        XCTAssertEqual(sub.state, .active(expires: end, inTrial: true))
    }

    func testStoreKitTakesOverOnceItReportsATransaction() async {
        // Case: a purchase was recorded; then StoreKit delivers an update (here: a refund of it,
        // so it lists nothing, the newest transaction is revoked and the delivered one too).
        // Expected: StoreKit's answer counts: inactive.
        let src = StubSource()
        let sub = Subscription(alwaysUnlocked: false, source: src)
        let end = Date().addingTimeInterval(30 * 86_400)
        await sub.recordPurchase(fact(expires: end, trial: true))
        XCTAssertTrue(sub.allowsPaidFeatures)
        src.latestFact = fact(expires: end, revoked: true)
        await sub.storeReported(fact(expires: end, revoked: true))
        XCTAssertEqual(sub.state, .inactive)
    }

    func testThePurchaseDeliveredAgainByStoreKitKeepsItSubscribed() async {
        // Case (reported again 30 Nov 2026, build 15, first launch): not subscribed; the user buys
        // the free month in the paywall; StoreKit then delivers the same transaction through
        // Transaction.updates while currentEntitlements and Transaction.latest are still empty
        // (TestFlight / sandbox lag); later StoreKit lists it.
        // Expected: active in trial after the purchase, still active after the update (before the
        // fix: "Not subscribed" until the app was restarted), and still active once listed.
        let src = StubSource()
        let sub = Subscription(alwaysUnlocked: false, source: src)
        await sub.refresh()
        XCTAssertEqual(sub.state, .inactive)
        let end = Date().addingTimeInterval(30 * 86_400)
        let bought = fact(expires: end, trial: true)
        await sub.recordPurchase(bought)
        XCTAssertEqual(sub.state, .active(expires: end, inTrial: true))
        await sub.storeReported(bought)
        XCTAssertEqual(sub.state, .active(expires: end, inTrial: true))
        await sub.refresh()
        XCTAssertEqual(sub.state, .active(expires: end, inTrial: true))
        src.entitledFacts = [bought]
        await sub.refresh()
        XCTAssertEqual(sub.state, .active(expires: end, inTrial: true))
    }

    func testAPurchaseThatOnlyArrivesThroughUpdatesCounts() async {
        // Case: the paywall's completion never reports the purchase (StoreKit handled it, or the
        // app was in the background), and StoreKit delivers it only through Transaction.updates
        // while its lists are still empty. Also: an update for another product, and an unverified
        // one (nil).
        // Expected: active from the delivered transaction; the other product and nil change nothing.
        let src = StubSource()
        let sub = Subscription(alwaysUnlocked: false, source: src)
        await sub.refresh()
        let end = Date().addingTimeInterval(30 * 86_400)
        await sub.storeReported(fact("com.other", expires: end))
        XCTAssertEqual(sub.state, .inactive)
        await sub.storeReported(nil)
        XCTAssertEqual(sub.state, .inactive)
        await sub.storeReported(fact(expires: end, trial: true))
        XCTAssertEqual(sub.state, .active(expires: end, inTrial: true))
        await sub.storeReported(fact("com.other", expires: end))
        XCTAssertEqual(sub.state, .active(expires: end, inTrial: true))
    }

    func testARenewalDeliveredByUpdatesReplacesAnExpiredPurchase() async {
        // Case: the recorded purchase has expired; StoreKit delivers the renewal (new expiry).
        // Expected: inactive while only the expired one is known, active with the new expiry after
        // the renewal is delivered.
        let src = StubSource()
        let sub = Subscription(alwaysUnlocked: false, source: src)
        await sub.recordPurchase(fact(expires: Date().addingTimeInterval(-60), trial: true))
        XCTAssertEqual(sub.state, .inactive)
        let next = Date().addingTimeInterval(30 * 86_400)
        await sub.storeReported(fact(expires: next))
        XCTAssertEqual(sub.state, .active(expires: next, inTrial: false))
    }

    func testRefreshNeverOverridesAForcedState() async {
        // Case: a forced state (-LPSubscription active/inactive) while StoreKit would say the
        // opposite; refresh() is now called each time the app comes to the foreground.
        // Expected: the forced state stays.
        let src = StubSource()
        src.entitledFacts = [fact(expires: Date().addingTimeInterval(86_400))]
        let off = Subscription(alwaysUnlocked: false, forced: .inactive, source: src)
        await off.refresh()
        XCTAssertEqual(off.state, .inactive)
        let on = Subscription(alwaysUnlocked: false, forced: .active(expires: nil, inTrial: false), source: StubSource())
        await on.refresh()
        XCTAssertEqual(on.state, .active(expires: nil, inTrial: false))
    }

    func testARecordedPurchaseOfAnotherProductOrARefundDoesNotUnlock() async {
        // Case: recordPurchase with another product id, and with a revoked transaction.
        // Expected: still inactive both times.
        let src = StubSource()
        let sub = Subscription(alwaysUnlocked: false, source: src)
        let end = Date().addingTimeInterval(86_400)
        await sub.recordPurchase(fact("com.other", expires: end))
        XCTAssertEqual(sub.state, .inactive)
        await sub.recordPurchase(fact(expires: end, revoked: true))
        XCTAssertEqual(sub.state, .inactive)
    }

    func testFailedOrCancelledPurchaseJustRefreshes() async {
        // Case: the paywall reports an error, a cancelled purchase and a pending (Ask to Buy)
        // one, while StoreKit lists an existing subscription.
        // Expected: each time the state is read from StoreKit: active as listed.
        let src = StubSource()
        let end = Date().addingTimeInterval(86_400)
        src.entitledFacts = [fact(expires: end)]
        let sub = Subscription(alwaysUnlocked: false, source: src)
        struct Boom: Error {}
        for result: Result<Product.PurchaseResult, any Error> in [.failure(Boom()), .success(.userCancelled), .success(.pending)] {
            _ = await sub.purchaseCompleted(result) { XCTFail("must not buy again"); return result }
            XCTAssertEqual(sub.state, .active(expires: end, inTrial: false))
        }
    }

    // MARK: The first purchase after an old subscription ended (Mac, TestFlight build 35, 31 Dec 2026)

    func testAnOldTransactionInsteadOfThePurchaseBuysOnceMore() async {
        // Case: an earlier subscription has ended; the user taps Subscribe; StoreKit reports success
        // but hands back the old, expired (then: a refunded) transaction and sells nothing; the same
        // purchase started again is real.
        // Expected: the purchase is started again exactly once, the user is subscribed until the new
        // end date after one tap, and the paywall may close (true).
        let old = [fact(expires: Date().addingTimeInterval(-3_600)),
                   fact(expires: Date().addingTimeInterval(86_400), revoked: true)]
        for first in old {
            let sub = Subscription(alwaysUnlocked: false, source: StubSource())
            await sub.refresh()
            let end = Date().addingTimeInterval(30 * 86_400)
            var again = 0
            let close = await sub.handlePurchase(first) { again += 1; return self.fact(expires: end) }
            XCTAssertEqual(again, 1)
            XCTAssertEqual(sub.state, .active(expires: end, inTrial: false))
            XCTAssertTrue(close)
        }
    }

    func testThePaywallStaysOpenWhenNothingWasBought() async {
        // Case: StoreKit hands back the old transaction and the second try is cancelled (nil), or
        // hands back the old one again; or the first purchase itself is cancelled.
        // Expected: never more than one second try, none after a cancelled purchase; still not
        // subscribed, and the paywall stays open (false).
        let old = fact(expires: Date().addingTimeInterval(-3_600))
        let cases: [(EntitlementFact?, EntitlementFact?, Int)] = [(old, nil, 1), (old, old, 1), (nil, old, 0)]
        for (first, second, tries) in cases {
            let sub = Subscription(alwaysUnlocked: false, source: StubSource())
            var again = 0
            let close = await sub.handlePurchase(first) { again += 1; return second }
            XCTAssertEqual(again, tries)
            XCTAssertEqual(sub.state, .inactive)
            XCTAssertFalse(close)
        }
    }

    func testAnOldTransactionWhileAlreadySubscribedBuysNothing() async {
        // Case: StoreKit hands back an old transaction, but the user is subscribed by now (bought on
        // the iPhone a moment ago; the App Store lists it).
        // Expected: subscribed until the listed end date, the paywall may close, no second purchase.
        let src = StubSource()
        let sub = Subscription(alwaysUnlocked: false, source: src)
        await sub.refresh()
        let end = Date().addingTimeInterval(86_400)
        src.entitledFacts = [fact(expires: end)]
        let close = await sub.handlePurchase(fact(expires: Date().addingTimeInterval(-60))) { XCTFail("must not buy again"); return nil }
        XCTAssertEqual(sub.state, .active(expires: end, inTrial: false))
        XCTAssertTrue(close)
    }

    func testThePaywallClosesWithoutWaitingForASlowStore() async {
        // Case: a real purchase while StoreKit's lists never answer.
        // Expected: handlePurchase returns true (the test would hang otherwise) and it is subscribed.
        let end = Date().addingTimeInterval(30 * 86_400)
        let src = SlowSource()
        let sub = Subscription(alwaysUnlocked: false, source: src)
        let close = await sub.handlePurchase(fact(expires: end)) { XCTFail("must not buy again"); return nil }
        XCTAssertTrue(close)
        XCTAssertEqual(sub.state, .active(expires: end, inTrial: false))
        await src.open()
    }

    func testARealPurchaseIsNeverStartedTwice() async {
        // Case: the purchase returns a valid transaction (a free month; one without an end date).
        // Expected: subscribed, the paywall may close, no second purchase.
        for end in [Date().addingTimeInterval(30 * 86_400), nil] as [Date?] {
            let sub = Subscription(alwaysUnlocked: false, source: StubSource())
            let close = await sub.handlePurchase(fact(expires: end, trial: true)) { XCTFail("must not buy again"); return nil }
            XCTAssertEqual(sub.state, .active(expires: end, inTrial: true))
            XCTAssertTrue(close)
        }
    }

    /// A store that does not answer until `open()` (seen on the Mac: 118 s at launch, 30 Dec 2026).
    private actor SlowSource: EntitlementSource {
        private var waiting: [CheckedContinuation<Void, Never>] = []
        private var isOpen = false
        func open() { isOpen = true; waiting.forEach { $0.resume() }; waiting = [] }
        func entitled() async -> [EntitlementFact] {
            if !isOpen { await withCheckedContinuation { waiting.append($0) } }
            return []
        }
        func latest() async -> EntitlementFact? { nil }
        func subscribed() async -> [EntitlementFact] { [] }
    }

    func testAPurchaseCountsBeforeASlowStoreAnswers() async {
        // Case: the user buys (or StoreKit delivers a renewal) while StoreKit's lists do not answer;
        // later they answer with nothing.
        // Expected: subscribed at once, without waiting for the lists, and still after they answer.
        let end = Date().addingTimeInterval(30 * 86_400)
        for delivered in [false, true] {
            let src = SlowSource()
            let sub = Subscription(alwaysUnlocked: false, source: src)
            let done = Task { delivered ? await sub.storeReported(self.fact(expires: end)) : await sub.recordPurchase(self.fact(expires: end)) }
            for _ in 0..<200 { await Task.yield() }
            XCTAssertEqual(sub.state, .active(expires: end, inTrial: false), "delivered: \(delivered)")
            await src.open()
            await done.value
            XCTAssertEqual(sub.state, .active(expires: end, inTrial: false), "delivered: \(delivered)")
        }
    }

    func testUnlockedBuildsIgnoreTheStore() async {
        // Case: an always-unlocked build whose store says nothing.
        // Expected: refresh and recordPurchase leave it active with no expiry.
        let sub = Subscription(alwaysUnlocked: true, source: StubSource())
        await sub.refresh()
        await sub.recordPurchase(fact(expires: Date().addingTimeInterval(-1)))
        XCTAssertEqual(sub.state, .active(expires: nil, inTrial: false))
    }
}

extension Subscription {
    /// A purchase in the paywall that returned `fact`, and StoreKit's lists read after it.
    func recordPurchase(_ fact: EntitlementFact) async {
        _ = await handlePurchase(fact) { nil }
        await refresh()
    }
}
