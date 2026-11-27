import XCTest
import LocalPocketKit
@testable import LocalPocketMac

/// Devices screen logic on MockCore: nearby invites (sending and answering), "Add my device" vs a
/// new person, removal and leaving, Team names, joins and their error messages. Events go through
/// `AppEnvironment` as in the app.
@MainActor
final class DevicesInviteTests: XCTestCase {
    private let iphone = NearbyDevice(id: "demo-iphone", model: "iPhone 17", kind: .iphone, shortCode: "4821", inOtherGroup: false)

    private func mac(group: Bool = false, outcome: InviteOutcome = .joined) -> MockCore {
        let core = MockCore(deviceName: "Studio Mac", kind: .mac, hasGroup: group)
        core.syncDelay = .milliseconds(20)
        core.demoInviteOutcome = outcome
        core.demoInviteDelay = .milliseconds(40)
        return core
    }

    // MARK: Sending an invitation

    func test_add_my_device_from_mac_without_group_ends_joined_as_my_device() async throws {
        // Case: a Mac with no group invites the nearby "iPhone 17" with Add my device; it accepts.
        // Expected: the sheet waits with number 47, then says "My iPhone 17 is now one of your devices";
        // the Mac now has a group made by the invite (autoPassword), the phone left the nearby list,
        // and the start screen is gone.
        let env = startedEnv(mac())
        let dev = env.devices
        await dev.reloadNearby()
        XCTAssertEqual(dev.invitable.map(\.id), ["demo-iphone", "demo-mac"])
        XCTAssertTrue(dev.showsStartScreen)
        await dev.invite(iphone, mine: true)
        let waiting = try XCTUnwrap(dev.outgoing)
        XCTAssertEqual(waiting.invite.numberText, "47")
        XCTAssertTrue(waiting.mine)
        XCTAssertEqual(waiting.model, "iPhone 17")
        XCTAssertNil(waiting.outcome)
        await waitUntil("answer") { dev.outgoing?.outcome != nil }
        XCTAssertEqual(dev.outgoing?.outcome, .joined)
        XCTAssertEqual(dev.outgoing?.answeredName, "My iPhone 17")
        XCTAssertEqual(dev.outcomeText(.joined, name: "My iPhone 17", mine: true), "My iPhone 17 is now one of your devices")
        await waitUntil("group made by the invite") { dev.group.hasGroup && !dev.invitable.contains { $0.id == "demo-iphone" } }
        XCTAssertTrue(dev.group.autoPassword, "no password card for a group made by an invite")
        XCTAssertFalse(dev.showsStartScreen)
        XCTAssertEqual(dev.invitable.map(\.id), ["demo-mac"])
    }

    func test_invite_new_person_ends_joined_with_shared_group_wording() async {
        // Case: the Mac (already in a group) invites the iPhone as a new person; it accepts.
        // Expected: outcome joined, answered name "Anna's iPhone 17", text "Anna's iPhone 17 joined your shared group";
        // the existing group keeps its typed password (not autoPassword).
        let env = startedEnv(mac(group: true))
        let dev = env.devices
        await dev.invite(iphone, mine: false)
        XCTAssertEqual(dev.outgoing?.mine, false)
        await waitUntil("answer") { dev.outgoing?.outcome != nil }
        XCTAssertEqual(dev.outgoing?.answeredName, "Anna's iPhone 17")
        XCTAssertEqual(dev.outcomeText(.joined, name: "Anna's iPhone 17"), "Anna's iPhone 17 joined your shared group")
        await waitUntil("refresh") { !dev.invitable.contains { $0.id == "demo-iphone" } }
        XCTAssertFalse(dev.group.autoPassword)
    }

    func test_declined_invite_leaves_mac_without_group_and_phone_still_listed() async {
        // Case: a Mac with no group invites the iPhone; it declines.
        // Expected: outcome declined, the answer names the model ("iPhone 17 said no this time");
        // the Mac still has no group (start screen) and the phone stays invitable.
        let env = startedEnv(mac(outcome: .declined))
        let dev = env.devices
        await dev.reloadNearby()
        await dev.invite(iphone)
        await waitUntil("answer") { dev.outgoing?.outcome != nil }
        XCTAssertEqual(dev.outgoing?.outcome, .declined)
        XCTAssertEqual(dev.outgoing?.answeredName, "iPhone 17")
        XCTAssertEqual(dev.outcomeText(.declined, name: dev.outgoing!.answeredName!), "iPhone 17 said no this time")
        await settle()
        XCTAssertFalse(dev.group.hasGroup)
        XCTAssertTrue(dev.showsStartScreen)
        XCTAssertTrue(dev.invitable.contains { $0.id == "demo-iphone" })
    }

