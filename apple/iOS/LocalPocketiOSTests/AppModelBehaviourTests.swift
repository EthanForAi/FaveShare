import XCTest
import LocalPocketKit
import LocalPocketInbox
@testable import LocalPocketiOS

/// The iPhone app model: onboarding decisions, removal and leaving, device and person names,
/// collections (Team / Only me), QR invites, transfers and downloads, toasts, inbox and pasted clips.
@MainActor
final class AppModelBehaviourTests: XCTestCase {
    private func mock(seed: Bool = true, hasGroup: Bool = true, name: String = "iPhone") -> MockCore {
        MockCore(deviceName: name, kind: .iphone, seed: seed, hasGroup: hasGroup)
    }

    // MARK: Onboarding, removal, leaving

    func testOnboardingDecisionAtStart() async {
        // Case: (group, -LPOnboarding) combinations.
        // Expected: no group → welcome; group → none; group + forced → welcome.
        let rows: [(Bool, Bool, OnboardingEntry?)] = [(false, false, .welcome), (true, false, nil), (true, true, .welcome), (false, true, .welcome)]
        for (group, forced, expected) in rows {
            let m = AppTest.model(mock(hasGroup: group), launch: AppTest.launch { $0.forceOnboarding = forced })
            await m.start()
            XCTAssertEqual(m.onboarding, expected, "group=\(group) forced=\(forced)")
        }
    }

    func testStartIsSingleFlight() async {
        // Case: start() called three times concurrently.
        // Expected: all return after the first run finished: group loaded and onboarding decided for each caller.
        let m = AppTest.model(mock(hasGroup: false))
        async let a: Void = m.start()
        async let b: Void = m.start()
        async let c: Void = m.didBecomeActive()
        _ = await (a, b, c)
        XCTAssertEqual(m.groupState?.hasGroup, false)
        XCTAssertEqual(m.onboarding, .welcome)
    }

    func testRemovedEventWithoutRemovalKeepsWelcome() async {
        // Case: a removedFromGroup event while the core does not say this device was removed (what a device that
        // leaves on its own hears while its last session ends), with no group: welcome screen showing.
        // Expected: onboarding stays .welcome (not the "This iPhone was removed" screen).
        let m = AppTest.model(mock(hasGroup: false))
        await m.start()
        XCTAssertEqual(m.onboarding, .welcome)
        m.handle(.removedFromGroup)
        await AppTest.settle(150)
        XCTAssertEqual(m.onboarding, .welcome)
    }

    func testRemovedScreenTurnsIntoWelcomeWhenCoreSaysNotRemoved() async {
        // Case: the removed screen is showing, then a reload finds no group and not removed (left on its own).
        // Expected: onboarding becomes .welcome.
        let m = AppTest.model(mock(hasGroup: false))
        await m.start()
        m.onboarding = .removed
        await m.reloadGroup()
        XCTAssertEqual(m.onboarding, .welcome)
    }

    func testRemovedEventWhileInAGroupWithoutRemovalIsIgnored() async {
        // Case: in a group, the app on the tabs, a stray removedFromGroup event.
        // Expected: onboarding stays nil.
        let m = AppTest.model(mock())
        await m.start()
        m.handle(.removedFromGroup)
        await AppTest.settle(150)
        XCTAssertNil(m.onboarding)
    }

    func testRemovedDeviceOpensOnRemovedScreenAtNextLaunch() async throws {
        // Case: a Mac removes this iPhone; then the app launches again on the same core.
        // Expected: the second model starts on .removed (groupState.removedFromGroup), not welcome.
        let phone = mock()
        let mac = MockCore(deviceName: "MacBook", kind: .mac)
        MockCore.link(phone, mac)
        try await mac.removeMember(deviceId: phone.deviceId)
        let m = AppTest.model(phone)
        await m.start()
        XCTAssertEqual(m.groupState?.removedFromGroup, true)
        XCTAssertEqual(m.onboarding, .removed)
        _ = mac
    }

