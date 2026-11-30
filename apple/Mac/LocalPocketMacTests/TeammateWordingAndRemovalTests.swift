import XCTest
import LocalPocketKit
@testable import LocalPocketMac

/// Findings of the user-journey run of 30 November 2026 (docs/test-journeys-results.md), Mac side:
/// F3: "your iPhone" / "on all your devices" count only this person's own devices, never a
/// teammate's; F2: a Mac that was only in someone else's shared group and is removed from it keeps
/// the removed note on its start screen.
@MainActor
final class TeammateWordingAndRemovalTests: XCTestCase {
    private let me = member("Studio Mac", .mac, this: true, person: "p-wen")

    private func status(_ phase: SyncPhase, others: [DeviceInfo], online: Int = 0) -> SyncStatusModel {
        let s = SyncStatusModel(core: MockCore(deviceName: "Mac", kind: .mac))
        s.apply(status: SyncStatus(phase: phase, onlinePeers: online, totalPeers: others.count, pendingChanges: 0),
                group: GroupState(hasGroup: true, members: [me] + others, passwordChangeRecommended: false, removedFromGroup: false,
                                  myPersonId: "p-wen", isTeam: true, inShared: true))
        return s
    }

    // MARK: F3

    func test_teammates_are_never_your_devices() {
        // Case: this Mac in a team with Anna's iPhone (another person, online) and no device of its own.
        // Expected: myOtherDevices empty, myKindName nil; "Saved to Favorites"; delete button "Delete";
        // "It moves to Recently deleted…"; toasts "Moved to Recently deleted" / "Restored".
        let anna = member("Anna's iPhone", .iphone, person: "p-anna", personName: "Anna")
        let s = status(.idle, others: [anna], online: 1)
        XCTAssertEqual(s.myOtherDevices.map(\.name), [])
        XCTAssertNil(s.myKindName)
        XCTAssertFalse(s.myDeviceReachable)
        XCTAssertEqual(s.savedMessage, "Saved to Favorites")
        XCTAssertEqual(s.deleteButtonTitle, "Delete")
        XCTAssertEqual(s.deleteExplanation, "It moves to Recently deleted. You can restore it for 30 days.")
        XCTAssertEqual(s.deletedToast, "Moved to Recently deleted")
        XCTAssertEqual(s.restoredToast, "Restored")
    }

    func test_my_own_iphone_is_named_and_anna_is_not() {
        // Case: this Mac with its own iPhone (same person) and Anna's MacBook (teammate), both online;
        // then the own iPhone goes away while Anna's MacBook stays online.
        // Expected: myKindName "iPhone" (not "other devices"); "Saved. On its way to your iPhone.";
        // "Delete on all devices"; away: "Saved. It will reach your iPhone on Wi-Fi." (Anna being online
        // does not make "your iPhone" reachable).
        let mine = member("Wen's iPhone", .iphone, person: "p-wen")
        let annaMac = member("Anna's MacBook", .mac, person: "p-anna", personName: "Anna")
        let s = status(.idle, others: [mine, annaMac], online: 2)
        XCTAssertEqual(s.myOtherDevices.map(\.name), ["Wen's iPhone"])
        XCTAssertEqual(s.myKindName, "iPhone")
        XCTAssertEqual(s.savedMessage, "Saved. On its way to your iPhone.")
        XCTAssertEqual(s.deleteButtonTitle, "Delete on all devices")
        XCTAssertEqual(s.deletedToast, "Deleted on all your devices")
        let away = status(.idle, others: [member("Wen's iPhone", .iphone, online: false, person: "p-wen"), annaMac], online: 1)
        XCTAssertEqual(away.savedMessage, "Saved. It will reach your iPhone on Wi-Fi.")
    }

    func test_members_without_a_person_count_as_mine() {
        // Case: an older core / MockCore that gives no person ids: one iPhone without a person.
        // Expected: it counts as mine ("your iPhone"), as before.
        let s = status(.idle, others: [member("iPhone", .iphone)], online: 1)
        XCTAssertEqual(s.myKindName, "iPhone")
        XCTAssertEqual(s.savedMessage, "Saved. On its way to your iPhone.")
    }

