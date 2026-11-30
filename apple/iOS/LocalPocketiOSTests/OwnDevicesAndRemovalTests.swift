import XCTest
import LocalPocketKit
@testable import LocalPocketiOS

/// Findings of the user-journey run of 30 November 2026 (docs/test-journeys-results.md):
/// F1/F3: toasts and the delete confirmation name or count only this person's own devices, never a
/// teammate's (an Only me favorite never goes to them); F2: an iPhone that was only in someone
/// else's shared group and is removed from it gets the removed start screen, not a plain welcome.
@MainActor
final class OwnDevicesAndRemovalTests: XCTestCase {
    private func mock(hasGroup: Bool = true) -> MockCore {
        MockCore(deviceName: "iPhone", kind: .iphone, seed: true, hasGroup: hasGroup)
    }

    /// A phone in a shared group only (no devices of its own linked): the core's group is the shared one.
    private func sharedOnlyPhone() -> MockCore {
        let p = mock(hasGroup: false)
        p.demoShared = true
        return p
    }

    private func toastText(_ m: AppModel) async -> String? {
        await AppTest.eventually("toast") { m.toast != nil }
        return m.toast?.message
    }

    // MARK: F3 — "your …" never names a teammate's device

    func testSavedMessageNeverNamesATeammatesDevice() async throws {
        // Case: this iPhone is in a group with Anna (another person, an iPhone and a MacBook) and no
        // device of its own; then its own MacBook is linked too.
        // Expected: alone with teammates: myOtherDevices is empty, "Saved to Favorites", otherDeviceName
        // "Mac" (the generic fallback, not "Anna's iPhone"); with its own MacBook: myOtherDevices is
        // exactly the MacBook and the toast names it ("Saved. On its way to your MacBook."), never Anna's.
        let phone = mock()
        phone.demoTeammates = true
        let m = AppTest.model(phone)
        await m.start()
        XCTAssertEqual(m.groupState?.members.count, 3, "this iPhone + Anna's two devices")
        XCTAssertEqual(m.myOtherDevices.map(\.name), [])
        XCTAssertEqual(m.savedMessage(), "Saved to Favorites")
        XCTAssertEqual(m.otherDeviceName(), "Mac")

        let mac = MockCore(deviceName: "MacBook", kind: .mac)
        MockCore.link(phone, mac)
        await m.didBecomeActive()
        await m.reloadGroup()
        XCTAssertEqual(m.myOtherDevices.map(\.name), ["MacBook"])
        XCTAssertEqual(m.savedMessage(), "Saved. On its way to your MacBook.")
        XCTAssertEqual(m.otherDeviceName(), "MacBook")
    }

    // MARK: F1 — no "on both / all your devices" without another device of mine

    func testDeleteToastFollowsMyOwnDevices() async throws {
        // Case: delete a favorite (1) alone in a group, (2) with only teammates, (3) with one own Mac.
        // Expected: (1) and (2) "Moved to Recently Deleted"; (3) "Deleted on both devices"; Undo offered each time.
        for teammates in [false, true] {
            let phone = mock()
            phone.demoTeammates = teammates
            let m = AppTest.model(phone)
            await m.start()
            let f = try await phone.favorites(FavoriteQuery())[0]
            await m.delete(id: f.id, title: f.title)
            let text = await toastText(m)
            XCTAssertEqual(text, "Moved to Recently Deleted", "teammates=\(teammates)")
            XCTAssertEqual(m.toast?.actionTitle, "Undo")
        }
        let phone = mock()
        let mac = MockCore(deviceName: "MacBook", kind: .mac)
        MockCore.link(phone, mac)
        let m = AppTest.model(phone)
        await m.start()
        await m.didBecomeActive()
        XCTAssertEqual(m.myOtherDevices.map(\.name), ["MacBook"])
        let f = try await phone.favorites(FavoriteQuery())[0]
        await m.delete(id: f.id, title: f.title)
        let text = await toastText(m)
        XCTAssertEqual(text, "Deleted on both devices")
        _ = mac
    }