    func testRemovalDoesNotTurnIntoWelcome() async throws {
        // Case: removed by the Mac, then a later membersChanged reload.
        // Expected: onboarding stays .removed (the "left the group" rule needs !removedFromGroup).
        let phone = mock()
        let mac = MockCore(deviceName: "MacBook", kind: .mac)
        MockCore.link(phone, mac)
        let m = AppTest.model(phone)
        await m.start()
        try await mac.removeMember(deviceId: phone.deviceId)
        await AppTest.eventually("removed") { m.onboarding == .removed }
        await m.reloadGroup()
        XCTAssertEqual(m.onboarding, .removed)
        _ = mac
    }

    func testLeavingShowsWelcomeAndKeepsFavorites() async throws {
        // Case: in a group with a linked Mac, leaveGroup + reloadGroup (Stop syncing this iPhone).
        // Expected: onboarding .welcome; hasGroup false; the 12 seeded favorites stay; the Mac no longer lists this iPhone.
        let phone = mock()
        let mac = MockCore(deviceName: "MacBook", kind: .mac)
        MockCore.link(phone, mac)
        let m = AppTest.model(phone)
        await m.start()
        let before = try await phone.favorites(FavoriteQuery()).count
        try await phone.leaveGroup()
        await m.reloadGroup()
        XCTAssertEqual(m.onboarding, .welcome)
        XCTAssertEqual(m.groupState?.hasGroup, false)
        let actual1 = try await phone.favorites(FavoriteQuery()).count
        XCTAssertEqual(actual1, before)
        let actual2 = try await mac.groupState().members.count
        XCTAssertEqual(actual2, 1)
    }

    func testLeaveEventFromMembersChangedAlsoShowsWelcome() async throws {
        // Case: leaveGroup; the app only hears the core's membersChanged event.
        // Expected: onboarding becomes .welcome by itself.
        let phone = mock()
        let m = AppTest.model(phone)
        await m.start()
        try await phone.leaveGroup()
        await AppTest.eventually("welcome") { m.onboarding == .welcome }
    }

    func testReloadWithoutGroupBeforeDoesNotForceWelcome() async {
        // Case: never in a group, onboarding dismissed by hand (Devices tab), then reloadGroup.
        // Expected: onboarding stays nil (only a device that was in a group goes back to welcome).
        let m = AppTest.model(mock(hasGroup: false))
        await m.start()
        m.onboarding = nil
        await m.reloadGroup()
        XCTAssertNil(m.onboarding)
    }

    func testFinishOnboardingResetsNavigation() async {
        // Case: onboarding open, History tab and a detail path, then finishOnboarding.
        // Expected: onboarding nil, Favorites tab, empty path, libraryVersion bumped.
        let m = AppTest.model(mock())
        await m.start()
        m.onboarding = .welcome
        m.tab = .history
        m.favoritesPath = ["x"]
        let v = m.libraryVersion
        await m.finishOnboarding()
        XCTAssertNil(m.onboarding)
        XCTAssertEqual(m.tab, .favorites)
        XCTAssertEqual(m.favoritesPath, [])
        XCTAssertGreaterThan(m.libraryVersion, v)
    }

    // MARK: Device and person names

    func testGenericIPhoneIsNamedAfterItsModel() async throws {
        // Case: this device's name is "iPhone" (what iOS gives apps), no person name; simulator model known.
        // Expected: renamed to DeviceModel.defaultName (the model, e.g. "iPhone 17 Pro").
        let model = try XCTUnwrap(DeviceModel.marketingName, "simulator model not in the table")
        let core = mock()
        let m = AppTest.model(core)
        await m.start()
        await AppTest.eventually("renamed") { core.deviceName == model }
    }

    func testBareModelNameIsKeptWhenTheTeamNameIsSet() async throws {
        // Case: the device is named exactly the bare model and the team name (set on another device) is "Wen".
        // Expected: unchanged: the team name never becomes part of a device name.
        let model = try XCTUnwrap(DeviceModel.marketingName)
        let core = mock(name: model)
        try await core.setPersonName("Wen")
        let m = AppTest.model(core)
        await m.start()
        await AppTest.settle()
        XCTAssertEqual(core.deviceName, model)
    }

