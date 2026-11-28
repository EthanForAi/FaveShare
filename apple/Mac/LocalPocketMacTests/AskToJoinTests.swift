import XCTest
import LocalPocketKit
@testable import LocalPocketMac

/// "Ask to join" on the Mac (MockCore): asking a nearby member, waiting with the number, every
/// answer, withdrawing; answering a request here; and removing only whole teammates.
@MainActor
final class AskToJoinTests: XCTestCase {
    private let teamMac = NearbyDevice(id: "demo-mac", model: "MacBook Air", kind: .mac, shortCode: "0937", inOtherGroup: true, canAskToJoin: true)
    private let iphone = NearbyDevice(id: "demo-iphone", model: "iPhone 17", kind: .iphone, shortCode: "4821", inOtherGroup: false)

    private func mac(group: Bool = false, outcome: InviteOutcome = .joined) -> MockCore {
        let core = MockCore(deviceName: "Studio Mac", kind: .mac, hasGroup: group)
        core.syncDelay = .milliseconds(20)
        core.demoJoinOutcome = outcome
        core.demoJoinDelay = .milliseconds(40)
        return core
    }

    // MARK: Asking

    func test_joinable_lists_only_devices_that_take_requests() async {
        // Case: the demo network has "iPhone 17" (no group) and "MacBook Air" (in a shared group).
        // Expected: both are invitable; only the MacBook Air is joinable.
        let dev = DevicesModel(core: mac(), toasts: ToastCenter())
        await dev.reloadNearby()
        XCTAssertEqual(dev.invitable.map(\.id), ["demo-iphone", "demo-mac"])
        XCTAssertEqual(dev.joinable.map(\.id), ["demo-mac"])
    }

    func test_ask_to_join_from_welcome_waits_with_number_then_joins_as_new_person() async throws {
        // Case: a Mac with no group asks the MacBook Air to join, typing " Lin "; someone there accepts.
        // Expected: the waiting sheet shows number 58 for "MacBook Air"; then outcome joined with
        // "You joined the shared group on MacBook Air"; the Mac is in a shared group, named "Lin",
        // the start screen is gone and the MacBook Air left the nearby list.
        let env = startedEnv(mac())
        let dev = env.devices
        await dev.reloadNearby()
        dev.startingNewGroup = true
        await dev.askToJoin(teamMac, name: " Lin ")
        let waiting = try XCTUnwrap(dev.outgoingJoin)
        XCTAssertEqual(waiting.request.numberText, "58")
        XCTAssertEqual(waiting.model, "MacBook Air")
        XCTAssertNil(waiting.outcome)
        await waitUntil("answer") { dev.outgoingJoin?.outcome != nil }
        XCTAssertEqual(dev.outgoingJoin?.outcome, .joined)
        XCTAssertEqual(dev.joinOutcomeText(.joined, model: "MacBook Air"), "You joined the shared group on MacBook Air")
        await waitUntil("in the shared group") { dev.group.hasGroup && dev.group.inShared && !dev.invitable.contains { $0.id == "demo-mac" } }
        XCTAssertEqual(dev.group.myPersonName, "Lin")
        XCTAssertFalse(dev.showsStartScreen)
    }

    func test_ask_without_typed_name_uses_my_team_name() async {
        // Case: a Mac in its own group, already named "Wen", asks from Devices (no name typed).
        // Expected: joined; the name it joins with stays "Wen".
        let core = mac(group: true)
        let env = startedEnv(core)
        _ = await env.devices.setPersonName("Wen")
        await env.devices.askToJoin(teamMac)
        await waitUntil("joined") { env.devices.group.inShared }
        XCTAssertEqual(env.devices.group.myPersonName, "Wen")
    }

    func test_declined_and_busy_requests_change_nothing() async {
        // Case: two Macs without a group ask; one is declined, the other gets busy.
        // Expected: "MacBook Air said no this time" / "MacBook Air is answering someone else. Try again in a moment.";
        // neither Mac has a group and the MacBook Air stays listed.
        for (outcome, expected) in [(InviteOutcome.declined, "MacBook Air said no this time"),
                                    (.busy, "MacBook Air is answering someone else. Try again in a moment.")] {
            let env = startedEnv(mac(outcome: outcome))
            let dev = env.devices
            await dev.reloadNearby()
            await dev.askToJoin(teamMac)
            await waitUntil("answer") { dev.outgoingJoin?.outcome != nil }
            XCTAssertEqual(dev.outgoingJoin?.outcome, outcome)
            XCTAssertEqual(dev.joinOutcomeText(outcome, model: "MacBook Air"), expected)
            await settle()
            XCTAssertFalse(dev.group.hasGroup)
            XCTAssertTrue(dev.joinable.contains { $0.id == "demo-mac" })
        }
    }

