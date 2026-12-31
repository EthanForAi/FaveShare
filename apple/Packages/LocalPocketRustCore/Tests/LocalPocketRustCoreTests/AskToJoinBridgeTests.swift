import XCTest
import LocalPocketKit
import LocalPocketCoreFFI
@testable import LocalPocketRustCore

/// "Ask to join" (1.2) between real `RustCore`s on loopback: discovery (`j=1` → `canAskToJoin`),
/// the request, its events and answers, and the whole-person removal rule.
final class AskToJoinBridgeTests: RustCoreTestCase {
    struct Device {
        let core: RustCore
        let events: EventRecorder
    }

    func device(_ name: String, kind: DeviceKind = .mac, model: String? = nil) async throws -> Device {
        let core = try makeCore(name, kind: kind, modelName: model)
        await core.setNetworkAllowed(true)
        if kind == .iphone || kind == .ipad { await core.setForeground(true) }
        return Device(core: core, events: EventRecorder(core))
    }

    /// What Bonjour would report for `core` right now, parsed as the apps parse TXT records.
    func endpoint(_ core: RustCore) async throws -> PeerEndpoint {
        await eventually("\(core.deviceName) advertises") { await core.discoveryInfo() != nil }
        let i = try unwrap(await core.discoveryInfo(), "\(core.deviceName) advertises")
        return PeerEndpoint(host: "127.0.0.1", port: i.port, name: i.txt["n"] ?? "", kind: DeviceKind(rawValue: i.txt["k"] ?? "") ?? .other,
                            shortCode: i.txt["c"], groupTag: i.txt["g"], instanceName: i.instanceName, acceptsInvites: i.txt["i"] == "1",
                            sharedTag: i.txt["s"], acceptsJoinRequests: i.txt["j"] == "1")
    }

    func browse(_ all: [Device]) async throws {
        var eps: [String: PeerEndpoint] = [:]
        for d in all { eps[d.core.deviceId] = try await endpoint(d.core) }
        for d in all { await d.core.peersChanged(all.filter { $0.core !== d.core }.compactMap { eps[$0.core.deviceId] }) }
    }

    func answer(_ d: Device, _ id: UInt64, file: StaticString = #filePath, line: UInt = #line) async -> InviteOutcome? {
        let e = await d.events.wait("answer \(id) on \(d.core.deviceName)", timeout: 15, file: file, line: line) {
            if case .joinRequestAnswered(let i, _) = $0 { return i == id }
            return false
        }
        if case .joinRequestAnswered(_, let o)? = e { return o }
        return nil
    }

    func testAskToJoinAcceptMakesANewPersonInTheMembersSharedGroup() async throws {
        // Case: Wen's Mac (My devices, person "Wen", no shared group) and Anna's iPhone (model
        // "iPhone 17", no group) see each other; the iPhone asks with the name "Anna"; the Mac accepts.
        // Expected: the iPhone lists the Mac with canAskToJoin; the Mac gets .joinRequestReceived
        // {fromName "Anna", kind iPhone, the iPhone's number} and pendingJoinRequest is the same; the
        // iPhone gets .joinRequestAnswered(.joined), the Mac .joinRequestClosed; afterwards both are in
        // one shared group (inShared, isTeam), different persons, the Mac lists "Anna's iPhone" under
        // person "Anna", and neither lists the other as nearby any more.
        let mac = try await device("Wen's Mac")
        let phone = try await device("Anna's iPhone", kind: .iphone, model: "iPhone 17")
        try await mac.core.createGroup(password: "correct horse battery", personName: "Wen")
        try await browse([mac, phone])
        let target = try unwrap(try await endpoint(mac.core).instanceName)
        let listed = await phone.core.nearbyDevices()
        XCTAssertEqual(listed.map(\.id), [target])
        XCTAssertTrue(listed[0].canAskToJoin)
        XCTAssertTrue(listed[0].inOtherGroup)

        let out = try await phone.core.askToJoin(nearbyId: target, name: "Anna")
        XCTAssertEqual(out.numberText.count, 2)
        let seen = await mac.events.wait("request on the Mac") {
            if case .joinRequestReceived = $0 { return true }
            return false
        }
        guard case .joinRequestReceived(let shown)? = seen else { throw Unwrapped(description: "no request") }
        XCTAssertEqual(shown.fromName, "Anna")
        XCTAssertEqual(shown.fromKind, .iphone)
        XCTAssertEqual(shown.number, out.number)
        let pending = await mac.core.pendingJoinRequest()
        XCTAssertEqual(pending, shown)
        try await mac.core.answerJoinRequest(id: shown.id, accept: true)
        let outcome = await answer(phone, out.id)
        XCTAssertEqual(outcome, .joined)
        await mac.events.wait("closed on the Mac") { $0 == .joinRequestClosed(id: shown.id) }

        // The iPhone signs its name right after joining; the Mac has it once their session brought it.
        await eventually("the name reaches the Mac", timeout: 15) {
            try await mac.core.groupState().members.first { $0.id == phone.core.deviceId }?.personName != nil
        }
        let gm = try await mac.core.groupState(), gp = try await phone.core.groupState()
        XCTAssertTrue(gm.inShared && gp.inShared && gm.isTeam && gp.isTeam)
        XCTAssertNotEqual(gm.myPersonId, gp.myPersonId)
        XCTAssertEqual(gp.myPersonName, "Anna")
        let anna = try unwrap(gm.members.first { $0.id == phone.core.deviceId })
        XCTAssertEqual(anna.name, "Anna's iPhone")
        XCTAssertEqual(anna.personName, "Anna")
        try await browse([mac, phone])
        let after = await phone.core.nearbyDevices()
        XCTAssertTrue(after.isEmpty, "\(after)")
    }

