import XCTest
import LocalPocketKit
import LocalPocketCoreFFI
@testable import LocalPocketRustCore

/// Two `RustCore`s in temp dirs syncing over loopback TCP (real PAKE join, Noise sessions,
/// chunked file transfer). Test mode only shortens timings and uses the fast test KDF.
final class LoopbackTests: RustCoreTestCase {
    let password = "correct horse battery"

    /// Starts A with a group and joins B to it (wrong password first).
    private func pair() async throws -> (RustCore, RustCore, EventRecorder, EventRecorder) {
        let a = try makeCore("Studio Mac")
        let b = try makeCore("MacBook Air")
        let ea = EventRecorder(a), eb = EventRecorder(b)

        try await a.createGroup(password: password)
        await a.setNetworkAllowed(true)
        let info = try unwrap(await a.discoveryInfo(), "A advertises once in a group")
        XCTAssertEqual(info.serviceType, "_localpocket._tcp")
        XCTAssertEqual(Set(info.txt.keys), ["v", "k", "n", "c", "i", "j", "g"])
        XCTAssertEqual(info.txt["i"], "1", "accepts nearby invites")
        XCTAssertEqual(info.txt["j"], "1", "in a group: takes Ask to join requests (1.2)")
        XCTAssertEqual(info.txt["k"], "mac")
        XCTAssertEqual(info.txt["n"], "Mac", "generic name, never the device name")
        let ep = PeerEndpoint(host: "127.0.0.1", port: info.port, name: "Mac", kind: .mac, shortCode: info.txt["c"],
                              groupTag: info.txt["g"], instanceName: info.instanceName)

        // TC31: wrong password fails and says how many tries are left.
        do {
            try await b.join(endpoint: ep, password: "not the password", as: .newPerson(name: nil))
            XCTFail("wrong password joined")
        } catch let e as CoreError {
            XCTAssertEqual(e, .wrongPassword(attemptsLeft: 4))
        }
        // A wrong "Add my device" code is refused; the code A shows makes B another of A's devices.
        do {
            try await b.join(endpoint: ep, password: password, as: .myDevice(code: "ZZZZ-ZZZZ"))
            XCTFail("a made-up device code joined")
        } catch let e as CoreError {
            XCTAssertEqual(e, .wrongDeviceCode)
        }
        try await b.join(endpoint: ep, password: password, as: .myDevice(code: try await a.newDeviceCode()))
        let g = try await b.groupState()
        XCTAssertFalse(g.isTeam, "one person with two devices")
        XCTAssertTrue(g.hasGroup)
        XCTAssertEqual(Set(g.members.map(\.name)), ["Studio Mac", "MacBook Air"])
        await eventually("A sees B online") { try await a.groupState().members.contains { !$0.isThisDevice && $0.online } }
        // Member lines carry a code (localized by the apps), not only English text.
        let me = try await a.groupState().members.first { $0.isThisDevice }
        XCTAssertEqual(me?.statusCode, .thisDevice)
        await eventually("B's line on A has a code") {
            let other = try await a.groupState().members.first { !$0.isThisDevice }
            return other?.statusCode == .upToDate || other?.statusCode == .connected
        }
        return (a, b, ea, eb)
    }