    func test_outcome_texts_for_every_outcome() {
        // Case: every InviteOutcome for a request to "Pad".
        // Expected: the exact sentence in each row.
        let dev = DevicesModel(core: mac(), toasts: ToastCenter())
        let rows: [(InviteOutcome, String)] = [
            (.joined, "You joined the shared group on Pad"),
            (.declined, "Pad said no this time"),
            (.busy, "Pad is answering someone else. Try again in a moment."),
            (.alreadyMember, "You're already in this group"),
            (.noAnswer, "No answer from Pad. Make sure FaveShare is open on it, then try again."),
            (.failed, "Couldn't join through Pad. Try again."),
        ]
        for (o, expected) in rows { XCTAssertEqual(dev.joinOutcomeText(o, model: "Pad"), expected, "\(o)") }
    }

    func test_cancel_before_answer_withdraws_and_nothing_follows() async {
        // Case: the Mac asks, then clicks Cancel request before anyone answers.
        // Expected: the sheet closes, no answer arrives later, no group is made.
        let env = startedEnv(mac())
        let dev = env.devices
        await dev.askToJoin(teamMac)
        XCTAssertNotNil(dev.outgoingJoin)
        await dev.cancelOutgoingJoin()
        XCTAssertNil(dev.outgoingJoin)
        await settle(250)
        XCTAssertNil(dev.outgoingJoin)
        XCTAssertFalse(dev.group.hasGroup)
    }

    func test_cancel_after_the_sheet_cleared_its_binding_still_withdraws() async {
        // Case: as in the app, closing the sheet clears `outgoingJoin` before the Cancel request button's
        // Task runs; the button passes the request it showed.
        // Expected: the request is still withdrawn: no answer arrives, no group is made, and Ask to join is
        // still offered for that device.
        let env = startedEnv(mac())
        let dev = env.devices
        await dev.askToJoin(teamMac)
        let shown = dev.outgoingJoin
        dev.outgoingJoin = nil
        await dev.cancelOutgoingJoin(shown)
        await settle(250)
        XCTAssertNil(dev.outgoingJoin)
        XCTAssertFalse(dev.group.hasGroup)
        await dev.reloadNearby()
        XCTAssertTrue(dev.joinable.contains { $0.id == "demo-mac" })
    }

    func test_answer_for_another_request_is_ignored() {
        // Case: a joinRequestAnswered event for an id other than the request on screen, then for it.
        // Expected: the first leaves the sheet waiting; the second sets the outcome.
        let env = startedEnv(mac())
        env.devices.outgoingJoin = .init(request: OutgoingJoinRequest(id: 7, number: 12), model: "MacBook Air")
        env.handle(.joinRequestAnswered(id: 8, outcome: .joined))
        XCTAssertNil(env.devices.outgoingJoin?.outcome)
        env.handle(.joinRequestAnswered(id: 7, outcome: .noAnswer))
        XCTAssertEqual(env.devices.outgoingJoin?.outcome, .noAnswer)
    }

    func test_asking_a_device_without_a_group_or_off_network_is_refused() async {
        // Case: ask the iPhone (in no group), then ask while the Mac is off the network.
        // Expected: "This item no longer exists." then the network message; no sheet either time.
        let core = mac()
        let env = startedEnv(core)
        await env.devices.askToJoin(iphone)
        XCTAssertNil(env.devices.outgoingJoin)
        XCTAssertEqual(env.toasts.current?.message, text(.notFound))
        await core.setNetworkAllowed(false)
        await env.devices.askToJoin(teamMac)
        XCTAssertNil(env.devices.outgoingJoin)
        XCTAssertEqual(env.toasts.current?.message, text(.networkNotAllowed))
    }

    // MARK: Answering a request here

    func test_accept_request_admits_new_person() async throws {
        // Case: this Mac (in a group) gets "Anna wants to join your shared group" and clicks Accept.
        // Expected: the prompt shows Anna, number 58; after Accept it closes, the toast says
        // "Anna joined your shared group" and the group is now shared.
        let core = mac(group: true)
        let env = startedEnv(core)
        core.simulateIncomingJoinRequest(from: "Anna", kind: .iphone)
        await waitUntil("prompt") { env.devices.incomingJoin != nil }
        let req = try XCTUnwrap(env.devices.incomingJoin)
        XCTAssertEqual(req.fromName, "Anna")
        XCTAssertEqual(req.numberText, "58")
        await env.devices.answerJoinRequest(req, accept: true)
        XCTAssertNil(env.devices.incomingJoin)
        XCTAssertEqual(env.toasts.current?.message, "Anna joined your shared group")
        XCTAssertTrue(env.devices.group.inShared)
        let left = await core.pendingJoinRequest()
        XCTAssertNil(left)
    }