    func testDeleteToastWithTwoOwnDevicesSaysAll() async throws {
        // Case: this iPhone with two other devices of its own (a Mac linked, and the core lists a PC
        // of the same person), checked through onMyDevices/myOtherDevices on a hand-made group.
        // Expected: myOtherDevices has 2 entries; PeerWording.deleteButton says "Delete on all devices".
        let phone = mock()
        let mac = MockCore(deviceName: "MacBook", kind: .mac)
        MockCore.link(phone, mac)
        let m = AppTest.model(phone)
        await m.start()
        await m.didBecomeActive()
        var g = try XCTUnwrap(m.groupState)
        g.members.append(DeviceInfo(id: "pc", name: "Desk PC", kind: .windows, isThisDevice: false, online: true,
                                    status: "", favoriteCount: nil))
        m.groupState = g
        XCTAssertEqual(m.myOtherDevices.count, 2)
        XCTAssertEqual(PeerWording.deleteButton(m.myOtherDevices), "Delete on all devices")
        XCTAssertEqual(m.onMyDevices("with", alone: "alone"), "with")
        _ = mac
    }

    func testPinToastFollowsMyOwnDevices() async throws {
        // Case: pin a favorite alone (teammates only), then with an own Mac linked; unpin.
        // Expected: "Pinned"; then "Pinned on all your devices"; unpin always "Unpinned".
        let phone = mock()
        phone.demoTeammates = true
        let m = AppTest.model(phone)
        await m.start()
        let f = try await phone.favorites(FavoriteQuery())[0]
        await m.setPinned(f.id, true)
        var text = await toastText(m)
        XCTAssertEqual(text, "Pinned")
        m.toast = nil
        await m.setPinned(f.id, false)
        text = await toastText(m)
        XCTAssertEqual(text, "Unpinned")

        let mac = MockCore(deviceName: "MacBook", kind: .mac)
        MockCore.link(phone, mac)
        await m.didBecomeActive()
        await m.reloadGroup()
        XCTAssertEqual(m.myOtherDevices.map(\.name), ["MacBook"])
        m.toast = nil
        await m.setPinned(f.id, true)
        text = await toastText(m)
        XCTAssertEqual(text, "Pinned on all your devices")
        _ = mac
    }

    func testOnMyDevicesWording() async {
        // Case: onMyDevices with no group, with a group alone, with teammates only, with an own Mac.
        // Expected: "alone", "alone", "alone", "with".
        let none = AppTest.model(mock(hasGroup: false))
        await none.start()
        XCTAssertEqual(none.onMyDevices("with", alone: "alone"), "alone")
        let alone = AppTest.model(mock())
        await alone.start()
        XCTAssertEqual(alone.onMyDevices("with", alone: "alone"), "alone")
        let teamPhone = mock()
        teamPhone.demoTeammates = true
        let team = AppTest.model(teamPhone)
        await team.start()
        XCTAssertEqual(team.onMyDevices("with", alone: "alone"), "alone")
        let phone = mock()
        let mac = MockCore(deviceName: "MacBook", kind: .mac)
        MockCore.link(phone, mac)
        let linked = AppTest.model(phone)
        await linked.start()
        await linked.didBecomeActive()
        XCTAssertEqual(linked.onMyDevices("with", alone: "alone"), "with")
        _ = mac
    }

    func testDeleteConfirmationTexts() {
        // Case: the delete sheet's button and body for my devices: none, a Mac, a Mac and a PC.
        // Expected: "Delete" + "It is in Recently Deleted for 30 days."; "Delete on both" + the Mac
        // text; "Delete on all devices" + "It leaves all your devices…".
        func d(_ n: String, _ k: DeviceKind, this: Bool = false) -> DeviceInfo {
            DeviceInfo(id: n, name: n, kind: k, isThisDevice: this, online: true, status: "", favoriteCount: nil)
        }
        let me = d("iPhone", .iphone, this: true)
        XCTAssertEqual(PeerWording.deleteButton([]), "Delete")
        XCTAssertEqual(PeerWording.deleteButton([me]), "Delete")
        XCTAssertEqual(PeerWording.deleteMessage([]), "It is in Recently Deleted for 30 days.")
        XCTAssertEqual(PeerWording.deleteButton([me, d("MacBook", .mac)]), "Delete on both")
        XCTAssertEqual(PeerWording.deleteMessage([me, d("MacBook", .mac)]), "It leaves your iPhone and your Mac. You can restore it for 30 days.")
        XCTAssertEqual(PeerWording.deleteButton([d("MacBook", .mac), d("PC", .windows)]), "Delete on all devices")
        XCTAssertEqual(PeerWording.deleteMessage([d("MacBook", .mac), d("PC", .windows)]), "It leaves all your devices. You can restore it for 30 days.")
    }

