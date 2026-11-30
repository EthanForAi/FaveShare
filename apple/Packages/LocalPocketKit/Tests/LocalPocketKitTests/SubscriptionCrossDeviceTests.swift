import XCTest
@testable import LocalPocketKit

/// A subscription bought on one Apple device shows on the other by itself (one universal purchase
/// for iPhone and Mac), without "Restore Purchases". Modeled without StoreKit: one Apple ID whose
/// App Store status both devices can ask (when online), and per device StoreKit's on-device lists,
/// which do not learn about a purchase made on the other device until StoreKit syncs.
@MainActor
final class SubscriptionCrossDeviceTests: XCTestCase {

    /// The App Store side of one Apple ID.
    private final class AppleID: @unchecked Sendable {
        var subscribed: [EntitlementFact] = []
    }

    /// One device: its own StoreKit lists, plus the shared App Store status when online.
    private final class Device: EntitlementSource, @unchecked Sendable {
        let account: AppleID
        var online = true
        var cachedEntitled: [EntitlementFact] = []
        var cachedLatest: EntitlementFact?
        private(set) var storeAsked = 0
        init(_ account: AppleID) { self.account = account }
        func entitled() async -> [EntitlementFact] { cachedEntitled }
        func latest() async -> EntitlementFact? { cachedLatest }
        func subscribed() async -> [EntitlementFact] {
            storeAsked += 1
            return online ? account.subscribed : []
        }
    }

    private func monthly(expires: Date?, trial: Bool = false, revoked: Bool = false) -> EntitlementFact {
        EntitlementFact(productID: Subscription.monthlyID, expirationDate: expires, revoked: revoked, introductory: trial)
    }

    /// Buying on `device`: StoreKit there knows at once, the App Store too; the other device's
    /// lists stay empty.
    private func buy(on device: Device, in app: Subscription, _ t: EntitlementFact) async {
        device.account.subscribed = [t]
        device.cachedEntitled = [t]
        device.cachedLatest = t
        await app.recordPurchase(t)
    }

    func testBoughtOnIPhoneShowsOnTheMacWithoutRestore() async {
        // Case (scenario 1): iPhone and Mac on one Apple ID, both "Not subscribed". The free month
        // is bought on the iPhone. The Mac's StoreKit lists stay empty (not synced yet). The Mac
        // then checks as it does on its own (comes to the front, or the periodic check).
        // Expected: iPhone active at once; Mac active (trial, same expiry) after its check, its
        // onChange reports true (which turns sync on); no Restore Purchases involved.
        let account = AppleID()
        let phone = Device(account), mac = Device(account)
        let phoneApp = Subscription(alwaysUnlocked: false, source: phone)
        let macApp = Subscription(alwaysUnlocked: false, source: mac)
        var macChanges: [Bool] = []
        macApp.onChange = { macChanges.append($0) }
        await phoneApp.refresh(); await macApp.refresh()
        XCTAssertEqual(phoneApp.state, .inactive)
        XCTAssertEqual(macApp.state, .inactive)

        let end = Date().addingTimeInterval(30 * 86_400)
        await buy(on: phone, in: phoneApp, monthly(expires: end, trial: true))
        XCTAssertEqual(phoneApp.state, .active(expires: end, inTrial: true))
        XCTAssertTrue(mac.cachedEntitled.isEmpty, "the Mac's StoreKit has not synced")

        await macApp.refresh()
        XCTAssertEqual(macApp.state, .active(expires: end, inTrial: true))
        XCTAssertTrue(macApp.allowsPaidFeatures)
        XCTAssertEqual(macChanges, [false, true])
    }

    func testBoughtOnTheMacShowsOnTheIPhoneWithoutRestore() async {
        // Case (scenario 2): the same, the other way round: bought on the Mac, a paid month.
        // Expected: Mac active at once; iPhone active with the same expiry after its next check.
        let account = AppleID()
        let phone = Device(account), mac = Device(account)
        let phoneApp = Subscription(alwaysUnlocked: false, source: phone)
        let macApp = Subscription(alwaysUnlocked: false, source: mac)
        await phoneApp.refresh(); await macApp.refresh()
        let end = Date().addingTimeInterval(30 * 86_400)
        await buy(on: mac, in: macApp, monthly(expires: end))
        XCTAssertEqual(macApp.state, .active(expires: end, inTrial: false))
        XCTAssertEqual(phoneApp.state, .inactive, "not checked yet")
        await phoneApp.refresh()
        XCTAssertEqual(phoneApp.state, .active(expires: end, inTrial: false))
        XCTAssertTrue(phoneApp.allowsPaidFeatures)
    }

    func testOfflineDeviceCatchesUpWhenBackOnline() async {
        // Case: bought on the iPhone while the Mac is offline (its StoreKit lists empty).
        // Expected: the Mac stays "Not subscribed" while offline (nothing to go on), and becomes
        // subscribed at the first check after it is back online.
        let account = AppleID()
        let phone = Device(account), mac = Device(account)
        mac.online = false
        let phoneApp = Subscription(alwaysUnlocked: false, source: phone)
        let macApp = Subscription(alwaysUnlocked: false, source: mac)
        let end = Date().addingTimeInterval(30 * 86_400)
        await buy(on: phone, in: phoneApp, monthly(expires: end, trial: true))
        await macApp.refresh()
        XCTAssertEqual(macApp.state, .inactive)
        mac.online = true
        await macApp.refresh()
        XCTAssertEqual(macApp.state, .active(expires: end, inTrial: true))
    }

