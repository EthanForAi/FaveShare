import XCTest
@testable import LocalPocketKit

final class MockCoreTests: XCTestCase {
    // Case: a seeded Mac MockCore; list all favorites and search "红烧".
    // Expected: 8 favorites, the first one pinned; the search returns 1 hit.
    func testSeededLibraryAndSearch() async throws {
        let mac = MockCore(deviceName: "MacBook", kind: .mac)
        let all = try await mac.favorites(FavoriteQuery())
        XCTAssertEqual(all.count, 8)
        XCTAssertTrue(all.first!.pinned)
        let hits = try await mac.favorites(FavoriteQuery(text: "红烧"))
        XCTAssertEqual(hits.count, 1)
    }

    // Case: linked Mac and phone; phone offline creates "Trial", waits 200 ms, then goes online and waits 300 ms.
    // Expected: the Mac has no match while the phone is offline, then the Mac's first match has the phone's id.
    func testLinkedSyncAndOffline() async throws {
        let mac = MockCore(deviceName: "MacBook", kind: .mac)
        let phone = MockCore(deviceName: "iPhone", kind: .iphone)
        mac.syncDelay = .milliseconds(50); phone.syncDelay = .milliseconds(50)
        MockCore.link(mac, phone)
        await phone.setNetworkAllowed(false)
        let id = try await phone.createText(title: "Trial", body: "Trial class is free.", kind: .text, collectionId: nil)
        try await Task.sleep(for: .milliseconds(200))
        var onMac = try await mac.favorites(FavoriteQuery(text: "Trial class"))
        XCTAssertTrue(onMac.isEmpty)
        await phone.setNetworkAllowed(true)
        try await Task.sleep(for: .milliseconds(300))
        onMac = try await mac.favorites(FavoriteQuery(text: "Trial class"))
        XCTAssertEqual(onMac.first?.id, id)
    }

    /// APP-03: the simulated nearby invite (demo mode, screenshots).
    // Case: Mac with no group invites a simulated nearby device, then an unknown id; a phone gets a simulated
    // invite and answers with a wrong id, then the right one with name "Anna".
    // Expected: 2 nearby devices; invite numberText "47"; inviteAnswered .joined and Mac hasGroup; unknown
    // id throws; wrong id throws; phone hasGroup with myPersonName "Anna" and no pending invite left.
    func testSimulatedInvites() async throws {
        let mac = MockCore(deviceName: "Wen's Mac", kind: .mac, seed: false, hasGroup: false)
        mac.demoInviteDelay = .milliseconds(50)
        let near = await mac.nearbyDevices()
        XCTAssertEqual(near.count, 2)
        let out = try await mac.invite(nearbyId: near[0].id, mine: false)
        XCTAssertEqual(out.numberText, "47")
        let stream = mac.events()
        var answered: InviteOutcome?
        for await e in stream {
            if case .inviteAnswered(let id, let o, _) = e, id == out.id { answered = o; break }
        }
        XCTAssertEqual(answered, .joined)
        let g = try await mac.groupState()
        XCTAssertTrue(g.hasGroup)
        do { _ = try await mac.invite(nearbyId: "nobody", mine: true); XCTFail("unknown device invited") } catch {}

        let phone = MockCore(deviceName: "Anna's iPhone", kind: .iphone, seed: false, hasGroup: false)
        phone.simulateIncomingInvite()
        let maybe = await phone.pendingInvite()
        let inv = try XCTUnwrap(maybe)
        do { try await phone.answerInvite(id: inv.id + 1, accept: true, name: nil); XCTFail("wrong id accepted") } catch {}
        try await phone.answerInvite(id: inv.id, accept: true, name: "Anna")
        let pg = try await phone.groupState()
        XCTAssertTrue(pg.hasGroup)
        XCTAssertEqual(pg.myPersonName, "Anna")
        let none = await phone.pendingInvite()
        XCTAssertNil(none)
    }

    // Case: defaultTitle on spaced, long and very long text; createText with a nil title and a multi-line body.
    // Expected: "Studio is open Saturday", "Studio is open Saturday from 10am to 4pm…", "The quarterly report
    // for the northern…"; created title "First line of a long note that keeps…"; ensureLocal gives .none.
    func testDefaultTitleMatchesTheCore() async throws {
        XCTAssertEqual(MockCore.defaultTitle("Studio is open   Saturday"), "Studio is open Saturday")
        XCTAssertEqual(MockCore.defaultTitle("Studio is open Saturday from 10am to 4pm, closed on Sunday and holidays."),
                       "Studio is open Saturday from 10am to 4pm…")
        XCTAssertEqual(MockCore.defaultTitle("The quarterly report for the northern region is attached here"),
                       "The quarterly report for the northern…")
        let core = MockCore(deviceName: "Mac", kind: .mac)
        let id = try await core.createText(title: nil, body: "\n  First line of a long note that keeps going and going\nsecond", kind: .text, collectionId: nil)
        let t = try await core.favorite(id: id).summary.title
        XCTAssertEqual(t, "First line of a long note that keeps…")
        let state = try await core.ensureLocal(favoriteId: id)
        XCTAssertEqual(state, AssetLocalState.none)
    }
}