    func testNewToastTextsAreTranslated() throws {
        // Case: the four toast texts this fix brings to the iPhone catalog, in Simplified Chinese and German.
        // Expected: each has a translation that differs from the English key (copied from the Mac catalog).
        let url = try XCTUnwrap(Bundle(for: AppModel.self).url(forResource: "zh-Hans", withExtension: "lproj")
            ?? Bundle.main.url(forResource: "zh-Hans", withExtension: "lproj"))
        let zh = try XCTUnwrap(Bundle(url: url))
        let de = try XCTUnwrap((Bundle(for: AppModel.self).url(forResource: "de", withExtension: "lproj")
            ?? Bundle.main.url(forResource: "de", withExtension: "lproj")).flatMap(Bundle.init(url:)))
        for key in ["Moved to Recently Deleted", "Deleted on all your devices", "Saved", "Restored"] {
            for b in [zh, de] {
                let v = b.localizedString(forKey: key, value: "<missing>", table: nil)
                XCTAssertNotEqual(v, "<missing>", key)
                XCTAssertNotEqual(v, key, key)
            }
        }
        XCTAssertEqual(zh.localizedString(forKey: "Moved to Recently Deleted", value: nil, table: nil), "已移到“最近删除”")
    }

    // MARK: the sync pill says why sync is off

    func testSyncPillTellsSubscriptionOffWiFiAndAwayApart() {
        // Case: the Favorites sync pill for an iPhone whose Mac is in its group: (1) no subscription
        // (sync is off, so the network is reported not allowed), (2) subscribed but not on Wi-Fi,
        // (3) on Wi-Fi with the Mac away (core phase .offline), (4) phase waitingForWiFi, (5) idle
        // with the Mac connected, (6) idle with the Mac away.
        // Expected: (1) "Sync paused", never "Off Wi-Fi" (the phone may be on Wi-Fi); (2) "Off Wi-Fi";
        // (3) "Mac away" (it was "Off Wi-Fi" while on Wi-Fi); (4) "Off Wi-Fi"; (5) "Synced";
        // (6) "Mac away".
        let mac = DeviceInfo(id: "m", name: "MacBook", kind: .mac, isThisDevice: false, online: false, status: "", favoriteCount: nil)
        let me = DeviceInfo(id: "p", name: "iPhone", kind: .iphone, isThisDevice: true, online: true, status: "", favoriteCount: nil)
        func st(_ p: SyncPhase, online: Int = 0) -> SyncStatus { SyncStatus(phase: p, onlinePeers: online, totalPeers: 1, pendingChanges: 0) }
        func text(_ s: SyncStatus, net: Bool, entitled: Bool) -> String {
            SyncPill.state(status: s, networkAllowed: net, entitled: entitled, members: [me, mac]).0
        }
        XCTAssertEqual(text(st(.waitingForWiFi), net: false, entitled: false), "Sync paused")
        XCTAssertEqual(text(st(.idle), net: false, entitled: true), "Off Wi-Fi")
        XCTAssertEqual(text(st(.offline), net: true, entitled: true), "Mac away")
        XCTAssertEqual(text(st(.waitingForWiFi), net: true, entitled: true), "Off Wi-Fi")
        XCTAssertEqual(text(st(.idle, online: 1), net: true, entitled: true), "Synced")
        XCTAssertEqual(text(st(.idle), net: true, entitled: true), "Mac away")
    }

    // MARK: F4 — the Devices status card never calls a teammate's device "your …"