    func testGenericIPhoneGetsOnlyTheModelEvenWithADeviceLikeTeamName() async throws {
        // Case: generic name "iPhone"; the team name is the device-like "WenXu Mac" (typed on the Mac); then
        // the team name changes to "Wen" while the app runs.
        // Expected: renamed to the bare model only (not "WenXu Mac's <model>"), and it stays the bare model
        // after the team name changes; myPersonName follows the team name.
        let model = try XCTUnwrap(DeviceModel.marketingName)
        let core = mock()
        try await core.setPersonName("WenXu Mac")
        let m = AppTest.model(core)
        await m.start()
        await AppTest.eventually("renamed") { core.deviceName == model }
        try await core.setPersonName("Wen")
        await m.reloadGroup()
        await AppTest.settle()
        XCTAssertEqual(core.deviceName, model)
        XCTAssertEqual(m.groupState?.myPersonName, "Wen")
        XCTAssertEqual(m.groupState?.members.first(where: \.isThisDevice)?.name, model)
    }

    func testUserChosenNameIsKept() async throws {
        // Case: device named "Kitchen phone" with person "Wen".
        // Expected: unchanged.
        let core = mock(name: "Kitchen phone")
        try await core.setPersonName("Wen")
        let m = AppTest.model(core)
        await m.start()
        await AppTest.settle()
        XCTAssertEqual(core.deviceName, "Kitchen phone")
    }

    func testNoAutoRenameWithoutGroup() async {
        // Case: generic name "iPhone", no group.
        // Expected: not renamed (only members are named).
        let core = mock(hasGroup: false)
        let m = AppTest.model(core)
        await m.start()
        await AppTest.settle()
        XCTAssertEqual(core.deviceName, "iPhone")
    }

    func testDefaultNameAndGenericNames() {
        // Case: DeviceModel helpers.
        // Expected: generic: "iPhone", " IPHONE ", "iPad", "iPod touch", "" ; not: "iPhone 17", "Wen's iPhone".
        // defaultName: the bare model.
        for n in ["iPhone", " IPHONE ", "iPad", "ipod touch", "", "  "] { XCTAssertTrue(DeviceModel.isGeneric(n), n) }
        for n in ["iPhone 17", "Wen's iPhone", "iPhone\u{1F4F1}"] { XCTAssertFalse(DeviceModel.isGeneric(n), n) }
        if let model = DeviceModel.marketingName {
            XCTAssertEqual(DeviceModel.defaultName, model)
        }
        XCTAssertEqual(DeviceModel.identifier, ProcessInfo.processInfo.environment["SIMULATOR_MODEL_IDENTIFIER"])
    }

    func testRenameThisDevice() async {
        // Case: rename with "  Kitchen 📱  ", then blank, then only a control character.
        // Expected: "Kitchen 📱" with toast "This iPhone is now “Kitchen 📱”"; blank: nothing happens (name kept,
        // no new toast); control-only: the core refuses with "Give this device a name." (shown as toast).
        let core = mock()
        let m = AppTest.model(core)
        await m.start()
        await m.renameThisDevice("  Kitchen 📱  ")
        XCTAssertEqual(core.deviceName, "Kitchen 📱")
        XCTAssertEqual(m.toast?.message, "This iPhone is now “Kitchen 📱”")
        XCTAssertEqual(m.groupState?.members.first(where: \.isThisDevice)?.name, "Kitchen 📱")
        m.toast = nil
        await m.renameThisDevice(" \n ")
        XCTAssertEqual(core.deviceName, "Kitchen 📱")
        XCTAssertNil(m.toast)
        await m.renameThisDevice("\u{7}")
        XCTAssertEqual(core.deviceName, "Kitchen 📱")
        XCTAssertEqual(m.toast?.message, "Give this device a name.")
    }

    func testRenameCapsLongCJKNameAt128Bytes() async {
        // Case: a 60-character CJK name (180 UTF-8 bytes).
        // Expected: the core keeps the first 42 characters (126 bytes, cut at a character).
        let core = mock()
        let m = AppTest.model(core)
        await m.start()
        let long = String(repeating: "家", count: 60)
        await m.renameThisDevice(long)
        XCTAssertEqual(core.deviceName, String(repeating: "家", count: 42))
        XCTAssertEqual(core.deviceName.utf8.count, 126)
    }