    func test_busy_invite_says_try_again_and_creates_nothing() async {
        // Case: the invited iPhone is answering another invitation (busy).
        // Expected: outcome busy with "iPhone 17 is answering another invitation. Try again in a moment."; no group.
        let env = startedEnv(mac(outcome: .busy))
        let dev = env.devices
        await dev.invite(iphone)
        await waitUntil("answer") { dev.outgoing?.outcome != nil }
        XCTAssertEqual(dev.outgoing?.outcome, .busy)
        XCTAssertEqual(dev.outcomeText(.busy, name: "iPhone 17"), "iPhone 17 is answering another invitation. Try again in a moment.")
        await settle()
        XCTAssertFalse(dev.group.hasGroup)
    }

    func test_outcome_texts_for_every_outcome_mine_and_new_person() {
        // Case: every InviteOutcome, for "Add my device" and for a new person.
        // Expected: the exact sentence in each row; only joined differs between the two.
        let dev = DevicesModel(core: mac(), toasts: ToastCenter())
        let rows: [(InviteOutcome, Bool, String)] = [
            (.joined, true, "Pad is now one of your devices"),
            (.joined, false, "Pad joined your shared group"),
            (.declined, true, "Pad said no this time"),
            (.declined, false, "Pad said no this time"),
            (.busy, false, "Pad is answering another invitation. Try again in a moment."),
            (.alreadyMember, true, "Pad is already in your group"),
            (.noAnswer, false, "No answer from Pad. Make sure FaveShare is open on it, then try again."),
            (.failed, true, "Pad couldn't be added. Try again."),
        ]
        for (o, mine, expected) in rows {
            XCTAssertEqual(dev.outcomeText(o, name: "Pad", mine: mine), expected, "\(o) mine=\(mine)")
        }
    }

    func test_answer_for_another_invitation_is_ignored() async {
        // Case: an inviteAnswered event arrives for an id other than the invitation on screen.
        // Expected: the waiting sheet stays unanswered.
        let env = startedEnv(mac(group: true))
        env.devices.outgoing = .init(invite: OutgoingInvite(id: 7, number: 12), model: "iPhone 17")
        env.handle(.inviteAnswered(id: 8, outcome: .joined, name: "Anna's iPhone"))
        XCTAssertNil(env.devices.outgoing?.outcome)
        XCTAssertNil(env.devices.outgoing?.answeredName)
        env.handle(.inviteAnswered(id: 7, outcome: .noAnswer, name: "iPhone 17"))
        XCTAssertEqual(env.devices.outgoing?.outcome, .noAnswer)
        XCTAssertEqual(env.devices.outgoing?.answeredName, "iPhone 17")
    }

    func test_cancel_before_answer_withdraws_and_no_answer_or_group_follows() async {
        // Case: a Mac with no group invites the iPhone and cancels before it answers.
        // Expected: the sheet closes (outgoing nil), no answer arrives later and no group is made.
        let env = startedEnv(mac())
        let dev = env.devices
        await dev.invite(iphone)
        XCTAssertNotNil(dev.outgoing)
        await dev.cancelOutgoing()
        XCTAssertNil(dev.outgoing)
        await settle(250)
        XCTAssertNil(dev.outgoing)
        XCTAssertFalse(dev.group.hasGroup)
    }

    func test_cancel_after_answer_only_closes_the_sheet() async {
        // Case: the invitation was answered (joined), then the user closes the sheet.
        // Expected: outgoing nil; the group made by the answer stays.
        let env = startedEnv(mac())
        let dev = env.devices
        await dev.invite(iphone, mine: true)
        await waitUntil("answer") { dev.outgoing?.outcome == .joined }
        await dev.cancelOutgoing()
        XCTAssertNil(dev.outgoing)
        await waitUntil("group") { dev.group.hasGroup }
    }

    func test_invite_while_off_the_network_is_refused_and_list_is_empty() async {
        // Case: the Mac is off Wi-Fi/Ethernet and the user clicks Invite on a device it saw before.
        // Expected: the nearby list is empty, the invite fails with the core's network message, no sheet.
        let core = mac()
        let env = startedEnv(core)
        await core.setNetworkAllowed(false)
        await env.devices.reloadNearby()
        XCTAssertTrue(env.devices.invitable.isEmpty)
        await env.devices.invite(iphone)
        XCTAssertNil(env.devices.outgoing)
        XCTAssertEqual(env.toasts.current?.message, text(.networkNotAllowed))
        XCTAssertEqual(env.toasts.current?.style, .error)
    }

    func test_invite_while_sync_paused_is_refused() async {
        // Case: sync is paused in Settings, then the user invites a nearby device.
        // Expected: the core's gate is closed: error toast, no sheet.
        let core = mac(group: true)
        let env = startedEnv(core)
        await env.settings.refresh()
        await env.settings.update { $0.syncPaused = true }
        await env.devices.invite(iphone)
        XCTAssertNil(env.devices.outgoing)
        XCTAssertEqual(env.toasts.current?.message, text(.networkNotAllowed))
    }

