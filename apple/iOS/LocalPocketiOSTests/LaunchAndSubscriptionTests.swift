import XCTest
import LocalPocketKit
import LocalPocketInbox
@testable import LocalPocketiOS

/// Launch arguments (`-LPMock`, `-LPScreen …`, `-LPSubscription …`), the core choice, and the
/// subscription gate on the iPhone model.
@MainActor
final class LaunchOptionsTests: XCTestCase {
    private func defaults(_ values: [String: Any]) -> UserDefaults {
        let d = UserDefaults(suiteName: "lp-launch-\(UUID().uuidString)")!
        for (k, v) in values { d.set(v, forKey: k) }
        return d
    }

    func testDefaultsWithNoArguments() {
        // Case: no LP keys set (unit-test process).
        // Expected: useMock and noClipboardCheck true (forced under XCTest), freshData/forceOnboarding/offWiFi
        // false, simulateMac true (default on), screen and subscription nil.
        let l = LaunchOptions(defaults: defaults([:]))
        XCTAssertTrue(LaunchOptions.isUnitTesting)
        XCTAssertTrue(l.useMock)
        XCTAssertTrue(l.noClipboardCheck)
        XCTAssertFalse(l.freshData)
        XCTAssertFalse(l.forceOnboarding)
        XCTAssertFalse(l.offWiFi)
        XCTAssertTrue(l.simulateMac)
        XCTAssertNil(l.screen)
        XCTAssertNil(l.subscription)
    }

    func testEveryFlagIsRead() {
        // Case: every LP key set as the UI tests pass them (YES strings, LPScreen, LPSubscription).
        // Expected: each option reflects its key; "-LPSimulateMac NO" turns the simulated Mac off.
        let l = LaunchOptions(defaults: defaults([
            "LPMock": "YES", "LPFreshData": "YES", "LPOnboarding": "YES", "LPNoClipboardCheck": "YES",
            "LPSimulateMac": "NO", "LPScreen": "detail:abc", "LPOffWiFi": "YES", "LPSubscription": "trial",
        ]))
        XCTAssertTrue(l.useMock)
        XCTAssertTrue(l.freshData)
        XCTAssertTrue(l.forceOnboarding)
        XCTAssertTrue(l.noClipboardCheck)
        XCTAssertFalse(l.simulateMac)
        XCTAssertEqual(l.screen, "detail:abc")
        XCTAssertTrue(l.offWiFi)
        XCTAssertEqual(l.subscription, "trial")
    }

    func testSimulateMacExplicitYes() {
        // Case: -LPSimulateMac YES.
        // Expected: simulateMac true.
        XCTAssertTrue(LaunchOptions(defaults: defaults(["LPSimulateMac": "YES"])).simulateMac)
    }

    func testMakeCoreUnderTestsIsTheMock() throws {
        // Case: CoreProvider.makeCore with useMock (always under XCTest).
        // Expected: a MockCore named "iPhone", kind .iphone.
        let core = try CoreProvider.makeCore(launch: AppTest.launch())
        let mock = try XCTUnwrap(core as? MockCore)
        XCTAssertEqual(mock.deviceName, "iPhone")
        XCTAssertEqual(mock.deviceKind, .iphone)
    }

    func testFreshDataLocationIsATemporaryFolderOutsideTheAppGroup() {
        // Case: -LPFreshData YES (debug).
        // Expected: <tmp>/LocalPocket-fresh, inAppGroup false (never the real library).
        let loc = CoreProvider.dataLocation(launch: AppTest.launch { $0.freshData = true })
        XCTAssertEqual(loc.url.lastPathComponent, "LocalPocket-fresh")
        XCTAssertTrue(loc.url.path.hasPrefix(FileManager.default.temporaryDirectory.path))
        XCTAssertFalse(loc.inAppGroup)
    }