    // MARK: Device removal

    func testRemoveDeviceShowsRemovedToast() async throws {
        // Case: remove the linked Mac from Devices.
        // Expected: toast "MacBook removed from your sync group"; the Mac is now removed.
        let phone = mock()
        let mac = MockCore(deviceName: "MacBook", kind: .mac)
        MockCore.link(phone, mac)
        let m = AppTest.model(phone)
        await m.start()
        let member = try XCTUnwrap(m.groupState?.members.first { !$0.isThisDevice })
        await m.removeDevice(member)
        XCTAssertEqual(m.toast?.message, "MacBook removed from your sync group")
        let actual3 = try await mac.groupState().removedFromGroup
        XCTAssertEqual(actual3, true)
    }

    func testRemoveDeviceFailureKeepsTheErrorToast() async {
        // Case: remove a device the core does not know (already gone).
        // Expected: the error toast "This item no longer exists." stays; no "removed" toast.
        let m = AppTest.model(mock())
        await m.start()
        let ghost = DeviceInfo(id: "ghost", name: "Old iPad", kind: .ipad, isThisDevice: false, online: false, status: "", favoriteCount: nil)
        await m.removeDevice(ghost)
        XCTAssertEqual(m.toast?.message, "This item no longer exists.")
    }

    // MARK: Collections (Team / Only me)

    func testCreateCollection() async throws {
        // Case: create "  Recipes  ", then a blank name.
        // Expected: an id, collection "Recipes" (Only me: team false), toast "Collection “Recipes” created";
        // blank → nil and no new collection.
        let core = mock(seed: false)
        let m = AppTest.model(core)
        await m.start()
        let id = await m.createCollection(named: "  Recipes  ")
        XCTAssertNotNil(id)
        XCTAssertEqual(m.collections.first { $0.id == id }?.name, "Recipes")
        XCTAssertEqual(m.collections.first { $0.id == id }?.team, false)
        XCTAssertEqual(m.toast?.message, "Collection “Recipes” created")
        let count = m.collections.count
        let blank = await m.createCollection(named: "   ")
        XCTAssertNil(blank)
        XCTAssertEqual(m.collections.count, count)
    }

    func testShareCollectionWithTeamAndBack() async throws {
        // Case: share an Only me collection with the team, then make it Only me again.
        // Expected: team true + toast "“Trip” is shared with your team"; then team false + toast "“Trip” is Only me now".
        let core = mock(seed: false)
        let m = AppTest.model(core)
        await m.start()
        let made = await m.createCollection(named: "Trip")
        let id = try XCTUnwrap(made)
        var c = try XCTUnwrap(m.collections.first { $0.id == id })
        await m.setCollectionTeam(c, team: true)
        c = try XCTUnwrap(m.collections.first { $0.id == id })
        XCTAssertTrue(c.team)
        XCTAssertEqual(m.toast?.message, "“Trip” is shared with your team")
        await m.setCollectionTeam(c, team: false)
        XCTAssertEqual(m.collections.first { $0.id == id }?.team, false)
        XCTAssertEqual(m.toast?.message, "“Trip” is Only me now")
    }

    func testShareUnknownCollectionShowsError() async {
        // Case: setCollectionTeam for a collection that was deleted on another device.
        // Expected: error toast "This item no longer exists."
        let m = AppTest.model(mock(seed: false))
        await m.start()
        let gone = CollectionInfo(id: "c-gone", name: "Gone", parentId: nil, colorIndex: 0, count: 0)
        await m.setCollectionTeam(gone, team: true)
        XCTAssertEqual(m.toast?.message, "This item no longer exists.")
    }

    func testCollectionsSnapshotFollowsChanges() async throws {
        // Case: create a collection; the Share Extension snapshot is rewritten.
        // Expected: the snapshot lists the new collection's id and name.
        let m = AppTest.model(mock(seed: false))
        await m.start()
        let made = await m.createCollection(named: "Inbox ideas")
        let id = try XCTUnwrap(made)
        let snap = CollectionsSnapshot.load(from: m.group)
        XCTAssertTrue(snap.collections.contains { $0.id == id && $0.name == "Inbox ideas" })
    }