    func test_invite_device_that_went_away_says_not_found_and_reloads() async {
        // Case: the user invites a device that is no longer nearby (unknown id).
        // Expected: "This item no longer exists." error, no sheet, the list re-read from the core.
        let env = startedEnv(mac())
        let gone = NearbyDevice(id: "gone", model: "iPad", kind: .ipad, shortCode: nil, inOtherGroup: false)
        await env.devices.invite(gone)
        XCTAssertNil(env.devices.outgoing)
        XCTAssertEqual(env.toasts.current?.message, text(.notFound))
        XCTAssertEqual(env.devices.invitable.map(\.id), ["demo-iphone", "demo-mac"])
    }

    // MARK: Answering an invitation

    private func incoming(_ env: AppEnvironment, _ core: MockCore, mine: Bool) async throws -> IncomingInvite {
        core.simulateIncomingInvite(from: "Wen's iPhone", person: "Wen", mine: mine)
        await waitUntil("prompt") { env.devices.incomingInvite != nil }
        return try XCTUnwrap(env.devices.incomingInvite)
    }

    func test_accept_new_person_invite_with_trimmed_name() async throws {
        // Case: Wen's iPhone invites this Mac (no group) to the shared group; the user types "  Lin  " and accepts.
        // Expected: prompt closes, toast "You joined Wen's shared group", the Mac has a group and is "Lin" to the team.
        let core = mac()
        let env = startedEnv(core)
        let inv = try await incoming(env, core, mine: false)
        XCTAssertEqual(inv.people, ["Wen", "Anna"])
        XCTAssertFalse(inv.mine)
        let err = await env.devices.answerInvite(inv, accept: true, name: "  Lin  ")
        XCTAssertNil(err)
        XCTAssertNil(env.devices.incomingInvite)
        XCTAssertEqual(env.toasts.current?.message, "You joined Wen's shared group")
        XCTAssertEqual(env.toasts.current?.style, .success)
        XCTAssertTrue(env.devices.group.hasGroup)
        XCTAssertEqual(env.devices.group.myPersonName, "Lin")
        XCTAssertFalse(env.devices.showsStartScreen)
    }

    func test_accept_add_my_device_takes_the_inviters_person() async throws {
        // Case: Wen's iPhone invites this Mac as one of Wen's own devices; accepted (name field not shown, empty).
        // Expected: toast "This Mac is now linked with Wen's iPhone"; the Mac's person name is Wen's.
        let core = mac()
        let env = startedEnv(core)
        let inv = try await incoming(env, core, mine: true)
        XCTAssertTrue(inv.mine)
        _ = await env.devices.answerInvite(inv, accept: true, name: "")
        XCTAssertEqual(env.toasts.current?.message, "This Mac is now linked with Wen's iPhone")
        XCTAssertEqual(env.devices.group.myPersonName, "Wen")
    }

    func test_accept_with_blank_name_joins_without_person_name() async throws {
        // Case: a new-person invitation accepted with a name of spaces and a tab.
        // Expected: joined, no person name (the core is asked with nil).
        let core = mac()
        let env = startedEnv(core)
        let inv = try await incoming(env, core, mine: false)
        _ = await env.devices.answerInvite(inv, accept: true, name: " \t ")
        XCTAssertTrue(env.devices.group.hasGroup)
        XCTAssertNil(env.devices.group.myPersonName)
    }

    func test_accept_with_cjk_and_emoji_name_keeps_it() async throws {
        // Case: a new-person invitation accepted as "王小明 🎉".
        // Expected: the team sees exactly "王小明 🎉".
        let core = mac()
        let env = startedEnv(core)
        let inv = try await incoming(env, core, mine: false)
        _ = await env.devices.answerInvite(inv, accept: true, name: "王小明 🎉")
        XCTAssertEqual(env.devices.group.myPersonName, "王小明 🎉")
    }

    func test_decline_keeps_mac_as_it_was() async throws {
        // Case: the user declines an invitation on a Mac with no group.
        // Expected: prompt closes, no toast, still no group (start screen).
        let core = mac()
        let env = startedEnv(core)
        let inv = try await incoming(env, core, mine: false)
        let err = await env.devices.answerInvite(inv, accept: false, name: "Lin")
        XCTAssertNil(err)
        XCTAssertNil(env.devices.incomingInvite)
        XCTAssertNil(env.toasts.current)
        XCTAssertFalse(env.devices.group.hasGroup)
        XCTAssertTrue(env.devices.showsStartScreen)
        let pending = await core.pendingInvite()
        XCTAssertNil(pending)
    }