    func testDeviceNameIsNeverTheGenericIPhone() {
        // Case: the simulator reports a generic or model name.
        // Expected: CoreProvider.deviceName is not "iPhone"/blank; it is the model name when the name is generic.
        let n = CoreProvider.deviceName
        XCTAssertFalse(DeviceModel.isGeneric(n), n)
    }

    // MARK: -LPScreen

    private func screen(_ s: String?, core: MockCore = MockCore(deviceName: "iPhone", kind: .iphone)) async -> AppModel {
        let model = AppTest.model(core, launch: AppTest.launch { $0.screen = s })
        await model.start()
        return model
    }

    func testLaunchScreens() async {
        // Case: each -LPScreen value on a mock with a group.
        // Expected: the tab / sheet / onboarding entry / detail path named in each row; nothing else changed.
        struct Row { var arg: String?; var tab: AppTab; var add = false; var paywall = false; var onboarding: OnboardingEntry? = nil; var path: [String] = [] }
        let rows: [Row] = [
            Row(arg: nil, tab: .favorites),
            Row(arg: "favorites", tab: .favorites),
            Row(arg: "history", tab: .history),
            Row(arg: "devices", tab: .devices),
            Row(arg: "settings", tab: .settings),
            Row(arg: "add", tab: .favorites, add: true),
            Row(arg: "paywall", tab: .favorites, paywall: true),
            Row(arg: "onboarding", tab: .favorites, onboarding: .welcome),
            Row(arg: "nearby", tab: .favorites, onboarding: .welcome),
            Row(arg: "removed", tab: .favorites, onboarding: .removed),
            Row(arg: "detail:f123", tab: .favorites, path: ["f123"]),
            Row(arg: "detail:", tab: .favorites, path: [""]),
            Row(arg: "bogus", tab: .favorites),
            Row(arg: "History", tab: .favorites),   // case-sensitive: an unknown value
        ]
        for r in rows {
            let m = await screen(r.arg)
            let label = r.arg ?? "nil"
            XCTAssertEqual(m.tab, r.tab, label)
            XCTAssertEqual(m.showAddSheet, r.add, label)
            XCTAssertEqual(m.showPaywall, r.paywall, label)
            XCTAssertEqual(m.onboarding, r.onboarding, label)
            XCTAssertEqual(m.favoritesPath, r.path, label)
            XCTAssertNil(m.outgoing, label)
        }
    }

    func testLaunchScreenOverridesOnboardingDecision() async {
        // Case: no group (onboarding would open on welcome) with -LPScreen removed.
        // Expected: the removed start screen.
        let m = await screen("removed", core: MockCore(deviceName: "iPhone", kind: .iphone, hasGroup: false))
        XCTAssertEqual(m.onboarding, .removed)
    }

    func testLaunchScreenAddWithoutSubscriptionOpensTheSheetAnyway() async {
        // Case: -LPScreen add with -LPSubscription inactive (a screenshot/test hook).
        // Expected: the hook opens the add sheet as asked (it does not go through requirePaid); the
        // + button path is gated separately (see testRequirePaid…).
        let model = AppTest.model(MockCore(deviceName: "iPhone", kind: .iphone),
                                  launch: AppTest.launch { $0.screen = "add"; $0.subscription = "inactive" })
        await model.start()
        XCTAssertTrue(model.showAddSheet)
    }
}

@MainActor
final class SubscriptionGateTests: XCTestCase {
    private func model(_ sub: String?) -> AppModel {
        AppTest.model(MockCore(deviceName: "iPhone", kind: .iphone), launch: AppTest.launch { $0.subscription = sub })
    }

    func testForcedStateParsing() {
        // Case: -LPSubscription values.
        // Expected: active/trial/inactive (any case) map to their states; store, empty, bogus and nil give nil.
        let rows: [(String?, Subscription.State?)] = [
            ("active", .active(expires: nil, inTrial: false)), ("ACTIVE", .active(expires: nil, inTrial: false)),
            ("trial", .active(expires: nil, inTrial: true)), ("inactive", .inactive), ("Inactive", .inactive),
            ("store", nil), ("", nil), ("bogus", nil), (nil, nil),
        ]
        for (v, expected) in rows { XCTAssertEqual(Subscription.forcedState(v), expected, v ?? "nil") }
    }