    // MARK: Saved messages

    func testSavedMessageVariants() async throws {
        // Case: no other device; Mac online; this iPhone off Wi-Fi; Mac off its network.
        // Expected: "Saved to Favorites"; "Saved. On its way to your MacBook."; "Saved. It will reach your MacBook on Wi-Fi.";
        // "Saved. It reaches your MacBook when it's nearby."
        let alone = AppTest.model(mock())
        await alone.start()
        XCTAssertEqual(alone.savedMessage(), "Saved to Favorites")
        XCTAssertEqual(alone.otherDeviceName(), "Mac")

        let phone = mock()
        let mac = MockCore(deviceName: "MacBook", kind: .mac)
        MockCore.link(phone, mac)
        let m = AppTest.model(phone)
        await m.start()
        await m.didBecomeActive()
        XCTAssertEqual(m.otherDeviceName(), "MacBook")
        XCTAssertEqual(m.savedMessage(), "Saved. On its way to your MacBook.")
        await mac.setNetworkAllowed(false)
        await m.reloadGroup()
        XCTAssertEqual(m.savedMessage(), "Saved. It reaches your MacBook when it's nearby.")
        m.coordinator.networkOverride = false
        await AppTest.eventually("off Wi-Fi") { !m.coordinator.networkAllowed }
        XCTAssertEqual(m.savedMessage(), "Saved. It will reach your MacBook on Wi-Fi.")
    }

    // MARK: Transfers

    func testTransferProgressClampsAndIgnoresZeroTotal() async {
        // Case: progress 50/100, 150/100, and 5/0 for another id; nil id.
        // Expected: 0.5, then 1.0 (clamped); the zero-total and nil-id events record nothing.
        let m = AppTest.model(mock())
        await m.start()
        m.handle(.transferProgress(favoriteId: "a", done: 50, total: 100))
        XCTAssertEqual(m.transfers["a"], 0.5)
        m.handle(.transferProgress(favoriteId: "a", done: 150, total: 100))
        XCTAssertEqual(m.transfers["a"], 1.0)
        m.handle(.transferProgress(favoriteId: "b", done: 5, total: 0))
        XCTAssertNil(m.transfers["b"])
        m.handle(.transferProgress(favoriteId: nil, done: 5, total: 10))
        XCTAssertEqual(m.transfers.count, 1)
    }

    func testProgressClearsAPausedReason() async {
        // Case: paused (disconnected) then progress resumes.
        // Expected: pausedTransfers cleared on progress.
        let m = AppTest.model(mock())
        await m.start()
        m.handle(.transferPaused(favoriteId: "a", reason: .disconnected))
        XCTAssertEqual(m.pausedTransfers["a"], .disconnected)
        m.handle(.transferProgress(favoriteId: "a", done: 1, total: 4))
        XCTAssertNil(m.pausedTransfers["a"])
    }

    func testAutomaticDownloadFinishesQuietly() async {
        // Case: transferFinished(ok) for a file the user did not ask for (≤ threshold auto-download).
        // Expected: no toast; progress cleared; libraryVersion bumped.
        let m = AppTest.model(mock())
        await m.start()
        m.transfers["a"] = 0.4
        let v = m.libraryVersion
        m.handle(.transferFinished(favoriteId: "a", ok: true))
        XCTAssertNil(m.toast)
        XCTAssertNil(m.transfers["a"])
        XCTAssertEqual(m.libraryVersion, v + 1)
    }

    func testFailedDownloadAlwaysToasts() async {
        // Case: transferFinished(ok: false) for an automatic download.
        // Expected: toast "The download didn't finish. It will try again."
        let m = AppTest.model(mock())
        await m.start()
        m.handle(.transferFinished(favoriteId: "a", ok: false))
        XCTAssertEqual(m.toast?.message, "The download didn't finish. It will try again.")
    }