    func test_invitation_closed_by_expiry_hides_only_that_prompt() async throws {
        // Case: inviteClosed arrives first for another id, then for the invitation on screen (it timed out).
        // Expected: the other id leaves the prompt; the matching id closes it.
        let core = mac()
        let env = startedEnv(core)
        let inv = try await incoming(env, core, mine: false)
        env.handle(.inviteClosed(id: inv.id &+ 1))
        XCTAssertEqual(env.devices.incomingInvite?.id, inv.id)
        env.handle(.inviteClosed(id: inv.id))
        XCTAssertNil(env.devices.incomingInvite)
    }

    func test_answer_after_invitation_expired_shows_error_and_closes_prompt() async throws {
        // Case: the prompt is still on screen but the core no longer has the invitation (expired), user accepts.
        // Expected: "This item no longer exists." error toast, prompt closed, no group, returns nil (sheet just closes).
        let core = mac()
        let env = startedEnv(core)
        let stale = IncomingInvite(id: 999_999_999, fromName: "Wen's iPhone", fromKind: .iphone, personName: "Wen", people: ["Wen"], number: 3)
        env.devices.incomingInvite = stale
        let err = await env.devices.answerInvite(stale, accept: true, name: "Lin")
        XCTAssertNil(err)
        XCTAssertNil(env.devices.incomingInvite)
        XCTAssertEqual(env.toasts.current?.message, text(.notFound))
        XCTAssertFalse(env.devices.group.hasGroup)
    }

    func test_accept_invite_after_this_mac_was_removed_rejoins() async throws {
        // Case: this Mac was removed from its group by the iPhone (start screen with the removed note),
        // then a nearby invitation arrives and is accepted.
        // Expected: before: removedFromGroup, no group, start screen, pill "Removed from group", no leave warning;
        // after: in a group again, not removed, start screen gone.
        let core = mac(group: true)
        let phone = MockCore(deviceName: "iPhone", kind: .iphone)
        MockCore.link(core, phone)
        let env = startedEnv(core)
        await env.devices.refresh()
        try await phone.removeMember(deviceId: core.deviceId)
        await waitUntil("removed") { env.devices.group.removedFromGroup }
        XCTAssertFalse(env.devices.group.hasGroup)
        XCTAssertTrue(env.devices.showsStartScreen)
        await env.status.refresh()
        XCTAssertEqual(env.status.pill.text, "Removed from group")
        XCTAssertEqual(env.status.menuTitle, "This Mac was removed from its sync group")
        XCTAssertNil(DevicesModel.leaveWarning(env.devices.group, mine: false))
        XCTAssertEqual(env.toasts.current?.message, "This Mac was removed from your sync group.")
        let inv = try await incoming(env, core, mine: false)
        _ = await env.devices.answerInvite(inv, accept: true, name: "Lin")
        XCTAssertTrue(env.devices.group.hasGroup)
        XCTAssertFalse(env.devices.group.removedFromGroup)
        XCTAssertFalse(env.devices.showsStartScreen)
        withExtendedLifetime(phone) {}
    }

    // MARK: Start screen, warnings, codes

    func test_start_screen_shows_for_no_group_or_starting_new() async {
        // Case: a Mac without a group; a Mac in a group; the same Mac after "Start a new group".
        // Expected: start screen, group screen, start screen (removal is covered by the rejoin test).
        let none = DevicesModel(core: mac(), toasts: ToastCenter())
        await none.refresh()
        XCTAssertTrue(none.showsStartScreen)
        let inGroup = DevicesModel(core: mac(group: true), toasts: ToastCenter())
        await inGroup.refresh()
        XCTAssertFalse(inGroup.showsStartScreen)
        inGroup.startingNewGroup = true
        XCTAssertTrue(inGroup.showsStartScreen)
    }