    func test_menu_title_never_calls_a_teammate_your_device() {
        // Case: menu bar first line with only Anna's iPhone (teammate): nearby and up to date, syncing,
        // away; then with two teammate devices nearby; then with my own iPhone and Anna's MacBook.
        // Expected: "Up to date" / "Syncing with Anna's iPhone" / "Anna's iPhone away" (never "your");
        // "Up to date" with two; "Up to date with your iPhone" once my own iPhone is there; History's
        // hint names "your iPhone" only for my own device.
        let anna = member("Anna's iPhone", .iphone, person: "p-anna", personName: "Anna")
        XCTAssertEqual(status(.idle, others: [anna], online: 1).menuTitle, "Up to date")
        XCTAssertEqual(status(.syncing, others: [anna], online: 1).menuTitle, "Syncing with Anna's iPhone")
        let away = member("Anna's iPhone", .iphone, online: false, person: "p-anna")
        XCTAssertEqual(status(.idle, others: [away]).menuTitle, "Anna's iPhone away")
        let annaMac = member("Anna's MacBook", .mac, person: "p-anna")
        XCTAssertEqual(status(.idle, others: [anna, annaMac], online: 2).menuTitle, "Up to date")
        let mine = member("Wen's iPhone", .iphone, person: "p-wen")
        let both = status(.idle, others: [mine, annaMac], online: 2)
        XCTAssertEqual(both.menuTitle, "Up to date with your iPhone")
        XCTAssertNil(status(.idle, others: [anna], online: 1).myKindName)
        XCTAssertEqual(both.myKindName, "iPhone")
    }

    // MARK: F2

    private func sharedOnlyMac() -> MockCore {
        let core = MockCore(deviceName: "Studio Mac", kind: .mac, hasGroup: false)
        core.demoShared = true
        return core
    }

    func test_removed_from_the_shared_group_it_was_only_in_keeps_the_removed_note() async throws {
        // Case: this Mac is only in someone's shared group; a teammate removes it (the core forgets the
        // shared group and reports no group, not "removed"); the model refreshes; a new model on the same
        // saved state (app relaunch); then the Mac creates a group.
        // Expected: start screen with removedFromSharedGroup true (the "This Mac was removed from its
        // group" note); still true after the relaunch; false once in a group again.
        let core = sharedOnlyMac()
        let defaults = UserDefaults(suiteName: "lp-mac-removed-\(UUID().uuidString)")!
        let dev = DevicesModel(core: core, toasts: ToastCenter(), stateDefaults: defaults)
        await dev.refresh()
        XCTAssertTrue(dev.group.hasGroup && dev.group.inShared)
        XCTAssertFalse(dev.removedFromSharedGroup)
        try await core.leaveSharedGroup()   // as the core does when a teammate removes it
        await dev.refresh()
        XCTAssertTrue(dev.showsStartScreen)
        XCTAssertTrue(dev.removedFromSharedGroup)

        let relaunched = DevicesModel(core: core, toasts: ToastCenter(), stateDefaults: defaults)
        XCTAssertTrue(relaunched.removedFromSharedGroup)
        await relaunched.refresh()
        XCTAssertTrue(relaunched.removedFromSharedGroup)

        try await core.createGroup(password: "0123456789ab", personName: nil)
        await relaunched.refresh()
        XCTAssertFalse(relaunched.removedFromSharedGroup)
        XCTAssertFalse(defaults.bool(forKey: DevicesModel.removedFromSharedKey))
    }

    func test_leaving_on_purpose_is_not_a_removal() async throws {
        // Case: (1) the shared-only Mac taps Leave shared group; (2) a Mac with its own group and a shared
        // group taps Stop syncing; (3) a Mac with its own group is removed from the shared group.
        // Expected: removedFromSharedGroup false in all three; (1) and (2) show the start screen, (3) does not.
        let defaults = { UserDefaults(suiteName: "lp-mac-leave-\(UUID().uuidString)")! }
        let a = DevicesModel(core: sharedOnlyMac(), toasts: ToastCenter(), stateDefaults: defaults())
        await a.refresh()
        await a.leaveSharedGroup()
        XCTAssertTrue(a.showsStartScreen)
        XCTAssertFalse(a.removedFromSharedGroup)

        let both = MockCore(deviceName: "Studio Mac", kind: .mac, hasGroup: true)
        both.demoShared = true
        let b = DevicesModel(core: both, toasts: ToastCenter(), stateDefaults: defaults())
        await b.refresh()
        await b.leaveGroup()
        XCTAssertTrue(b.showsStartScreen)
        XCTAssertFalse(b.removedFromSharedGroup)

        let own = MockCore(deviceName: "Studio Mac", kind: .mac, hasGroup: true)
        own.demoShared = true
        let c = DevicesModel(core: own, toasts: ToastCenter(), stateDefaults: defaults())
        await c.refresh()
        try await own.leaveSharedGroup()
        await c.refresh()
        XCTAssertFalse(c.showsStartScreen)
        XCTAssertFalse(c.removedFromSharedGroup)
    }
}