    /// APP-02: a nearby invite through `RustCore`: A (no group) invites B (no group), B gets the
    /// invitation with the same number and accepts; both end in one group, B a new person.
    // Case: two real cores without a group on loopback; A sees B's advertisement, invites it (not as
    // its own device), B accepts as "Anna"; then B answers the same invitation again.
    // Expected: B's TXT has i="1" and no g; A lists B nearby with B's short code, not in another group;
    // the number is 0...99 and B gets inviteReceived with it from "Wen's Mac"; A gets inviteAnswered
    // .joined "Anna's iPhone"; B gets inviteClosed; both in a group with autoPassword, B isTeam with
    // person "Anna", members {"Wen's Mac", "Anna's iPhone"}; revealPassword is nil on both (the
    // random password is never shown); they connect; answering again throws
    // exactly .other("The invitation is no longer open. Ask them to invite you again.") and leaves B
    // in the group as "Anna" with the same members and no pending invitation.
    func testNearbyInviteJoins() async throws {
        let a = try makeCore("Wen's Mac")
        let b = try makeCore("Anna's iPhone")
        let ea = EventRecorder(a), eb = EventRecorder(b)
        await a.setNetworkAllowed(true)
        await b.setNetworkAllowed(true)
        let ib = try unwrap(await b.discoveryInfo(), "B advertises without a group")
        XCTAssertEqual(ib.txt["i"], "1")
        XCTAssertNil(ib.txt["g"])
        let epB = PeerEndpoint(host: "127.0.0.1", port: ib.port, name: ib.txt["n"] ?? "Mac", kind: .mac, shortCode: ib.txt["c"],
                               groupTag: nil, instanceName: ib.instanceName, acceptsInvites: true)
        await a.peersChanged([epB])
        let near = await a.nearbyDevices()
        XCTAssertEqual(near.map(\.id), [ib.instanceName])
        XCTAssertEqual(near.first?.shortCode, ib.txt["c"])
        XCTAssertFalse(near.first?.inOtherGroup ?? true)

        let out = try await a.invite(nearbyId: ib.instanceName, mine: false)
        XCTAssert((0...99).contains(out.number))
        await eb.wait("invitation shown on B") {
            if case .inviteReceived(let inv) = $0 { return inv.number == out.number && inv.fromName == "Wen's Mac" }
            return false
        }
        let pending = try unwrap(await b.pendingInvite(), "pending on B")
        XCTAssertEqual(pending.numberText, out.numberText)
        try await b.answerInvite(id: pending.id, accept: true, name: "Anna")
        await ea.wait("A hears B joined") {
            if case .inviteAnswered(let id, let outcome, let name) = $0 { return id == out.id && outcome == .joined && name == "Anna's iPhone" }
            return false
        }
        await eb.wait("B's prompt closed") {
            if case .inviteClosed(let id) = $0 { return id == pending.id }
            return false
        }
        let ga = try await a.groupState(), gb = try await b.groupState()
        XCTAssertTrue(ga.hasGroup && gb.hasGroup)
        XCTAssertTrue(ga.inShared && gb.inShared, "1.1: the invite made a shared group")
        XCTAssertTrue(gb.isTeam, "B is a new person")
        XCTAssertEqual(gb.myPersonName, "Anna")
        XCTAssertEqual(Set(gb.members.map(\.name)), ["Wen's Mac", "Anna's iPhone"])
        // A group made by a nearby invite has a random password that is never shown (autoPassword; 1.1: both are
        // only in the shared group, without My devices, so neither has a password of its own):
        // revealPassword gives nil on the inviter, and the invitee never knew one.
        let pwA = try await a.revealPassword()
        XCTAssertNil(pwA, "no password to show in an invite-made group")
        let pwB = try await b.revealPassword()
        XCTAssertNil(pwB)
        let autoA = try await a.groupState().autoPassword
        XCTAssertTrue(autoA)
        await eventually("connected") { try await b.groupState().members.contains { !$0.isThisDevice && $0.online } }

        // Answering again (it is gone) is refused with a message, and changes nothing.
        let membersBefore = Set(try await b.groupState().members.map(\.name))
        let e = await caught { try await b.answerInvite(id: pending.id, accept: true, name: nil) }
        XCTAssertEqual(e, .other("The invitation is no longer open. Ask them to invite you again."))
        let after = try await b.groupState()
        XCTAssertTrue(after.hasGroup)
        XCTAssertEqual(after.myPersonName, "Anna")
        XCTAssertEqual(Set(after.members.map(\.name)), membersBefore)
        let stillPending = await b.pendingInvite()
        XCTAssertNil(stillPending)
    }