    func test_leave_warning_names_up_to_three_other_devices() {
        // Case: the group this Mac is in when an invitation arrives, for an "Add my device" invitation (mine) and for
        // a shared-group invitation.
        // Expected: no group / removed / alone → nil for both. Add my device (this Mac leaves My devices and the
        // shared group): the other devices' names (first three). Shared-group invitation (1.1: My devices stay
        // linked and join too): nil when not in a shared group or when it has only my own devices; in a shared group
        // the other people's devices (first three, mine left out): "You leave your current shared group …".
        let me = member("Studio Mac", .mac, this: true, person: "p-me")
        func g(_ others: [DeviceInfo], has: Bool = true, removed: Bool = false, shared: Bool = false) -> GroupState {
            GroupState(hasGroup: has, members: [me] + others, passwordChangeRecommended: false, removedFromGroup: removed,
                       myPersonId: "p-me", inShared: shared)
        }
        for mine in [true, false] {
            XCTAssertNil(DevicesModel.leaveWarning(g([member("iPhone")], has: false, shared: true), mine: mine), "\(mine)")
            XCTAssertNil(DevicesModel.leaveWarning(g([member("iPhone")], removed: true, shared: true), mine: mine), "\(mine)")
            XCTAssertNil(DevicesModel.leaveWarning(g([], shared: true), mine: mine), "\(mine)")
        }
        XCTAssertEqual(DevicesModel.leaveWarning(g([member("iPhone")]), mine: true),
                       "This Mac leaves its current group first and stops syncing with iPhone. To link your own devices again, use Add my device.")
        XCTAssertEqual(DevicesModel.leaveWarning(g([member("A"), member("B"), member("C"), member("D")]), mine: true),
                       "This Mac leaves its current group first and stops syncing with A, B, and C. To link your own devices again, use Add my device.")
        let myPhone = member("My iPhone", person: "p-me"), unknownPerson = member("Old iPhone")
        let anna = member("Anna's Mac", .mac, person: "p-anna"), annaPhone = member("Anna's iPhone", person: "p-anna")
        let bo = member("Bo's Mac", .mac, person: "p-bo"), cy = member("Cy's iPad", .ipad, person: "p-cy")
        XCTAssertNil(DevicesModel.leaveWarning(g([myPhone, anna]), mine: false), "not in a shared group")
        XCTAssertNil(DevicesModel.leaveWarning(g([myPhone, unknownPerson], shared: true), mine: false), "only my devices")
        XCTAssertEqual(DevicesModel.leaveWarning(g([myPhone, anna], shared: true), mine: false),
                       "You leave your current shared group and stop syncing with Anna's Mac. Your own devices stay linked.")
        XCTAssertEqual(DevicesModel.leaveWarning(g([myPhone, anna, annaPhone, bo, cy], shared: true), mine: false),
                       "You leave your current shared group and stop syncing with Anna's Mac, Anna's iPhone, and Bo's Mac. Your own devices stay linked.")
        XCTAssertEqual(DevicesModel.leaveWarning(g([myPhone, anna], shared: true), mine: true),
                       "This Mac leaves its current group first and stops syncing with My iPhone and Anna's Mac. To link your own devices again, use Add my device.")
    }

    func test_code_countdown_boundaries() {
        // Case: an invite code expiring 600 s, 61 s, 59.5 s, 0.4 s, 0 s and −1 s from now.
        // Expected: "Valid for 10:00", "Valid for 1:01", "Valid for 0:59", "Valid for 0:00", then nil (expired) twice.
        let now = Date(timeIntervalSinceReferenceDate: 1_000_000)
        XCTAssertEqual(DevicesModel.validFor(now.addingTimeInterval(600), now: now), "Valid for 10:00")
        XCTAssertEqual(DevicesModel.validFor(now.addingTimeInterval(61), now: now), "Valid for 1:01")
        XCTAssertEqual(DevicesModel.validFor(now.addingTimeInterval(59.5), now: now), "Valid for 0:59")
        XCTAssertEqual(DevicesModel.validFor(now.addingTimeInterval(0.4), now: now), "Valid for 0:00")
        XCTAssertNil(DevicesModel.validFor(now, now: now))
        XCTAssertNil(DevicesModel.validFor(now.addingTimeInterval(-1), now: now))
    }

    func test_new_member_joining_while_code_shows_clears_code_and_says_who() async throws {
        // Case: the Mac shows an Add my device code; an iPhone joins (linked) and Devices refreshes.
        // Expected: the code disappears and the toast says "iPhone joined the group".
        let core = mac(group: true)
        let dev = DevicesModel(core: core, toasts: ToastCenter())
        await dev.refresh()
        await dev.makeInvite(myDevice: true)
        XCTAssertEqual(dev.invite?.code, MockCore.demoDeviceCode)
        XCTAssertEqual(dev.invite?.myDevice, true)
        let phone = MockCore(deviceName: "iPhone", kind: .iphone)
        MockCore.link(core, phone)
        await dev.refresh()
        XCTAssertNil(dev.invite)
        XCTAssertEqual(dev.toasts.current?.message, "iPhone joined the group")
        withExtendedLifetime(phone) {}
    }

    func test_make_invite_without_group_says_set_up_first() async {
        // Case: Show a code on a Mac that has no group.
        // Expected: no code, toast "Set up your sync group first."
        let dev = DevicesModel(core: mac(), toasts: ToastCenter())
        await dev.makeInvite(myDevice: false)
        XCTAssertNil(dev.invite)
        XCTAssertEqual(dev.toasts.current?.message, text(.noGroup))
    }