    func test_decline_request_changes_nothing() async throws {
        // Case: a request arrives and the user clicks Decline.
        // Expected: the prompt closes, no toast, the group stays not shared.
        let core = mac(group: true)
        let env = startedEnv(core)
        core.simulateIncomingJoinRequest()
        await waitUntil("prompt") { env.devices.incomingJoin != nil }
        await env.devices.answerJoinRequest(try XCTUnwrap(env.devices.incomingJoin), accept: false)
        XCTAssertNil(env.devices.incomingJoin)
        XCTAssertNil(env.toasts.current)
        XCTAssertFalse(env.devices.group.inShared)
    }

    func test_withdrawn_request_closes_prompt_and_late_answer_says_not_found() async throws {
        // Case: a request shows, the asking side withdraws it, then a late Accept is sent for it.
        // Expected: the prompt closes on joinRequestClosed; the late answer shows "This item no longer exists."
        let core = mac(group: true)
        let env = startedEnv(core)
        core.simulateIncomingJoinRequest()
        await waitUntil("prompt") { env.devices.incomingJoin != nil }
        let req = try XCTUnwrap(env.devices.incomingJoin)
        core.simulateJoinRequestClosed()
        await waitUntil("closed") { env.devices.incomingJoin == nil }
        await env.devices.answerJoinRequest(req, accept: true)
        XCTAssertEqual(env.toasts.current?.message, text(.notFound))
        XCTAssertFalse(env.devices.group.inShared)
    }

    func test_closed_event_for_another_request_keeps_prompt() async {
        // Case: joinRequestClosed for a different id while a request is on screen.
        // Expected: the prompt stays.
        let env = startedEnv(mac(group: true))
        env.devices.incomingJoin = IncomingJoinRequest(id: 3, fromName: "Anna", fromKind: .iphone, number: 5)
        env.handle(.joinRequestClosed(id: 4))
        XCTAssertEqual(env.devices.incomingJoin?.id, 3)
        XCTAssertEqual(env.devices.incomingJoin?.numberText, "05")
        env.handle(.joinRequestClosed(id: 3))
        XCTAssertNil(env.devices.incomingJoin)
    }

    // MARK: Removing teammates

    func test_teammate_device_cannot_be_removed_on_its_own() async {
        // Case: memberToRemove is set to Anna's iPhone (another person) and confirmed; then to my own iPhone.
        // Expected: isMine is false for Anna's device and true for mine and for a device without a person id;
        // the teammate removal does nothing (no core call, no toast).
        let me = member("Studio Mac", .mac, this: true, person: "p-wen")
        let mine = member("Wen's iPhone", person: "p-wen")
        let anna = member("Anna's iPhone", person: "p-anna", personName: "Anna")
        let legacy = member("Old iPad", .ipad)
        let g = GroupState(hasGroup: true, members: [me, mine, anna, legacy], passwordChangeRecommended: false, removedFromGroup: false,
                           myPersonId: "p-wen", isTeam: true, inShared: true)
        XCTAssertEqual([me, mine, anna, legacy].map { DevicesModel.isMine($0, in: g) }, [true, true, false, true])

        let dev = DevicesModel(core: mac(group: true), toasts: ToastCenter())
        await dev.refresh()
        dev.memberToRemove = anna
        await dev.confirmRemove()
        XCTAssertNil(dev.memberToRemove)
        XCTAssertNil(dev.toasts.current)
    }

    func test_my_own_device_can_still_be_removed() async throws {
        // Case: a Mac linked with its iPhone (same person) removes the iPhone.
        // Expected: toast "iPhone removed from your sync group" and the iPhone leaves the list.
        let core = mac(group: true)
        let phone = MockCore(deviceName: "iPhone", kind: .iphone)
        MockCore.link(core, phone)
        let dev = DevicesModel(core: core, toasts: ToastCenter())
        await dev.refresh()
        dev.memberToRemove = try XCTUnwrap(dev.others.first)
        await dev.confirmRemove()
        XCTAssertEqual(dev.toasts.current?.message, "iPhone removed from your sync group")
        XCTAssertTrue(dev.others.isEmpty)
        withExtendedLifetime(phone) {}
    }
}