    func testStatusLineForMyDeviceAndForATeammate() {
        // Case: the Devices card line for (1) my own MacBook nearby, (2) Anna's iPhone nearby (a
        // teammate, I have no device of my own), (3) Anna's iPhone away with 2 changes waiting,
        // (4) away with none, (5) no other device, (6) off Wi-Fi.
        // Expected: (1) "Your MacBook is nearby. Changes sync in a moment, encrypted."; (2) "Anna's iPhone
        // is nearby. Team collections sync in a moment, encrypted." (no "your"); (3) "Anna's iPhone is
        // away. 2 changes wait until it's back."; (4) "… Open FaveShare on it to catch up."; (5) the
        // "No other device yet" line; (6) the Wi-Fi line.
        func d(_ n: String, online: Bool) -> DeviceInfo {
            DeviceInfo(id: n, name: n, kind: .iphone, isThisDevice: false, online: online, status: "", favoriteCount: nil)
        }
        XCTAssertEqual(DevicesView.statusLine(allowed: true, other: d("MacBook", online: true), mine: true, pending: 0),
                       "Your MacBook is nearby. Changes sync in a moment, encrypted.")
        XCTAssertEqual(DevicesView.statusLine(allowed: true, other: d("Anna's iPhone", online: true), mine: false, pending: 0),
                       "Anna's iPhone is nearby. Team collections sync in a moment, encrypted.")
        XCTAssertEqual(DevicesView.statusLine(allowed: true, other: d("Anna's iPhone", online: false), mine: false, pending: 2),
                       "Anna's iPhone is away. 2 changes wait until it's back.")
        XCTAssertEqual(DevicesView.statusLine(allowed: true, other: d("Anna's iPhone", online: false), mine: false, pending: 0),
                       "Anna's iPhone is away. Open FaveShare on it to catch up.")
        XCTAssertEqual(DevicesView.statusLine(allowed: true, other: nil, mine: false, pending: 0),
                       "No other device yet. Add your Mac to start syncing.")
        XCTAssertEqual(DevicesView.statusLine(allowed: false, other: d("MacBook", online: true), mine: true, pending: 0),
                       "Sync is waiting for Wi-Fi. Everything you saved still works offline.")
    }

    func testTeammateNearbyLineIsTranslated() throws {
        // Case: the new teammate line in the zh-Hans and de catalogs.
        // Expected: zh-Hans "%@ 就在附近。团队收藏夹会很快加密同步。"; de has a translation with "Team-Sammlungen".
        let key = "%@ is nearby. Team collections sync in a moment, encrypted."
        func bundle(_ l: String) throws -> Bundle {
            try XCTUnwrap((Bundle(for: AppModel.self).url(forResource: l, withExtension: "lproj")
                ?? Bundle.main.url(forResource: l, withExtension: "lproj")).flatMap(Bundle.init(url:)))
        }
        XCTAssertEqual(try bundle("zh-Hans").localizedString(forKey: key, value: nil, table: nil), "%@ 就在附近。团队收藏夹会很快加密同步。")
        XCTAssertTrue(try bundle("de").localizedString(forKey: key, value: nil, table: nil).contains("Team-Sammlungen"))
    }

    func testMyOwnDeviceComesBeforeATeammateOnTheCard() async throws {
        // Case: Anna's two devices (teammates) are listed before my own MacBook in the group.
        // Expected: myOtherDevices.first is my MacBook, so the card names it ("Your MacBook…").
        let phone = mock()
        phone.demoTeammates = true
        let mac = MockCore(deviceName: "MacBook", kind: .mac)
        MockCore.link(phone, mac)
        let m = AppTest.model(phone)
        await m.start()
        await m.didBecomeActive()
        var g = try XCTUnwrap(m.groupState)
        let teammates = g.members.filter { $0.personId != nil }
        g.members = [g.members[0]] + teammates + g.members.filter { !$0.isThisDevice && $0.personId == nil }
        m.groupState = g
        XCTAssertEqual(g.members.first { !$0.isThisDevice }?.personId, MockCore.demoTeammateId)
        XCTAssertEqual(m.myOtherDevices.first?.name, "MacBook")
        _ = mac
    }

    // MARK: F2 — removed from the shared group it was only in

    func testRemovedFromSharedGroupShowsRemovedScreen() async throws {
        // Case: this iPhone is only in someone's shared group (no own devices); a teammate removes it
        // (the core forgets the shared group and reports no group, not "removed"); the app hears only
        // membersChanged; then another reload.
        // Expected: onboarding .removed (the screen with "This iPhone was removed from its group.
        // Favorites saved here stay on this iPhone."), removedFromSharedGroup true; still .removed after
        // a later reload; the seeded favorites are all still there.
        let phone = sharedOnlyPhone()
        let m = AppTest.model(phone)
        await m.start()
        XCTAssertEqual(m.groupState?.hasGroup, true)
        XCTAssertEqual(m.groupState?.inShared, true)
        XCTAssertNil(m.onboarding)
        let before = try await phone.favorites(FavoriteQuery()).count
        try await phone.leaveSharedGroup()   // as the core does when a teammate removes it
        await AppTest.eventually("removed screen") { m.onboarding == .removed }
        XCTAssertTrue(m.removedFromSharedGroup)
        await m.reloadGroup()
        XCTAssertEqual(m.onboarding, .removed)
        let after = try await phone.favorites(FavoriteQuery()).count
        XCTAssertEqual(after, before)
    }