    func test_device_code_valid_for_ten_minutes() async {
        // Case: Add my device code requested.
        // Expected: the mock code K7Q2-M9XD, valid until 10 minutes from now (±2 s).
        let dev = DevicesModel(core: mac(group: true), toasts: ToastCenter())
        let before = Date()
        await dev.makeDeviceCode()
        XCTAssertEqual(dev.deviceCode, "K7Q2-M9XD")
        let left = dev.deviceCodeExpires!.timeIntervalSince(before)
        XCTAssertEqual(left, 600, accuracy: 2)
    }

    // MARK: Leaving and removing

    func test_leave_stops_syncing_keeps_favorites_and_drops_from_the_other_list() async throws {
        // Case: a Mac linked with an iPhone (showing a code) clicks Stop syncing.
        // Expected: no group, the code is gone, toast "This Mac stopped syncing. Its favorites stay here.",
        // the 8 sample favorites stay; the iPhone no longer lists the Mac; a note made afterwards never reaches it.
        let core = mac(group: true)
        let phone = MockCore(deviceName: "iPhone", kind: .iphone)
        phone.syncDelay = .milliseconds(20)
        MockCore.link(core, phone)
        let dev = DevicesModel(core: core, toasts: ToastCenter())
        let phoneDev = DevicesModel(core: phone, toasts: ToastCenter())
        await dev.refresh(); await phoneDev.refresh()
        XCTAssertEqual(phoneDev.others.map(\.name), ["Studio Mac"])
        await dev.makeInvite(myDevice: true)
        await dev.leaveGroup()
        XCTAssertFalse(dev.group.hasGroup)
        XCTAssertFalse(dev.group.removedFromGroup)
        XCTAssertNil(dev.invite)
        XCTAssertEqual(dev.toasts.current?.message, "This Mac stopped syncing. Its favorites stay here.")
        let count = try await core.favorites(FavoriteQuery()).count
        XCTAssertEqual(count, 8)
        await phoneDev.refresh()
        XCTAssertEqual(phoneDev.others.map(\.name), [])
        let id = try await core.createText(title: "After leaving", body: "stays here", kind: .text, collectionId: nil)
        await settle(150)
        let onPhone = try? await phone.favorite(id: id)
        XCTAssertNil(onPhone)
        withExtendedLifetime(phone) {}
    }

    func test_leave_without_group_says_set_up_first() async {
        // Case: Stop syncing on a Mac without a group.
        // Expected: toast "Set up your sync group first."; still no group.
        let dev = DevicesModel(core: mac(), toasts: ToastCenter())
        await dev.leaveGroup()
        XCTAssertEqual(dev.toasts.current?.message, text(.noGroup))
        XCTAssertFalse(dev.group.hasGroup)
    }

    func test_remove_person_error_shows_and_clears_confirmation() async {
        // Case: Remove person… confirmed for a person the core does not know.
        // Expected: confirmation cleared, error toast "This item no longer exists."
        let dev = DevicesModel(core: mac(group: true), toasts: ToastCenter())
        dev.personToRemove = PersonGroup(id: "p-anna", name: "Anna", isMe: false, devices: [member("Anna's iPhone")])
        await dev.confirmRemovePerson()
        XCTAssertNil(dev.personToRemove)
        XCTAssertEqual(dev.toasts.current?.message, text(.notFound))
    }

    func test_confirm_remove_without_member_does_nothing() async {
        // Case: confirmRemove with no member picked.
        // Expected: no toast, group unchanged.
        let dev = DevicesModel(core: mac(group: true), toasts: ToastCenter())
        await dev.confirmRemove()
        XCTAssertNil(dev.toasts.current)
    }

    // MARK: Team names

    func test_person_name_rules() async {
        // Case: Your name in the team: blank, without a group, CJK/emoji, then 200 "é".
        // Expected: "Type your name."; "Set up your sync group first."; "王小明 🎉" saved and toasted;
        // the long name is cut by the core to 64 characters, and the toast shows the name the core kept.
        let none = DevicesModel(core: mac(), toasts: ToastCenter())
        let blank = await none.setPersonName("   \n")
        XCTAssertEqual(blank, "Type your name.")
        let noGroup = await none.setPersonName("Wen")
        XCTAssertEqual(noGroup, text(.noGroup))

        let dev = DevicesModel(core: mac(group: true), toasts: ToastCenter())
        let ok = await dev.setPersonName(" 王小明 🎉 ")
        XCTAssertNil(ok)
        XCTAssertEqual(dev.group.myPersonName, "王小明 🎉")
        XCTAssertEqual(dev.toasts.current?.message, "Teammates now see you as 王小明 🎉")
        let long = String(repeating: "é", count: 200)
        _ = await dev.setPersonName(long)
        XCTAssertEqual(dev.group.myPersonName, String(repeating: "é", count: 64))
        XCTAssertEqual(dev.toasts.current?.message, "Teammates now see you as \(String(repeating: "é", count: 64))")
    }