    func testFinishedWithoutIdIsQuietUnlessItFailed() async {
        // Case: transferFinished(nil id) — a History clip from my other device that downloaded by
        // itself (or a file this iPhone sent) — first ok, then failed.
        // Expected: ok: no toast (the History row shows it is here); failed: toast "The download
        // didn't finish. It will try again."
        let m = AppTest.model(mock())
        await m.start()
        m.handle(.transferFinished(favoriteId: nil, ok: true))
        XCTAssertNil(m.toast)
        m.handle(.transferFinished(favoriteId: nil, ok: false))
        XCTAssertEqual(m.toast?.message, "The download didn't finish. It will try again.")
    }

    func testPausedReasonsForAnAutomaticDownloadDoNotToast() async {
        // Case: an automatic download pauses for each reason.
        // Expected: the reason is kept for the detail screen; no toast; progress cleared.
        let m = AppTest.model(mock())
        await m.start()
        for r: TransferPauseReason in [.noSpace(neededBytes: 5_000_000), .networkNotAllowed, .disconnected] {
            m.transfers["a"] = 0.3
            m.handle(.transferPaused(favoriteId: "a", reason: r))
            XCTAssertEqual(m.pausedTransfers["a"], r)
            XCTAssertNil(m.transfers["a"])
            XCTAssertNil(m.toast, "\(r)")
        }
    }

    func testPausedReasonsWithoutIdToast() async {
        // Case: transferPaused with nil id (counts as requested) for each reason.
        // Expected: noSpace → "Download paused. Free up 5 MB on this iPhone."; networkNotAllowed →
        // "Download paused until you're on Wi-Fi."; disconnected → no toast.
        let m = AppTest.model(mock())
        await m.start()
        m.handle(.transferPaused(favoriteId: nil, reason: .noSpace(neededBytes: 5_000_000)))
        XCTAssertEqual(m.toast?.message, "Download paused. Free up 5 MB on this iPhone.")
        m.toast = nil
        m.handle(.transferPaused(favoriteId: nil, reason: .networkNotAllowed))
        XCTAssertEqual(m.toast?.message, "Download paused until you're on Wi-Fi.")
        m.toast = nil
        m.handle(.transferPaused(favoriteId: nil, reason: .disconnected))
        XCTAssertNil(m.toast)
    }

    func testRequestedDownloadPausesWithToastThenFinishesWithToast() async throws {
        // Case: Download a remote video (requested), it pauses for Wi-Fi, then finishes.
        // Expected: pause toast "Download paused until you're on Wi-Fi."; after the mock finishes:
        // "Downloaded and checked. Ready offline.", progress cleared, the video is local.
        let core = mock()
        let m = AppTest.model(core)
        await m.start()
        await m.didBecomeActive()
        let video = try await core.favorites(FavoriteQuery()).first { $0.kind == .video }!
        await m.download(video.id)
        m.handle(.transferPaused(favoriteId: video.id, reason: .networkNotAllowed))
        XCTAssertEqual(m.toast?.message, "Download paused until you're on Wi-Fi.")
        await AppTest.eventually("finished", timeout: 6) { m.toast?.message == "Downloaded and checked. Ready offline." }
        XCTAssertNil(m.transfers[video.id])
        XCTAssertNil(m.pausedTransfers[video.id])
        let actual4 = try await core.favorite(id: video.id).summary.localState
        XCTAssertEqual(actual4, .local)
    }

    func testDownloadOfAFileAlreadyHereClearsAtOnce() async throws {
        // Case: Download for a text favorite (nothing to fetch).
        // Expected: no progress left, no toast later, libraryVersion bumped.
        let core = mock()
        let m = AppTest.model(core)
        await m.start()
        await m.didBecomeActive()
        let text = try await core.favorites(FavoriteQuery()).first { $0.kind == .text }!
        let v = m.libraryVersion
        await m.download(text.id)
        XCTAssertNil(m.transfers[text.id])
        XCTAssertGreaterThan(m.libraryVersion, v)
        m.handle(.transferFinished(favoriteId: text.id, ok: true))
        XCTAssertNil(m.toast, "not a requested download any more")
    }

