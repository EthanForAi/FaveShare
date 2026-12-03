import XCTest
import LocalPocketKit
@testable import LocalPocketMac

/// AppEnvironment: which builds charge (Direct vs App Store vs demo data), the paywall gate on every
/// paid action, and how core events reach the models.
@MainActor
final class AppEnvironmentTests: XCTestCase {
    // MARK: Flavour and subscription

    func test_always_unlocked_table() {
        // Case: every combination of build flavour, demo data, forced state and `-LPSubscription store`.
        // Expected: only Direct or demo data without a forced state and without "store" never charges.
        let active = Subscription.State.active(expires: nil, inTrial: false)
        let rows: [(String, Bool, Bool, Subscription.State?, Bool, Bool)] = [
            ("direct, real core", true, false, nil, false, true),
            ("direct, mock", true, true, nil, false, true),
            ("app store, mock (demo)", false, true, nil, false, true),
            ("app store, real core", false, false, nil, false, false),
            ("direct, forced inactive", true, false, .inactive, false, false),
            ("direct, forced active", true, false, active, false, false),
            ("app store mock, forced inactive", false, true, .inactive, false, false),
            ("direct, store", true, false, nil, true, false),
            ("app store mock, store", false, true, nil, true, false),
        ]
        for (label, full, mock, forced, store, expected) in rows {
            XCTAssertEqual(AppEnvironment.alwaysUnlocked(fullFileAccess: full, mock: mock, forced: forced, askStore: store), expected, label)
        }
    }

    func test_this_test_host_is_the_always_unlocked_direct_build() {
        // Case: the unit-test host (Direct build, MockCore), no launch arguments.
        // Expected: Direct flavour with full file access; the subscription never charges and allows paid features.
        XCTAssertTrue(BuildFlavor.fullFileAccess)
        let env = AppEnvironment(core: MockCore(deviceName: "Mac", kind: .mac), pasteboard: privatePasteboard())
        XCTAssertTrue(env.subscription.alwaysUnlocked)
        XCTAssertTrue(env.subscription.allowsPaidFeatures)
        XCTAssertTrue(env.requirePaid())
        XCTAssertFalse(env.showPaywall)
    }

    func test_subscription_states_and_paid_features() {
        // Case: App Store build states: checking, forced trial, forced active, forced inactive.
        // Expected: paid features allowed while checking, in a trial and when active; not when inactive; trial flag only for trial.
        XCTAssertTrue(Subscription(alwaysUnlocked: false, forced: nil).allowsPaidFeatures, "checking")
        let trial = Subscription(alwaysUnlocked: false, forced: Subscription.forcedState("trial"))
        XCTAssertTrue(trial.allowsPaidFeatures); XCTAssertTrue(trial.isInTrial)
        let active = Subscription(alwaysUnlocked: false, forced: Subscription.forcedState("ACTIVE"))
        XCTAssertTrue(active.allowsPaidFeatures); XCTAssertFalse(active.isInTrial)
        let inactive = Subscription(alwaysUnlocked: false, forced: Subscription.forcedState("inactive"))
        XCTAssertFalse(inactive.allowsPaidFeatures)
        XCTAssertNil(Subscription.forcedState("store"))
        XCTAssertNil(Subscription.forcedState(nil))
    }