    func test_person_header_titles_and_remove_button() {
        // Case: person groups: me with and without a name, a named teammate, an unnamed teammate, a teammate
        // whose only device is this Mac.
        // Expected: "You (Wen)", "You", "Anna", "Teammate"; Remove person… only for teammates with another device.
        let me = PersonGroup(id: "p1", name: "Wen", isMe: true, devices: [member("Mac", .mac, this: true)])
        let meNoName = PersonGroup(id: "p1", name: nil, isMe: true, devices: [member("Mac", .mac, this: true)])
        let anna = PersonGroup(id: "p2", name: "Anna", isMe: false, devices: [member("Anna's iPhone")])
        let unnamed = PersonGroup(id: "p3", name: nil, isMe: false, devices: [member("iPad", .ipad)])
        let odd = PersonGroup(id: "p4", name: "Odd", isMe: false, devices: [member("Mac", .mac, this: true)])
        XCTAssertEqual(PersonHeader.title(me), "You (Wen)")
        XCTAssertEqual(PersonHeader.title(meNoName), "You")
        XCTAssertEqual(PersonHeader.title(anna), "Anna")
        XCTAssertEqual(PersonHeader.title(unnamed), "Teammate")
        XCTAssertEqual([me, anna, unnamed, odd].map(PersonHeader.canRemove), [false, true, true, false])
    }

    func test_team_list_groups_devices_by_person_me_first() {
        // Case: my Mac and iPhone (person p-wen) plus Anna's iPhone and Lin's Mac, in mixed order.
        // Expected: people = [me (Wen, 2 devices), then teammates by id: p-anna, p-lin]; "Team" lists the two others.
        let g = GroupState(hasGroup: true, members: [
            member("Lin's Mac", .mac, person: "p-lin", personName: "Lin"),
            member("Studio Mac", .mac, this: true, person: "p-wen", personName: "Wen"),
            member("Anna's iPhone", person: "p-anna", personName: "Anna"),
            member("Wen's iPhone", person: "p-wen"),
        ], passwordChangeRecommended: false, removedFromGroup: false, myPersonId: "p-wen", myPersonName: "Wen", isTeam: true)
        let people = g.people
        XCTAssertEqual(people.map(\.id), ["p-wen", "p-anna", "p-lin"])
        XCTAssertEqual(people.map { PersonHeader.title($0) }, ["You (Wen)", "Anna", "Lin"])
        XCTAssertEqual(people[0].devices.map(\.name), ["Studio Mac", "Wen's iPhone"])
        XCTAssertEqual(people.filter { !$0.isMe }.flatMap(\.devices).map(\.name), ["Anna's iPhone", "Lin's Mac"])
    }

    // MARK: Joining by code or password

    func test_join_with_code_messages_and_success() async {
        // Case: join by code: 7 characters, a wrong 8-character code, then the right code in lower case.
        // Expected: "Type the 8-character code the other device shows."; the wrong-code message; then nil,
        // toast "Joined. Your favorites are on their way.", in a group, startingNewGroup reset.
        let dev = DevicesModel(core: mac(), toasts: ToastCenter())
        let ep = PeerEndpoint(host: "10.0.0.2", port: 4000, name: "Mac", kind: .mac, shortCode: nil, groupTag: nil)
        dev.startingNewGroup = true
        let short = await dev.joinWithCode(ep, code: "K7Q2-M9X", name: nil)
        XCTAssertEqual(short, "Type the 8-character code the other device shows.")
        let wrong = await dev.joinWithCode(ep, code: "ZZZZ-ZZZZ", name: nil)
        XCTAssertEqual(wrong, text(.wrongDeviceCode))
        let ok = await dev.joinWithCode(ep, code: "k7q2-m9xd", name: "Lin")
        XCTAssertNil(ok)
        XCTAssertEqual(dev.toasts.current?.message, "Joined. Your favorites are on their way.")
        XCTAssertTrue(dev.group.hasGroup)
        XCTAssertFalse(dev.startingNewGroup)
        XCTAssertEqual(dev.group.myPersonName, "Lin")
    }

    func test_join_with_password_messages() async {
        // Case: join with the password: empty password, Add my device with a blank code, a wrong password, the right one.
        // Expected: "Type the group password."; the "Type the code your other device shows…" message;
        // the wrong-password message with 4 tries left; then nil and a group.
        let dev = DevicesModel(core: mac(), toasts: ToastCenter())
        let ep = PeerEndpoint(host: "10.0.0.2", port: 4000, name: "Mac", kind: .mac, shortCode: nil, groupTag: nil)
        let empty = await dev.join(ep, password: "", as: .newPerson(name: nil))
        XCTAssertEqual(empty, "Type the group password.")
        let blankCode = await dev.join(ep, password: "harbor-maple-71", as: .myDevice(code: "  "))
        XCTAssertEqual(blankCode, "Type the code your other device shows under Devices › Add my device.")
        let wrong = await dev.join(ep, password: "not-the-password", as: .newPerson(name: nil))
        XCTAssertEqual(wrong, text(.wrongPassword(attemptsLeft: 4)))
        let ok = await dev.join(ep, password: "harbor-maple-71", as: .newPerson(name: "Lin"))
        XCTAssertNil(ok)
        XCTAssertTrue(dev.group.hasGroup)
    }