    func testDownloadOfAPurgedFavoriteShowsError() async {
        // Case: Download for an id the core doesn't have.
        // Expected: toast "This item no longer exists."; no progress left.
        let m = AppTest.model(mock())
        await m.start()
        await m.didBecomeActive()
        await m.download("missing")
        XCTAssertNil(m.transfers["missing"])
        XCTAssertEqual(m.toast?.message, "This item no longer exists.")
    }

    func testKeepOfflineOffWiFiExplains() async throws {
        // Case: off Wi-Fi, Keep offline on a remote video.
        // Expected: toast "Kept offline. It downloads on Wi-Fi."; no transfer started.
        let core = mock()
        let m = AppTest.model(core, wifi: false)
        await m.start()
        await m.didBecomeActive()
        let video = try await core.favorites(FavoriteQuery()).first { $0.kind == .video }!
        await m.setKeepOffline(video.id, keep: true, isRemote: true)
        XCTAssertEqual(m.toast?.message, "Kept offline. It downloads on Wi-Fi.")
        XCTAssertNil(m.transfers[video.id])
    }

    func testKeepOfflineOnWiFiStartsTheDownload() async throws {
        // Case: on Wi-Fi, Keep offline on a remote video.
        // Expected: progress shows (transfers has the id) and the finish toast follows.
        let core = mock()
        let m = AppTest.model(core)
        await m.start()
        await m.didBecomeActive()
        let video = try await core.favorites(FavoriteQuery()).first { $0.kind == .video }!
        await m.setKeepOffline(video.id, keep: true, isRemote: true)
        XCTAssertNotNil(m.transfers[video.id])
        await AppTest.eventually("finished", timeout: 6) { m.toast?.message == "Downloaded and checked. Ready offline." }
    }

    // MARK: Other events and toasts

    func testVersionMismatchAndArrivalToasts() async {
        // Case: versionMismatch("Studio Mac"); itemArrived("x", "Menu", "Studio Mac").
        // Expected: "Update FaveShare on Studio Mac to keep syncing."; then "“Menu” arrived from Studio Mac" and
        // "x" highlighted, cleared after about 2 s.
        let m = AppTest.model(mock())
        await m.start()
        m.handle(.versionMismatch(deviceName: "Studio Mac"))
        XCTAssertEqual(m.toast?.message, "Update FaveShare on Studio Mac to keep syncing.")
        m.handle(.itemArrived(id: "x", title: "Menu", fromDevice: "Studio Mac"))
        XCTAssertEqual(m.toast?.message, "“Menu” arrived from Studio Mac")
        XCTAssertTrue(m.arrived.contains("x"))
        await AppTest.eventually("highlight cleared", timeout: 4) { !m.arrived.contains("x") }
    }

    func testDeviceInAnotherGroupToastOpensAddMyDevice() async {
        // Case: peerInOtherGroup("172.168.21.41:52346") — an address entered by hand reached a device of
        // another group (the field case of 2026-12-03); the user taps the toast's action.
        // Expected: the warning "The device at 172.168.21.41 is in another group. Add it with Add my device."
        // (host only) with the action "Add my device"; before the tap no sheet is asked for; the tap selects the
        // Devices tab and asks for the Add my device sheet. An IPv6 address shows without brackets and port.
        let m = AppTest.model(mock())
        await m.start()
        m.tab = .favorites
        m.handle(.peerInOtherGroup(address: "172.168.21.41:52346"))
        XCTAssertEqual(m.toast?.message, "The device at 172.168.21.41 is in another group. Add it with Add my device.")
        XCTAssertEqual(m.toast?.actionTitle, "Add my device")
        XCTAssertEqual(m.toast?.icon, "exclamationmark.triangle.fill")
        XCTAssertFalse(m.addMineRequested)
        m.toast?.action?()
        XCTAssertEqual(m.tab, .devices)
        XCTAssertTrue(m.addMineRequested)
        m.handle(.peerInOtherGroup(address: "[fe80::1]:7"))
        XCTAssertEqual(m.toast?.message, "The device at fe80::1 is in another group. Add it with Add my device.")
    }

    func testHistoryChangedBumpsHistoryVersion() async {
        // Case: historyChanged event.
        // Expected: historyVersion + 1, libraryVersion unchanged.
        let m = AppTest.model(mock())
        await m.start()
        let (h, l) = (m.historyVersion, m.libraryVersion)
        m.handle(.historyChanged)
        XCTAssertEqual(m.historyVersion, h + 1)
        XCTAssertEqual(m.libraryVersion, l)
    }