    // Case: a joined pair (clipboard sharing off on A): A records a clip and a note, B imports a ~5 MB
    // video, A deletes the note, then A removes B and changes the password.
    // Expected: B gets itemArrived "Shipping" from "Studio Mac" with the same body/origin; A shows it
    // .synced with deliveries [savedHere, upToDate] (last "MacBook Air"); A gets the file (.video,
    // .local, same name and bytes, with progress events); the note lands in B's trash; the clip stays
    // on A only; B counts all 1, trash 1, history 0; B gets removedFromGroup, no group, phase .noGroup,
    // keeps the file; password change recommended, then cleared, new password revealed on A.
    func testJoinSyncFilesTrashHistoryAndRemoval() async throws {
        let (a, b, ea, eb) = try await pair()

        // TC27: a history clip on A never reaches B.
        // Clipboard sharing between my own devices is tested in the core;
        // here it is off so history must stay on A (TC27).
        var sa = await a.settings()
        sa.clipboardSync = false
        try await a.updateSettings(sa)
        let clipText = "private clipboard text \(UUID().uuidString)"
        _ = try await a.recordClip(NewClip(content: .text(clipText), sourceApp: nil))

        // A note made on A appears on B (≤ 5 s).
        let t0 = Date()
        let note = try await a.createText(title: "Shipping", body: "Orders ship within 2 business days.", kind: .text, collectionId: nil)
        await eb.wait("ItemArrived on B") {
            if case .itemArrived(let id, let title, let from) = $0 { return id == note && title == "Shipping" && from == "Studio Mac" }
            return false
        }
        print("note A→B: \(Int(Date().timeIntervalSince(t0) * 1000)) ms")
        let v25 = try await b.favorite(id: note).body
        XCTAssertEqual(v25, "Orders ship within 2 business days.")
        let v26 = try await b.favorite(id: note).originDeviceName
        XCTAssertEqual(v26, "Studio Mac")
        await eventually("A shows the note as synced") { try await a.favorites(FavoriteQuery()).first { $0.id == note }?.delivery == .synced }
        let lines = try await a.favorite(id: note).deliveries
        XCTAssertEqual(lines.map(\.code), [.savedHere, .upToDate])
        XCTAssertEqual(lines.last?.deviceName, "MacBook Air")

        // A ~5 MB file imported on B is downloaded by A (desktop keeps full copies), verified.
        let src = tempDir("src").appendingPathComponent("Product demo.mov")
        var bytes = Data(count: 5 * 1_048_576 + 123)
        bytes.withUnsafeMutableBytes { p in for i in stride(from: 0, to: p.count, by: 4096) { p[i] = UInt8(truncatingIfNeeded: i / 4096) } }
        try bytes.write(to: src)
        let t1 = Date()
        let saved = try await b.importFile(at: src, title: nil, collectionId: nil)
        await ea.wait("file on A", timeout: 10) {
            if case .transferFinished(let fav, let ok) = $0 { return fav == saved.favoriteId && ok }
            return false
        }
        print("5 MB B→A: \(Int(Date().timeIntervalSince(t1) * 1000)) ms")
        let onA = try await a.favorite(id: saved.favoriteId)
        XCTAssertEqual(onA.summary.kind, .video)
        XCTAssertEqual(onA.summary.localState, .local)
        let url = try unwrap(try await a.fileURL(favoriteId: saved.favoriteId))
        XCTAssertEqual(url.lastPathComponent, "Product demo.mov")
        XCTAssertEqual(try Data(contentsOf: url), bytes)
        XCTAssertTrue(ea.all.contains { if case .transferProgress(let f, _, _) = $0 { return f == saved.favoriteId }; return false })

        // TC37: delete on A → in B's Recently Deleted.
        try await a.delete(ids: [note])
        await eventually("note in B's trash") { try await b.trash().contains { $0.id == note } }
        let v27 = try await b.favorites(FavoriteQuery()).contains { $0.id == note }
        XCTAssertFalse(v27)

        // History stayed on A.
        let v28 = try await a.history(search: clipText).count
        XCTAssertEqual(v28, 1)
        let v29 = try await b.history(search: "").isEmpty
        XCTAssertTrue(v29)
        let v30 = try await b.favorites(FavoriteQuery(text: "private clipboard")).isEmpty
        XCTAssertTrue(v30)

        // Counts on B: the file is live, the note is in the trash.
        let counts = try await b.counts()
        XCTAssertEqual(counts.all, 1)
        XCTAssertEqual(counts.trash, 1)
        XCTAssertEqual(counts.history, 0)

        // TC18/TC26: A removes B; B learns it at once and keeps its data.
        try await a.removeMember(deviceId: b.deviceId)
        await eb.wait("removedFromGroup on B") { $0 == .removedFromGroup }
        let gb = try await b.groupState()
        XCTAssertTrue(gb.removedFromGroup)
        XCTAssertFalse(gb.hasGroup)
        let v31 = await b.syncStatus().phase
        XCTAssertEqual(v31, .noGroup)
        let v32 = try? await b.favorite(id: saved.favoriteId)
        XCTAssertNotNil(v32, "removed device keeps its data")
        let v33 = try await a.groupState().passwordChangeRecommended
        XCTAssertTrue(v33)
        try await a.changePassword("a brand new password")
        let v34 = try await a.groupState().passwordChangeRecommended
        XCTAssertFalse(v34)
        let v35 = try await a.revealPassword()
        XCTAssertEqual(v35, "a brand new password")
    }