    func testRemovedFromSharedGroupSurvivesRelaunchAndClearsInAGroup() async throws {
        // Case: removed as above; the app is closed and opened again (a new model with the same saved
        // state); then the user creates a group (This is my first device).
        // Expected: the new launch opens on .removed; once in a group the note is cleared
        // (removedFromSharedGroup false) and the next launch without a group would show plain welcome.
        let phone = sharedOnlyPhone()
        let defaults = UserDefaults(suiteName: "lp-own-\(UUID().uuidString)")!
        let m = AppTest.model(phone)
        m.stateDefaults = defaults
        await m.start()
        try await phone.leaveSharedGroup()
        await AppTest.eventually("removed") { m.onboarding == .removed }

        let again = AppTest.model(phone)
        again.stateDefaults = defaults
        await again.start()
        XCTAssertEqual(again.onboarding, .removed)
        XCTAssertTrue(again.removedFromSharedGroup)

        try await phone.createGroup(password: "0123456789ab", personName: nil)
        await again.reloadGroup()
        XCTAssertFalse(again.removedFromSharedGroup)
        XCTAssertFalse(defaults.bool(forKey: AppModel.removedFromSharedKey))
    }

    func testLeavingTheSharedGroupOnPurposeIsNotARemoval() async throws {
        // Case: the same shared-only iPhone; the user taps Leave shared group (model.leaveSharedGroup).
        // The core's membersChanged reload overlaps the action's own reload (the race this test caught).
        // Expected: onboarding .welcome (no removed note), removedFromSharedGroup false, also after the
        // event reloads settle and on the next launch (a new model on the same saved state).
        let phone = sharedOnlyPhone()
        let defaults = UserDefaults(suiteName: "lp-own-leave-\(UUID().uuidString)")!
        let m = AppTest.model(phone)
        m.stateDefaults = defaults
        await m.start()
        try await m.leaveSharedGroup()
        await AppTest.settle(200)
        XCTAssertEqual(m.onboarding, .welcome)
        XCTAssertFalse(m.removedFromSharedGroup)
        let again = AppTest.model(phone)
        again.stateDefaults = defaults
        await again.start()
        XCTAssertEqual(again.onboarding, .welcome)
    }

    func testStopSyncingWhileInASharedGroupIsNotARemoval() async throws {
        // Case: an iPhone with its own group and a shared group; the user taps Stop syncing this
        // iPhone (model.stopSyncing).
        // Expected: onboarding .welcome, removedFromSharedGroup false, no group any more.
        let phone = mock()
        phone.demoShared = true
        let m = AppTest.model(phone)
        await m.start()
        try await m.stopSyncing()
        await AppTest.settle()
        XCTAssertEqual(m.onboarding, .welcome)
        XCTAssertFalse(m.removedFromSharedGroup)
        XCTAssertEqual(m.groupState?.hasGroup, false)
    }

    func testRemovedFromSharedGroupWithOwnDevicesStaysInTheApp() async throws {
        // Case: an iPhone with its own group (My devices) that is also in a shared group; a teammate
        // removes this person from the shared group.
        // Expected: still in a group (its own), no onboarding, removedFromSharedGroup false.
        let phone = mock()
        phone.demoShared = true
        let m = AppTest.model(phone)
        await m.start()
        try await phone.leaveSharedGroup()
        await AppTest.settle(150)
        await m.reloadGroup()
        XCTAssertNil(m.onboarding)
        XCTAssertFalse(m.removedFromSharedGroup)
        XCTAssertEqual(m.groupState?.hasGroup, true)
        XCTAssertEqual(m.groupState?.inShared, false)
    }

    func testNeverInAGroupIsNotARemoval() async {
        // Case: a fresh iPhone (never in a group) reloads its group a few times.
        // Expected: plain welcome, removedFromSharedGroup false.
        let m = AppTest.model(mock(hasGroup: false))
        await m.start()
        await m.reloadGroup()
        await m.reloadGroup()
        XCTAssertEqual(m.onboarding, .welcome)
        XCTAssertFalse(m.removedFromSharedGroup)
    }
}