    func test_join_and_connect_by_typed_address() async {
        // Case: typed addresses: "192.168.1.20" (no port) for join and connect, then a valid one for connect.
        // Expected: the address-format message twice; then nil and toast "Connecting to 192.168.1.20…".
        let dev = DevicesModel(core: mac(), toasts: ToastCenter())
        let format = "Type the address as shown on the other device, like 192.168.1.20:52011."
        let bad = await dev.join(address: "192.168.1.20", password: "harbor-maple-71", as: .newPerson(name: nil))
        XCTAssertEqual(bad, format)
        let badConnect = await dev.connect(address: "192.168.1.20")
        XCTAssertEqual(badConnect, format)
        let ok = await dev.connect(address: "192.168.1.20:52011")
        XCTAssertNil(ok)
        XCTAssertEqual(dev.toasts.current?.message, "Connecting to 192.168.1.20…")
    }

    func test_create_group_rules() async {
        // Case: create with a 9-character password, then a good one with a blank person name.
        // Expected: "Use at least 10 characters"; then nil, toast "Sync group created. Add your iPhone next.", no person name.
        let dev = DevicesModel(core: mac(), toasts: ToastCenter())
        dev.startingNewGroup = true
        let short = await dev.createGroup(password: "123456789")
        XCTAssertEqual(short, "Use at least 10 characters")
        let ok = await dev.createGroup(password: "sunny-kite-48", personName: "  ")
        XCTAssertNil(ok)
        XCTAssertEqual(dev.toasts.current?.message, "Sync group created. Add your iPhone next.")
        XCTAssertFalse(dev.startingNewGroup)
        XCTAssertTrue(dev.group.hasGroup)
        XCTAssertNil(dev.group.myPersonName)
    }

    func test_reveal_password_of_group_made_by_invite_explains_why_not() async {
        // Case: the Mac's group was made by a nearby invite (no typed password); Show is clicked.
        // Expected: nothing revealed and the toast explains the password wasn't typed here.
        let env = startedEnv(mac())
        await env.devices.invite(iphone)
        await waitUntil("joined") { env.devices.group.hasGroup }
        await env.devices.toggleReveal()
        XCTAssertNil(env.devices.revealedPassword)
        XCTAssertEqual(env.toasts.current?.message,
                       "The password wasn't typed on this Mac, so it can't be shown. You can set a new one.")
    }

    // MARK: Gating (subscription)

    func test_unpaid_mac_cannot_invite_join_or_show_codes_but_can_decline() async throws {
        // Case: allowsPaidFeatures false (requirePaid returns false) on every Devices action.
        // Expected: invite → no sheet; makeInvite → no code; joins → "Syncing needs a FaveShare subscription.";
        // accepting → the same message and the invitation stays in the core; declining still works.
        let core = mac()
        let env = startedEnv(core)
        let dev = env.devices
        var asked = 0
        dev.requirePaid = { asked += 1; return false }
        await dev.invite(iphone)
        XCTAssertNil(dev.outgoing)
        await dev.makeInvite(myDevice: true)
        XCTAssertNil(dev.invite)
        let ep = PeerEndpoint(host: "10.0.0.2", port: 4000, name: "Mac", kind: .mac, shortCode: nil, groupTag: nil)
        let paid = "Syncing needs a FaveShare subscription."
        let j1 = await dev.joinWithCode(ep, code: MockCore.demoDeviceCode, name: nil)
        let j2 = await dev.join(ep, password: "harbor-maple-71", as: .newPerson(name: nil))
        let j3 = await dev.join(address: "10.0.0.2:4000", password: "harbor-maple-71", as: .newPerson(name: nil))
        XCTAssertEqual([j1, j2, j3], [paid, paid, paid])
        let inv = try await incoming(env, core, mine: false)
        let a = await dev.answerInvite(inv, accept: true, name: "Lin")
        XCTAssertEqual(a, paid)
        let stillPending = await core.pendingInvite()
        XCTAssertEqual(stillPending?.id, inv.id)
        XCTAssertFalse(dev.group.hasGroup)
        let d = await dev.answerInvite(inv, accept: false, name: "")
        XCTAssertNil(d)
        let gone = await core.pendingInvite()
        XCTAssertNil(gone)
        XCTAssertEqual(asked, 6)
    }
}
