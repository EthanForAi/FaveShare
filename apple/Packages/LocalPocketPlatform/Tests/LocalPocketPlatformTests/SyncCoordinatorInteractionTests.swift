import XCTest
import LocalPocketKit
@testable import LocalPocketPlatform

/// Feature interactions through the SyncCoordinator: subscription gating × sync × nearby invites,
/// and the discovery TXT invite field (`i=1`) × foreground / background / subscription.
@MainActor
final class SyncCoordinatorInteractionTests: XCTestCase {

    private func waitUntil(timeout: TimeInterval = 5, _ condition: @escaping @MainActor () async -> Bool) async -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if await condition() { return true }
            try? await Task.sleep(for: .milliseconds(2))
        }
        return await condition()
    }

    private struct Rig {
        let mock: MockCore, coordinator: SyncCoordinator, monitor: CountingMonitor, browser: RecordingBrowser, advertiser: FakeAdvertiser
    }

    private func rig(kind: DeviceKind = .mac, hasGroup: Bool = true) -> Rig {
        let mock = MockCore(deviceName: "Wen's Mac", kind: kind, seed: false, hasGroup: hasGroup)
        mock.demoInviteDelay = .milliseconds(20)
        let mon = CountingMonitor(), br = RecordingBrowser(), adv = FakeAdvertiser()
        let c = SyncCoordinator(core: CoreAdapter(mock), monitor: mon, advertiser: adv, browser: br)
        c.start()
        return Rig(mock: mock, coordinator: c, monitor: mon, browser: br, advertiser: adv)
    }

    // MARK: Subscription gating × sync × invites

    func testLapsedSubscriptionStopsNearbyInvitesUntilItIsBack() async throws {
        // Case: a Mac on Wi-Fi in the foreground; the subscription lapses (syncEntitled = false),
        // then comes back.
        // Expected: while lapsed the core is told the network is not allowed, so the nearby list is
        // empty and sending an invitation throws CoreError.networkNotAllowed; nothing is advertised
        // or browsed. When it is back, the two demo devices are listed and an invitation is sent.
        let r = rig()
        defer { r.coordinator.shutdown() }
        r.monitor.emit(true)
        await r.coordinator.enterForeground()
        let up = await waitUntil { r.coordinator.advertised != nil }
        XCTAssertTrue(up)
        r.coordinator.syncEntitled = false
        let down = await waitUntil { await r.mock.nearbyDevices().isEmpty && r.coordinator.advertised == nil }
        XCTAssertTrue(down)
        XCTAssertFalse(r.browser.running)
        do {
            _ = try await r.mock.invite(nearbyId: "demo-iphone", mine: false)
            XCTFail("an invitation was sent without a subscription")
        } catch let e as CoreError {
            XCTAssertEqual(e, .networkNotAllowed)
        }
        r.coordinator.syncEntitled = true
        let back = await waitUntil { await r.mock.nearbyDevices().count == 2 }
        XCTAssertTrue(back)
        let out = try await r.mock.invite(nearbyId: "demo-iphone", mine: false)
        XCTAssertEqual(out.numberText, "47")
    }

    func testLapsedSubscriptionKeepsLocalFavoritesAndQueuesSync() async throws {
        // Case: two linked mocks; the Mac's subscription lapses (coordinator gate off), the Mac adds a
        // favorite (the app allows nothing more; the core itself still stores it), then the
        // subscription returns.
        // Expected: the library is untouched by the gate (the favorite is there, "waiting"); it does
        // not reach the iPhone while lapsed and arrives after the subscription is back.
        let r = rig()
        defer { r.coordinator.shutdown() }
        let phone = MockCore(deviceName: "iPhone", kind: .iphone, seed: false)
        r.mock.syncDelay = .milliseconds(20)
        phone.syncDelay = .milliseconds(20)
        MockCore.link(r.mock, phone)
        r.monitor.emit(true)
        await r.coordinator.enterForeground()
        r.coordinator.syncEntitled = false
        let off = await waitUntil { await r.mock.syncStatus().phase == .offline }
        XCTAssertTrue(off)
        let id = try await r.mock.createText(title: nil, body: "Saved while lapsed", kind: .text, collectionId: nil)
        let state = try await r.mock.favorite(id: id).summary.delivery
        XCTAssertEqual(state, .waiting)
        let early = await waitUntil(timeout: 0.3) { (try? await phone.favorite(id: id)) != nil }
        XCTAssertFalse(early)
        r.coordinator.syncEntitled = true
        let arrived = await waitUntil { (try? await phone.favorite(id: id)) != nil }
        XCTAssertTrue(arrived)
    }

    func testSubscriptionStateTableDrivesTheInviteGate() async throws {
        // Case, per row: `syncEntitled = subscription.allowsPaidFeatures` for a forced subscription
        // state × always-unlocked, on Wi-Fi in the foreground; then a shared-group and an "Add my
        // device" invitation are sent.
        // Expected: inactive store builds cannot send either kind (networkNotAllowed); checking,
        // active, trial and every unlocked build can send both.
        let table: [(label: String, sub: Subscription, canInvite: Bool)] = [
            ("store inactive", Subscription(alwaysUnlocked: false, forced: .inactive), false),
            ("store checking", Subscription(alwaysUnlocked: false, forced: .checking), true),
            ("store active", Subscription(alwaysUnlocked: false, forced: .active(expires: nil, inTrial: false)), true),
            ("store trial", Subscription(alwaysUnlocked: false, forced: .active(expires: nil, inTrial: true)), true),
            ("unlocked inactive", Subscription(alwaysUnlocked: true, forced: .inactive), true),
            ("unlocked", Subscription(alwaysUnlocked: true), true),
        ]
        for row in table {
            let r = rig()
            r.coordinator.syncEntitled = row.sub.allowsPaidFeatures
            r.monitor.emit(true)
            await r.coordinator.enterForeground()
            let settled = await waitUntil { (r.coordinator.advertised != nil) == row.canInvite && r.coordinator.networkAllowed == row.canInvite }
            XCTAssertTrue(settled, row.label)
            for mine in [false, true] {
                do {
                    let out = try await r.mock.invite(nearbyId: "demo-mac", mine: mine)
                    XCTAssertTrue(row.canInvite, "\(row.label), mine \(mine)")
                    await r.mock.cancelInvite(id: out.id)
                } catch let e as CoreError {
                    XCTAssertFalse(row.canInvite, "\(row.label), mine \(mine)")
                    XCTAssertEqual(e, .networkNotAllowed, "\(row.label), mine \(mine)")
                }
            }
            r.coordinator.shutdown()
        }
    }

    // MARK: Discovery TXT invite field × lifecycle

    func testInviteCapablePeersReachTheCoreOnlyInTheForeground() async {
        // Case: an iPhone in the foreground on Wi-Fi browses and finds a 1.1 Mac (TXT i=1) and a 1.0
        // Mac (no i); then it goes to the background; then the browser reports late results.
        // Expected: in the foreground both reach `discovered` with acceptsInvites true / false; in
        // the background the list is emptied, and the late results are not forwarded (the browser
        // is stopped) — `discovered` stays empty.
        let r = rig(kind: .iphone)
        defer { r.coordinator.shutdown() }
        r.monitor.emit(true)
        await r.coordinator.enterForeground()
        let browsing = await waitUntil { r.browser.running }
        XCTAssertTrue(browsing)
        let new = DiscoveryTXT.endpoint(host: "mac1.local.", port: 47_600, txt: DiscoveryTXT.decode(DiscoveryTXT.encode(["k": "mac", "n": "MacBook Air", "c": "0937", "i": "1"])), instanceName: "lp-new")
        let old = DiscoveryTXT.endpoint(host: "mac2.local", port: 47_600, txt: ["k": "mac", "n": "Mac"], instanceName: "lp-old")
        let results = [DiscoveredService(instanceName: "lp-new", endpoint: new), DiscoveredService(instanceName: "lp-old", endpoint: old)]
        r.browser.onResults?(results)
        XCTAssertEqual(r.coordinator.discovered.map(\.acceptsInvites), [true, false])
        XCTAssertEqual(r.coordinator.discovered.map(\.name), ["MacBook Air", "Mac"])
        await r.coordinator.enterBackground()
        XCTAssertEqual(r.coordinator.discovered, [])
        XCTAssertFalse(r.browser.running)
        let coreInfo = await r.mock.discoveryInfo()
        XCTAssertNil(coreInfo, "a phone in the background advertises nothing, so it cannot be invited")
    }

    func testInviteCapablePeersAreClearedWhenTheSubscriptionLapses() async {
        // Case: a Mac browsing with a 1.1 peer found; the subscription lapses.
        // Expected: the peer list is emptied and the browser stops, like leaving Wi-Fi.
        let r = rig()
        defer { r.coordinator.shutdown() }
        r.monitor.emit(true)
        await r.coordinator.enterForeground()
        _ = await waitUntil { r.browser.running }
        let peer = DiscoveryTXT.endpoint(host: "phone.local", port: 1, txt: ["k": "iphone", "n": "iPhone 17", "i": "1"], instanceName: "lp-p")
        r.browser.onResults?([DiscoveredService(instanceName: "lp-p", endpoint: peer)])
        XCTAssertEqual(r.coordinator.discovered.first?.acceptsInvites, true)
        r.coordinator.syncEntitled = false
        let cleared = await waitUntil { r.coordinator.discovered.isEmpty && !r.browser.running }
        XCTAssertTrue(cleared)
    }
}
