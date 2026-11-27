import XCTest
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
}