    func test_lapsed_subscription_blocks_every_paid_action_and_opens_paywall() async throws {
        // Case: App Store build with a lapsed subscription (forced inactive); the user tries to add a note,
        // import a file, star a History clip, save the clipboard, invite a nearby device and show a code.
        // Expected: each opens the paywall and changes nothing: no new favorite, the clip not starred,
        // no invitation sheet, no code. The library stays viewable (8 favorites listed).
        let core = MockCore(deviceName: "Mac", kind: .mac)
        let env = startedEnv(core, subscription: Subscription(alwaysUnlocked: false, forced: .inactive))
        XCTAssertFalse(env.subscription.allowsPaidFeatures)
        await env.library.reload()
        XCTAssertEqual(env.library.items.count, 8)

        let id = await env.library.createText(title: "", body: "New note", collectionId: nil)
        XCTAssertNil(id)
        XCTAssertTrue(env.showPaywall)
        env.showPaywall = false

        let file = FileManager.default.temporaryDirectory.appendingPathComponent("lp-gate-\(UUID().uuidString).txt")
        try Data("x".utf8).write(to: file)
        defer { try? FileManager.default.removeItem(at: file) }
        await env.library.importFiles([file])
        XCTAssertTrue(env.showPaywall); env.showPaywall = false

        await env.history.refresh()
        let text = try XCTUnwrap(env.history.clips.first { $0.kind == .text })
        await env.history.star(text)
        XCTAssertTrue(env.showPaywall); env.showPaywall = false
        await env.history.refresh()
        XCTAssertEqual(env.history.clips.first { $0.id == text.id }?.favorited, false)

        await env.library.saveClipboard()
        XCTAssertTrue(env.showPaywall); env.showPaywall = false

        await env.devices.invite(NearbyDevice(id: "demo-iphone", model: "iPhone 17", kind: .iphone, shortCode: nil, inOtherGroup: false))
        XCTAssertNil(env.devices.outgoing)
        XCTAssertTrue(env.showPaywall); env.showPaywall = false

        await env.devices.askToJoin(NearbyDevice(id: "demo-mac", model: "MacBook Air", kind: .mac, shortCode: nil, inOtherGroup: true, canAskToJoin: true))
        XCTAssertNil(env.devices.outgoingJoin)
        XCTAssertTrue(env.showPaywall)

        let count = try await core.favorites(FavoriteQuery()).count
        XCTAssertEqual(count, 8)
    }

    func test_lapsed_subscription_still_allows_viewing_copying_and_deleting() async throws {
        // Case: lapsed subscription; the user copies a favorite, deletes one and restores it.
        // Expected: no paywall; copy writes to the pasteboard; delete and restore work.
        let core = MockCore(deviceName: "Mac", kind: .mac)
        let env = startedEnv(core, subscription: Subscription(alwaysUnlocked: false, forced: .inactive))
        let pb = privatePasteboard()
        env.library.pasteboard = pb
        await env.library.reload()
        let first = try XCTUnwrap(env.library.items.first { $0.kind == .text })
        let copied = await env.library.copy(ids: [first.id])
        XCTAssertTrue(copied)
        XCTAssertNotNil(pb.string(forType: .string))
        env.library.requestDelete(ids: [first.id])
        await env.library.confirmDelete()
        await env.library.restore(ids: [first.id])
        let trash = try await core.trash()
        XCTAssertTrue(trash.isEmpty)
        XCTAssertFalse(env.showPaywall)
    }

    // MARK: Event routing

    func test_item_arrived_highlights_and_names_the_device() async {
        // Case: itemArrived for a 40-character title from "Wen's iPhone".
        // Expected: the row glows (freshIds) and the toast cuts the title at 26 characters: “…” arrived from Wen's iPhone.
        let env = startedEnv(MockCore(deviceName: "Mac", kind: .mac))
        let title = String(repeating: "a", count: 40)
        env.handle(.itemArrived(id: "f1", title: title, fromDevice: "Wen's iPhone"))
        XCTAssertTrue(env.library.freshIds.contains("f1"))
        XCTAssertEqual(env.toasts.current?.message, "“\(String(repeating: "a", count: 26))…” arrived from Wen's iPhone")
        XCTAssertEqual(env.toasts.current?.style, .success)
    }

    func test_transfer_events_update_progress_and_only_no_space_toasts() async {
        // Case: progress 1/4, paused (disconnected), progress again, paused (no space, 2 MB), finished not ok.
        // Expected: 0.25; paused without toast; paused with "Download paused. Free up 2 MB on this Mac."; finished
        // clears both and warns "A file didn't pass its check. It will be downloaded again."
        let env = startedEnv(MockCore(deviceName: "Mac", kind: .mac))
        env.handle(.transferProgress(favoriteId: "f", done: 1, total: 4))
        XCTAssertEqual(env.library.transfers["f"], 0.25)
        env.handle(.transferPaused(favoriteId: "f", reason: .disconnected))
        XCTAssertNil(env.toasts.current)
        XCTAssertEqual(env.library.pausedTransfers["f"], .disconnected)
        env.handle(.transferProgress(favoriteId: "f", done: 2, total: 4))
        env.handle(.transferPaused(favoriteId: "f", reason: .noSpace(neededBytes: 2_000_000)))
        XCTAssertEqual(env.toasts.current?.message, "Download paused. Free up 2 MB on this Mac.")
        XCTAssertEqual(env.toasts.current?.style, .warning)
        env.handle(.transferFinished(favoriteId: "f", ok: false))
        XCTAssertNil(env.library.transfers["f"])
        XCTAssertNil(env.library.pausedTransfers["f"])
        XCTAssertEqual(env.toasts.current?.message, "A file didn't pass its check. It will be downloaded again.")
    }