    func testMockWithoutForcedStateIsUnlocked() {
        // Case: -LPMock (unit tests) without -LPSubscription.
        // Expected: alwaysUnlocked, state active, paid features allowed.
        let m = model(nil)
        XCTAssertTrue(m.subscription.alwaysUnlocked)
        XCTAssertEqual(m.subscription.state, .active(expires: nil, inTrial: false))
        XCTAssertTrue(m.subscription.allowsPaidFeatures)
    }

    func testForcedStatesOnTheMock() {
        // Case: each forced state on demo data.
        // Expected: not alwaysUnlocked; allowsPaidFeatures true for active and trial, false for inactive;
        // isInTrial only for trial.
        let rows: [(String, Bool, Bool)] = [("active", true, false), ("trial", true, true), ("inactive", false, false)]
        for (arg, paid, trial) in rows {
            let m = model(arg)
            XCTAssertFalse(m.subscription.alwaysUnlocked, arg)
            XCTAssertEqual(m.subscription.allowsPaidFeatures, paid, arg)
            XCTAssertEqual(m.subscription.isInTrial, trial, arg)
        }
    }

    func testStoreAsksStoreKitAndIsNotUnlocked() {
        // Case: -LPSubscription store on demo data.
        // Expected: not alwaysUnlocked; .checking until StoreKit answers (paid features allowed meanwhile).
        let m = model("store")
        XCTAssertFalse(m.subscription.alwaysUnlocked)
        XCTAssertEqual(m.subscription.state, .checking)
        XCTAssertTrue(m.subscription.allowsPaidFeatures)
    }

    func testRequirePaidPerForcedState() {
        // Case: requirePaid() for each forced state.
        // Expected: inactive → false and the paywall opens; active/trial → true, no paywall.
        for (arg, ok) in [("inactive", false), ("active", true), ("trial", true)] {
            let m = model(arg)
            XCTAssertEqual(m.requirePaid(), ok, arg)
            XCTAssertEqual(m.showPaywall, !ok, arg)
        }
    }

    func testInactiveSubscriptionStopsSyncNetwork() async {
        // Case: -LPSubscription inactive on Wi-Fi.
        // Expected: the coordinator is not entitled; the core is told the network is not allowed
        // (sync status "waiting for Wi-Fi" on the phone), so nothing syncs.
        let core = MockCore(deviceName: "iPhone", kind: .iphone)
        let m = AppTest.model(core, launch: AppTest.launch { $0.subscription = "inactive" })
        await m.start()
        await m.didBecomeActive()
        XCTAssertFalse(m.coordinator.syncEntitled)
        XCTAssertFalse(m.coordinator.networkAllowed)
        let status = await core.syncStatus()
        XCTAssertEqual(status.phase, .waitingForWiFi)
    }

    func testActiveSubscriptionAllowsSyncNetwork() async {
        // Case: -LPSubscription active on Wi-Fi.
        // Expected: entitled, network allowed, phase idle.
        let core = MockCore(deviceName: "iPhone", kind: .iphone)
        let m = AppTest.model(core, launch: AppTest.launch { $0.subscription = "active" })
        await m.start()
        await m.didBecomeActive()
        XCTAssertTrue(m.coordinator.syncEntitled)
        XCTAssertTrue(m.coordinator.networkAllowed)
    }