    func testOnlyAccessGrantingStoreStatusUnlocks() async {
        // Case: what the App Store says, alone (on-device lists empty):
        //   (a) another product, (b) a refunded transaction, (c) grace period with a past expiry.
        // Expected: (a) and (b) inactive; (c) active with that past expiry (Apple still grants it).
        let account = AppleID()
        let mac = Device(account)
        let app = Subscription(alwaysUnlocked: false, source: mac)
        account.subscribed = [EntitlementFact(productID: "com.other", expirationDate: Date().addingTimeInterval(86_400), revoked: false, introductory: false)]
        await app.refresh()
        XCTAssertEqual(app.state, .inactive)
        account.subscribed = [monthly(expires: Date().addingTimeInterval(86_400), revoked: true)]
        await app.refresh()
        XCTAssertEqual(app.state, .inactive)
        let past = Date().addingTimeInterval(-3_600)
        account.subscribed = [monthly(expires: past)]
        await app.refresh()
        XCTAssertEqual(app.state, .active(expires: past, inTrial: false))
    }

    func testWatchPicksUpAPurchaseOnTheOtherDeviceWhileInFront() async throws {
        // Case: the Mac app is open and in front, not subscribed, and nobody switches windows
        // (so no "became active" refresh). The user subscribes on the iPhone.
        // Expected: the periodic check turns the Mac subscribed within a few intervals, then it
        // stops asking the App Store while subscribed.
        let account = AppleID()
        let mac = Device(account)
        let app = Subscription(alwaysUnlocked: false, source: mac)
        app.isInForeground = { true }
        await app.refresh()
        XCTAssertEqual(app.state, .inactive)
        app.watch(foreground: .milliseconds(40), background: .seconds(60))
        defer { app.stopWatching() }
        let end = Date().addingTimeInterval(30 * 86_400)
        account.subscribed = [monthly(expires: end, trial: true)]
        try await waitUntil { app.state == .active(expires: end, inTrial: true) }
        let asked = mac.storeAsked
        try await Task.sleep(for: .milliseconds(250))
        XCTAssertEqual(mac.storeAsked, asked, "no more checks while subscribed")
    }

    func testWatchChecksRarelyInTheBackground() async throws {
        // Case: not subscribed, FaveShare in the background (Mac menu bar), short foreground
        // interval and a long background one.
        // Expected: no App Store check during 300 ms in the background; once in front, checks
        // resume and pick up the subscription.
        let account = AppleID()
        let mac = Device(account)
        let app = Subscription(alwaysUnlocked: false, source: mac)
        var front = false
        app.isInForeground = { front }
        await app.refresh()
        let before = mac.storeAsked
        app.watch(foreground: .milliseconds(40), background: .seconds(60))
        defer { app.stopWatching() }
        let end = Date().addingTimeInterval(30 * 86_400)
        account.subscribed = [monthly(expires: end)]
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(mac.storeAsked, before)
        XCTAssertEqual(app.state, .inactive)
        front = true
        try await waitUntil { app.state == .active(expires: end, inTrial: false) }
    }

    func testWatchNeverRunsForUnlockedOrForcedBuilds() async throws {
        // Case: an always-unlocked build and a forced "inactive" one, both watching with a tiny
        // interval while the App Store says subscribed.
        // Expected: the App Store is never asked and the states stay as they were.
        let account = AppleID()
        account.subscribed = [monthly(expires: Date().addingTimeInterval(86_400))]
        let a = Device(account), b = Device(account)
        let unlocked = Subscription(alwaysUnlocked: true, source: a)
        let forced = Subscription(alwaysUnlocked: false, forced: .inactive, source: b)
        unlocked.watch(foreground: .milliseconds(20)); forced.watch(foreground: .milliseconds(20))
        try await Task.sleep(for: .milliseconds(150))
        XCTAssertEqual(a.storeAsked + b.storeAsked, 0)
        XCTAssertEqual(unlocked.state, .active(expires: nil, inTrial: false))
        XCTAssertEqual(forced.state, .inactive)
    }

    func testOnDeviceListsStillCountWhenTheStoreSaysNothing() async {
        // Case: offline, but this device's StoreKit already lists the subscription.
        // Expected: active (the App Store status only ever adds; it never takes access away).
        let account = AppleID()
        let phone = Device(account)
        phone.online = false
        let end = Date().addingTimeInterval(86_400)
        phone.cachedEntitled = [monthly(expires: end)]
        let app = Subscription(alwaysUnlocked: false, source: phone)
        await app.refresh()
        XCTAssertEqual(app.state, .active(expires: end, inTrial: false))
    }

    private func waitUntil(_ condition: @MainActor () -> Bool, timeout: Duration = .seconds(3)) async throws {
        let deadline = ContinuousClock.now + timeout
        while !condition() {
            if ContinuousClock.now > deadline { XCTFail("timed out"); return }
            try await Task.sleep(for: .milliseconds(10))
        }
    }
}