    func test_transfer_events_without_favorite_or_total_are_ignored() async {
        // Case: progress with total 0, progress/paused/finished without a favorite id (clipboard files).
        // Expected: no progress, nothing paused, no toast.
        let env = startedEnv(MockCore(deviceName: "Mac", kind: .mac))
        env.handle(.transferProgress(favoriteId: "f", done: 0, total: 0))
        env.handle(.transferProgress(favoriteId: nil, done: 1, total: 2))
        env.handle(.transferPaused(favoriteId: nil, reason: .disconnected))
        env.handle(.transferFinished(favoriteId: nil, ok: true))
        XCTAssertTrue(env.library.transfers.isEmpty)
        XCTAssertTrue(env.library.pausedTransfers.isEmpty)
        XCTAssertNil(env.toasts.current)
    }

    func test_version_mismatch_and_removed_events() async {
        // Case: versionMismatch from "Wen's iPhone", then removedFromGroup.
        // Expected: the banner name is set with toast "Update FaveShare on Wen's iPhone to keep syncing.";
        // then the warning "This Mac was removed from your sync group."
        let env = startedEnv(MockCore(deviceName: "Mac", kind: .mac))
        env.handle(.versionMismatch(deviceName: "Wen's iPhone"))
        XCTAssertEqual(env.devices.versionMismatchDevice, "Wen's iPhone")
        XCTAssertEqual(env.toasts.current?.message, "Update FaveShare on Wen's iPhone to keep syncing.")
        env.handle(.removedFromGroup)
        XCTAssertEqual(env.toasts.current?.message, "This Mac was removed from your sync group.")
        XCTAssertEqual(env.toasts.current?.style, .warning)
    }

    func test_device_in_another_group_is_a_warning_with_the_host() async {
        // Case: peerInOtherGroup("172.168.21.41:52346"), then "[fe80::1]:7" (addresses entered by hand that
        // reached a device of another group).
        // Expected: warning toasts "The device at 172.168.21.41 is in another group. Add it with Add my
        // device." and "The device at fe80::1 is in another group. …" (host only); nothing else changes.
        let env = startedEnv(MockCore(deviceName: "Mac", kind: .mac))
        env.handle(.peerInOtherGroup(address: "172.168.21.41:52346"))
        XCTAssertEqual(env.toasts.current?.message, "The device at 172.168.21.41 is in another group. Add it with Add my device.")
        XCTAssertEqual(env.toasts.current?.style, .warning)
        env.handle(.peerInOtherGroup(address: "[fe80::1]:7"))
        XCTAssertEqual(env.toasts.current?.message, "The device at fe80::1 is in another group. Add it with Add my device.")
        XCTAssertNil(env.devices.versionMismatchDevice)
    }

    func test_invite_received_replaces_prompt_and_closed_matches_id() async {
        // Case: two invitations arrive one after the other; then inviteClosed for the first one.
        // Expected: the prompt shows the newest; closing the older id leaves it; closing its id hides it.
        let env = startedEnv(MockCore(deviceName: "Mac", kind: .mac))
        let a = IncomingInvite(id: 1, fromName: "A", fromKind: .iphone, personName: nil, people: [], number: 10)
        let b = IncomingInvite(id: 2, fromName: "B", fromKind: .mac, personName: "Bo", people: ["Bo"], number: 11, mine: true)
        env.handle(.inviteReceived(a))
        env.handle(.inviteReceived(b))
        XCTAssertEqual(env.devices.incomingInvite, b)
        env.handle(.inviteClosed(id: 1))
        XCTAssertEqual(env.devices.incomingInvite, b)
        env.handle(.inviteClosed(id: 2))
        XCTAssertNil(env.devices.incomingInvite)
    }

    func test_history_changed_refreshes_history_and_counts() async throws {
        // Case: a clip recorded in the core (historyChanged event through the real stream).
        // Expected: History lists it first and the sidebar count goes from 6 to 7.
        let core = MockCore(deviceName: "Mac", kind: .mac)
        let env = startedEnv(core)
        await waitUntil("first load") { env.library.historyCount == 6 }
        _ = try await core.recordClip(NewClip(content: .text("fresh clip"), sourceApp: "Notes"))
        await waitUntil("history refreshed") { env.history.clips.first?.text == "fresh clip" && env.library.historyCount == 7 }
    }
}