    func testToastWithoutActionGoesAwayAndNewerToastWins() async {
        // Case: show A then B at once; wait past A's 2.6 s.
        // Expected: B is on screen right away; A's timer does not hide B early; B disappears after ~2.6 s.
        let m = AppTest.model(mock())
        m.show("A")
        m.show("B")
        XCTAssertEqual(m.toast?.message, "B")
        await AppTest.eventually("B hidden", timeout: 5) { m.toast == nil }
    }

    func testErrorToastFallsBackToGenericText() {
        // Case: showError with a non-localized error.
        // Expected: "Something went wrong. Try again."
        struct Plain: Error {}
        let m = AppTest.model(mock())
        m.showError(Plain())
        XCTAssertEqual(m.toast?.message, "Something went wrong. Try again.")
    }

    // MARK: Inbox and pasted clips

    func testIngestSeveralSharedItems() async throws {
        // Case: two items in the Share inbox.
        // Expected: toast "Saved 2 shared items"; both favorites exist; a second ingest shows nothing new.
        let core = mock(seed: false)
        let m = AppTest.model(core)
        let w = InboxWriter(group: m.group)
        _ = try w.writeText("Hello", title: "One", collectionId: nil)
        _ = try w.writeLink(URL(string: "https://example.com/two")!, title: "Two", collectionId: nil)
        await m.start()
        await m.ingestInbox()
        XCTAssertEqual(m.toast?.message, "Saved 2 shared items")
        let titles = try await core.favorites(FavoriteQuery()).map(\.title)
        XCTAssertEqual(Set(titles), ["One", "Two"])
        m.toast = nil
        await m.ingestInbox()
        XCTAssertNil(m.toast)
    }

    func testRecordPastedTextThenRepeat() async throws {
        // Case: Paste "Order 42 ships today" twice.
        // Expected: one History clip (a repeat only updates the time); historyVersion bumped once per new clip.
        let core = mock(seed: false)
        let m = AppTest.model(core)
        await m.start()
        await m.recordPasted(.text("Order 42 ships today"))
        await m.recordPasted(.text("Order 42 ships today"))
        let h = try await core.history(search: "")
        XCTAssertEqual(h.map(\.text), ["Order 42 ships today"])
        XCTAssertEqual(h.first?.kind, .text)
    }

    func testRecordPastedWithHistoryOffKeepsNothing() async throws {
        // Case: History turned off in settings, then Paste a link.
        // Expected: no clip recorded.
        let core = mock(seed: false)
        let m = AppTest.model(core)
        await m.start()
        var s = await core.settings()
        s.historyEnabled = false
        try await core.updateSettings(s)
        await m.reloadAll()
        await m.recordPasted(.link(URL(string: "https://example.com")!))
        let actual5 = try await core.history(search: "").count
        XCTAssertEqual(actual5, 0)
    }

    func testCheckClipboardOnOpenNeverReadsUnderTests() async throws {
        // Case: checkClipboardOnOpen on, but launched with noClipboardCheck (always under XCTest).
        // Expected: nothing recorded (the general pasteboard is never read).
        let core = mock(seed: false)
        let m = AppTest.model(core)
        await m.start()
        await m.checkClipboardOnOpen()
        let actual6 = try await core.history(search: "").count
        XCTAssertEqual(actual6, 0)
    }

    func testUpdateSettingsAppliesLocallyAndInCore() async throws {
        // Case: updateSettings turns clipboard sharing off and keeps files 60 minutes.
        // Expected: model.settings shows it at once; the core has it shortly after.
        let core = mock(seed: false)
        let m = AppTest.model(core)
        await m.start()
        m.updateSettings { $0.clipboardSync = false; $0.clipFileMinutes = 60 }
        XCTAssertFalse(m.settings.clipboardSync)
        await AppTest.eventually("core has it") { let s = await core.settings(); return !s.clipboardSync && s.clipFileMinutes == 60 }
    }
}