    func testDeclineCancelAndTheWholePersonRemovalRule() async throws {
        // Case: the Mac (My devices) is asked by the iPhone (no typed name) and declines; a MacBook asks,
        // withdraws its request, asks again and is accepted; the Mac then tries to remove the MacBook's
        // device alone, then removes its person.
        // Expected: the first prompt shows the iPhone's model "iPhone 17" (never "Anna's iPhone") and
        // the iPhone gets .declined; the withdrawn request closes on the Mac (.joinRequestClosed) and
        // answering it throws .notFound; the second MacBook request ends .joined; removeMember of the
        // MacBook throws (.invalid: a teammate goes as a whole person) and leaves it in the group;
        // removePerson takes it out (the MacBook is no longer in the shared group).
        let mac = try await device("Wen's Mac")
        let phone = try await device("Anna's iPhone", kind: .iphone, model: "iPhone 17")
        let book = try await device("Kim's MacBook")
        try await mac.core.createGroup(password: "correct horse battery", personName: nil)
        try await browse([mac, phone, book])
        let target = try unwrap(try await endpoint(mac.core).instanceName)

        let first = try await phone.core.askToJoin(nearbyId: target, name: nil)
        let p1 = await mac.events.wait("first request") {
            if case .joinRequestReceived = $0 { return true }
            return false
        }
        guard case .joinRequestReceived(let r1)? = p1 else { throw Unwrapped(description: "no request") }
        XCTAssertEqual(r1.fromName, "iPhone 17")
        try await mac.core.answerJoinRequest(id: r1.id, accept: false)
        let declined = await answer(phone, first.id)
        XCTAssertEqual(declined, .declined)

        let withdrawn = try await book.core.askToJoin(nearbyId: target, name: "Kim")
        await eventually("second request shown") { await mac.core.pendingJoinRequest().map { $0.id != r1.id } ?? false }
        let r2 = try unwrap(await mac.core.pendingJoinRequest())
        await book.core.cancelJoinRequest(id: withdrawn.id)
        await mac.events.wait("withdrawn") { $0 == .joinRequestClosed(id: r2.id) }
        let late = await caught { try await mac.core.answerJoinRequest(id: r2.id, accept: true) }
        XCTAssertEqual(late, .notFound)

        let again = try await book.core.askToJoin(nearbyId: target, name: "Kim")
        await eventually("third request shown") { await mac.core.pendingJoinRequest().map { $0.id != r2.id } ?? false }
        let r3 = try unwrap(await mac.core.pendingJoinRequest())
        try await mac.core.answerJoinRequest(id: r3.id, accept: true)
        let joined = await answer(book, again.id)
        XCTAssertEqual(joined, .joined)

        let refused = await caught { try await mac.core.removeMember(deviceId: book.core.deviceId) }
        XCTAssertNotNil(refused)
        if case .invalid? = refused {} else { XCTFail("removeMember of a teammate: \(String(describing: refused))") }
        let stillThere = try await mac.core.groupState().members.contains { $0.id == book.core.deviceId && !$0.isThisDevice }
        XCTAssertTrue(stillThere)
        let kim = try unwrap(try await book.core.groupState().myPersonId)
        try await mac.core.removePerson(personId: kim)
        await eventually("the MacBook is out", timeout: 10) { !(try await book.core.groupState().inShared) }
    }
}