    func testShareExtensionGetsTheAppsAnswer() async {
        // Case: the app starts with each forced state, and with demo data unlocked (no forced state).
        // Expected: entitlement.json in the App Group says allowed for active, trial and unlocked
        // (no end date), not allowed for inactive — what the Share Extension checks before saving.
        let rows: [(String?, Bool)] = [("active", true), ("trial", true), ("inactive", false), (nil, true)]
        for (arg, allowed) in rows {
            let m = AppTest.model(MockCore(deviceName: "iPhone", kind: .iphone), launch: AppTest.launch { $0.subscription = arg })
            XCTAssertNil(m.group.readEntitlement(), "nothing before start, \(arg ?? "unlocked")")
            await m.start()
            XCTAssertEqual(m.group.readEntitlement(), SharedEntitlement(allowed: allowed, until: nil), arg ?? "unlocked")
            XCTAssertEqual(m.group.readEntitlement()?.allows(), allowed, arg ?? "unlocked")
        }
    }

    func testStillCheckingWritesNothing() async {
        // Case: -LPSubscription store (StoreKit asked for real, still .checking right after start).
        // Expected: no entitlement.json yet, so the extension relies on StoreKit and never sees a guess.
        let m = AppTest.model(MockCore(deviceName: "iPhone", kind: .iphone), launch: AppTest.launch { $0.subscription = "store" })
        m.shareEntitlement()
        XCTAssertEqual(m.subscription.state, .checking)
        XCTAssertNil(m.group.readEntitlement())
    }

    func testDownloadWithoutSubscriptionOpensPaywall() async throws {
        // Case: subscription inactive, on Wi-Fi, Download a remote video.
        // Expected: the paywall opens (sync is what is paused), not "Downloads wait for Wi-Fi."; nothing starts.
        let core = MockCore(deviceName: "iPhone", kind: .iphone)
        let m = AppTest.model(core, launch: AppTest.launch { $0.subscription = "inactive" })
        await m.start()
        await m.didBecomeActive()
        let video = try await core.favorites(FavoriteQuery()).first { $0.kind == .video }!
        await m.download(video.id)
        XCTAssertTrue(m.showPaywall)
        XCTAssertNotEqual(m.toast?.message, "Downloads wait for Wi-Fi.")
        XCTAssertNil(m.transfers[video.id])
    }

    func testAskToJoinWithoutSubscriptionOpensPaywall() async {
        // Case: no group, subscription inactive; Ask to join next to the nearby MacBook Air.
        // Expected: showPaywall true; no request sent (no waiting sheet); onboarding still .welcome; still no group.
        let core = MockCore(deviceName: "iPhone", kind: .iphone, hasGroup: false)
        let m = AppTest.model(core, launch: AppTest.launch { $0.subscription = "inactive" })
        await m.start()
        XCTAssertEqual(m.onboarding, .welcome)
        await m.askToJoin(NearbyDevice(id: "demo-mac", model: "MacBook Air", kind: .mac, shortCode: nil, inOtherGroup: true, canAskToJoin: true))
        XCTAssertTrue(m.showPaywall)
        XCTAssertNil(m.outgoingJoin)
        XCTAssertEqual(m.onboarding, .welcome)
        let coreGroup = try? await core.groupState()
        XCTAssertEqual(coreGroup?.hasGroup, false)
    }

    /// Was an open question from the lead (a forced state was replaced by StoreKit's answer as soon as
    /// something called `refresh()`). Since 30 Nov 2026 `refresh()` also runs each time the app comes
    /// to the foreground, so a forced state must survive it.
    func testForcedStateSurvivesRefresh() async {
        // Case: Subscription forced active (as `-LPSubscription active`), then refresh() (what Restore, a
        // completed purchase and coming to the foreground call) with no StoreKit transactions in this process.
        // Expected: still .active and paid features allowed: a forced state never asks StoreKit.
        let sub = Subscription(alwaysUnlocked: false, forced: .active(expires: nil, inTrial: false))
        XCTAssertTrue(sub.allowsPaidFeatures)
        await sub.refresh()
        XCTAssertEqual(sub.state, .active(expires: nil, inTrial: false))
        XCTAssertTrue(sub.allowsPaidFeatures)
    }
}