    // Case: a synced note; both go offline, edit its body differently, reconnect; A resolves with .b.
    // Expected: offline A advertises nothing and the note's delivery is .waiting; after reconnect both
    // have a conflict on field "body" between "Studio Mac" and "MacBook Air", delivery .conflict, last
    // delivery code .differentVersion; after resolving both have no conflict and B's text as the body.
    func testConcurrentEditsMakeAConflictThatResolvesEverywhere() async throws {
        let (a, b, _, eb) = try await pair()
        let id = try await a.createText(title: "Reply", body: "Orders ship within 2 business days.", kind: .text, collectionId: nil)
        await eb.wait("note on B") { if case .itemArrived(let i, _, _) = $0 { return i == id }; return false }

        // Both go offline (TC40), edit the body, come back (TC15).
        await a.setNetworkAllowed(false)
        await b.setNetworkAllowed(false)
        await eventually("sessions closed") {
            let sa = await a.syncStatus(), sb = await b.syncStatus()
            return sa.onlinePeers == 0 && sb.onlinePeers == 0
        }
        let v36 = await a.discoveryInfo()
        XCTAssertEqual(v36, nil, "nothing advertised without network")
        try await a.update(id: id, title: nil, body: "Orders ship within 1 business day.", notes: nil)
        try await b.update(id: id, title: nil, body: "Orders ship within 1–2 business days, express available.", notes: nil)
        let v37 = try await a.favorites(FavoriteQuery()).first { $0.id == id }?.delivery
        XCTAssertEqual(v37, .waiting)
        await a.setNetworkAllowed(true)
        await b.setNetworkAllowed(true)

        await eventually("conflict on both", timeout: 10) {
            let ca = try await a.favorite(id: id).conflict, cb = try await b.favorite(id: id).conflict
            return ca != nil && cb != nil
        }
        let c = try unwrap(try await a.favorite(id: id).conflict)
        XCTAssertEqual(c.field, "body")
        XCTAssertEqual(Set([c.a.deviceName, c.b.deviceName]), ["Studio Mac", "MacBook Air"])
        let v38 = try await a.favorites(FavoriteQuery()).first { $0.id == id }?.delivery
        XCTAssertEqual(v38, .conflict)
        let v39 = try await a.favorite(id: id).deliveries.last?.code
        XCTAssertEqual(v39, .differentVersion)

        let chosen = c.b.text
        try await a.resolveConflict(favoriteId: id, choice: .b)
        await eventually("resolved on both", timeout: 10) {
            let da = try await a.favorite(id: id), db = try await b.favorite(id: id)
            return da.conflict == nil && db.conflict == nil && da.body == chosen && db.body == chosen
        }
    }
}
