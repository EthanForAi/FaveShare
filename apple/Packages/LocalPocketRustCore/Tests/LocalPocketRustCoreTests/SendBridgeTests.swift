import XCTest
import LocalPocketKit
import LocalPocketCoreFFI
@testable import LocalPocketRustCore

/// "Send to …" through `RustCore` (docs/protocol-send.md): two real cores in test mode on
/// loopback, the app's `sendItems`, the arrival event, and the Share Extension's `KitSender`.
final class SendBridgeTests: RustCoreTestCase {
    let password = "correct horse battery"

    /// A Mac with a group and an iPhone of the same person ("Add my device"). Returns the Mac's port.
    private func pair() async throws -> (mac: RustCore, phone: RustCore, port: UInt16) {
        let mac = try makeCore("Studio Mac")
        let phone = try makeCore("iPhone 17", kind: .iphone)
        try await mac.createGroup(password: password)
        await mac.setNetworkAllowed(true)
        await phone.setNetworkAllowed(true)
        let info = try unwrap(await mac.discoveryInfo())
        let ep = PeerEndpoint(host: "127.0.0.1", port: info.port, name: "Mac", kind: .mac, shortCode: info.txt["c"],
                              groupTag: info.txt["g"], instanceName: info.instanceName)
        try await phone.join(endpoint: ep, password: password, as: .myDevice(code: try await mac.newDeviceCode()))
        await eventually("connected") { try await phone.groupState().members.contains { !$0.isThisDevice && $0.online } }
        return (mac, phone, info.port)
    }

    private func file(_ name: String, bytes: Int) throws -> URL {
        let u = tempDir("send-src").appendingPathComponent(name)
        try Data((0..<bytes).map { UInt8($0 % 251) }).write(to: u)
        return u
    }

    // Case: an iPhone and a Mac of the same person; the iPhone lists targets.
    // Expected: exactly the Mac (id, name, kind .mac), online; the Mac lists the iPhone the other way.
    func testTargetsAreMyOtherDevices() async throws {
        let (mac, phone, _) = try await pair()
        let t = try await phone.sendTargets()
        XCTAssertEqual(t.map(\.id), [mac.deviceId])
        XCTAssertEqual(t.first?.name, "Studio Mac")
        XCTAssertEqual(t.first?.kind, .mac)
        await eventually("online") { try await phone.sendTargets().first?.online == true }
        let back = try await mac.sendTargets()
        XCTAssertEqual(back.map(\.id), [phone.deviceId])
        XCTAssertEqual(back.first?.kind, .iphone)
    }

    // Case: no group. Expected: no targets and no kit.
    func testNoGroupNoTargetsNoKit() async throws {
        let c = try makeCore("Lonely Mac")
        let t = try await c.sendTargets()
        XCTAssertEqual(t, [])
        let kit = try await c.sendKit()
        XCTAssertNil(kit)
    }

    // Case: the iPhone sends a text, a link and a 300 KB file with a progress handler.
    // Expected: .sent(3, 0); progress ends at total == done == 300 000 bytes; the Mac gets
    // .sentItemsArrived from the iPhone with 3 clip ids (oldest first) and a History change;
    // the clips are `sent`, "From iPhone 17", the file downloaded with no expiry (expiresAt
    // 1970), its content a file with the same bytes; nothing new on the iPhone's own History;
    // Save to Favorites from the sent file makes a favorite with the same size.
    func testSendItemsWithProgressArrives() async throws {
        let (mac, phone, _) = try await pair()
        let em = EventRecorder(mac)
        let src = try file("Report.pdf", bytes: 300_000)
        let calls = Calls()
        let out = try await phone.sendItems(to: mac.deviceId, items: [
            SendItem(kind: .text, text: "Shopping list"),
            SendItem(kind: .link, text: "https://example.com/a"),
            SendItem(kind: .file, name: "Report.pdf", mime: "application/pdf", fileURL: src),
        ], progress: { d, t in calls.add(d, t) })
        XCTAssertEqual(out, .sent(stored: 3, failed: 0))
        let last = try unwrap(calls.all.last)
        XCTAssertEqual(last.0, 300_000)
        XCTAssertEqual(last.1, 300_000)
        XCTAssertTrue(calls.all.allSatisfy { $0.0 <= $0.1 })
        let ev = try unwrap(await em.wait("arrival") { if case .sentItemsArrived = $0 { return true }; return false })
        guard case .sentItemsArrived(let from, let name, let ids) = ev else { return XCTFail() }
        XCTAssertEqual(from, phone.deviceId)
        XCTAssertEqual(name, "iPhone 17")
        XCTAssertEqual(ids.count, 3)
        await em.wait("history refresh") { $0 == .historyChanged }
        let clips = SentClipboardPlan.clips(ids, in: try await mac.history(search: ""))
        XCTAssertEqual(clips.map(\.kind), [.text, .link, .file])
        XCTAssertEqual(clips.map(\.text), ["Shopping list", "https://example.com/a", "Report.pdf"])
        XCTAssertEqual(clips.map(\.sent), [true, true, true])
        XCTAssertEqual(clips.map(\.fromDevice), ["iPhone 17", "iPhone 17", "iPhone 17"])
        let rf = try unwrap(clips[2].receivedFile)
        XCTAssertTrue(rf.downloaded)
        XCTAssertEqual(rf.expiresAt, Date(timeIntervalSince1970: 0), "sent files never expire")
        guard case .file(let url) = try await mac.clipContent(id: ids[2]) else { return XCTFail("not a file") }
        XCTAssertEqual(url.lastPathComponent, "Report.pdf")
        XCTAssertEqual(try Data(contentsOf: url), try Data(contentsOf: src))
        // The clipboard rule for this mix: the one file.
        XCTAssertEqual(SentClipboardPlan.make(clips), .files(clipIds: [ids[2]]))
        let mine = try await phone.history(search: "")
        XCTAssertFalse(mine.contains { $0.sent }, "the sender records nothing")
        let saved = try await mac.favoriteFromHistory(clipId: ids[2])
        let fav = try await mac.favorite(id: saved.favoriteId)
        XCTAssertEqual(fav.summary.byteSize, 300_000)
        XCTAssertEqual(fav.summary.kind, .file)
    }

    // Case: History off on the Mac. Expected: .refused(.historyOff, 0) and nothing in its History;
    // History on with sentToClipboard off: stored, and the setting reads back false (default true).
    func testHistoryOffRefusesAndSettingRoundTrips() async throws {
        let (mac, phone, _) = try await pair()
        var s = await mac.settings()
        XCTAssertTrue(s.sentToClipboard)
        s.historyEnabled = false
        try await mac.updateSettings(s)
        let out = try await phone.sendItems(to: mac.deviceId, items: [SendItem(kind: .text, text: "x")], progress: nil)
        XCTAssertEqual(out, .refused(.historyOff, neededBytes: 0))
        let h = try await mac.history(search: "")
        XCTAssertFalse(h.contains { $0.sent })
        s.historyEnabled = true
        s.sentToClipboard = false
        try await mac.updateSettings(s)
        let back = await mac.settings()
        XCTAssertFalse(back.sentToClipboard)
        let out2 = try await phone.sendItems(to: mac.deviceId, items: [SendItem(kind: .text, text: "y")], progress: nil)
        XCTAssertEqual(out2, .sent(stored: 1, failed: 0))
    }

    // Case: a file that is gone. Expected: throws exactly .sourceMissing (its §8 words).
    // Case: a target that isn't one of mine. Expected: throws .notFound (shown as "Couldn't reach").
    func testErrors() async throws {
        let (mac, phone, _) = try await pair()
        let gone = URL(fileURLWithPath: "/nonexistent/\(UUID().uuidString).jpg")
        let e1 = await caught { _ = try await phone.sendItems(to: mac.deviceId, items: [SendItem(kind: .image, name: "a.jpg", fileURL: gone)], progress: nil) }
        XCTAssertEqual(e1, .sourceMissing)
        XCTAssertEqual(SendText.message(for: e1!, target: "Studio Mac"), "Couldn't read one of the items. Try sharing it again.")
        let e2 = await caught { _ = try await phone.sendItems(to: String(repeating: "ab", count: 16), items: [SendItem(kind: .text, text: "x")], progress: nil) }
        XCTAssertEqual(e2, .notFound)
    }

    // Case: a teammate (another person) joins the Mac's group. Expected: the teammate is never a
    // target of the Mac, and the teammate has no targets of its own.
    func testTeammateIsNeverATarget() async throws {
        let (mac, phone, _) = try await pair()
        let anna = try makeCore("Anna's Mac")
        await anna.setNetworkAllowed(true)
        let info = try unwrap(await mac.discoveryInfo())
        let ep = PeerEndpoint(host: "127.0.0.1", port: info.port, name: "Mac", kind: .mac, shortCode: info.txt["c"],
                              groupTag: info.txt["g"], instanceName: info.instanceName)
        try await anna.join(endpoint: ep, password: password, as: .newPerson(name: "Anna"))
        await eventually("Anna is a member") { try await mac.groupState().members.contains { $0.name == "Anna's Mac" } }
        let t = try await mac.sendTargets()
        XCTAssertEqual(t.map(\.id), [phone.deviceId])
        let ta = try await anna.sendTargets()
        XCTAssertEqual(ta, [])
    }

    // Case: the iPhone makes a kit; a `KitSender` (no node, as in the Share Extension) sends a
    // link to the Mac with the Mac's loopback address as the Bonjour result.
    // Expected: the kit names the iPhone and lists one target (the Mac, not online, kind .mac);
    // .sent(1, 0); the Mac's History has the link "From iPhone 17", sent; a corrupt kit throws .corrupt.
    func testKitSenderSendsWithoutANode() async throws {
        let (mac, phone, port) = try await pair()
        let kit = try unwrap(try await phone.sendKit(), "a kit in a group")
        let sender = try KitSender(kit: kit)
        XCTAssertEqual(sender.deviceId, phone.deviceId)
        XCTAssertEqual(sender.deviceName, "iPhone 17")
        let t = sender.targets()
        XCTAssertEqual(t.map(\.id), [mac.deviceId])
        XCTAssertEqual(t.first?.kind, .mac)
        XCTAssertEqual(t.first?.online, false)
        let em = EventRecorder(mac)
        let calls = Calls()
        let out = try await sender.send(to: mac.deviceId, extraEndpoints: ["127.0.0.1:\(port)"],
                                        items: [SendItem(kind: .link, text: "https://example.com/kit")], progress: { d, t in calls.add(d, t) })
        XCTAssertEqual(out, .sent(stored: 1, failed: 0))
        await em.wait("arrival") { if case .sentItemsArrived(let f, _, let ids) = $0 { return f == phone.deviceId && ids.count == 1 }; return false }
        let h = try await mac.history(search: "")
        let c = try unwrap(h.first { $0.sent })
        XCTAssertEqual(c.text, "https://example.com/kit")
        XCTAssertEqual(c.kind, .link)
        XCTAssertEqual(c.fromDevice, "iPhone 17")
        XCTAssertNil(c.receivedFile)
        do {
            _ = try KitSender(kit: Data([1, 2, 3]))
            XCTFail("a corrupt kit was accepted")
        } catch let e as CoreError {
            XCTAssertEqual(e, .corrupt)
        }
    }

    // Case: the Share Extension's KitSender sends "notes.txt" (text/plain) and "README.md"
    // (text/markdown), each holding text, plus a selected text "call Mom", to the Mac.
    // (Bug 2026-12-03: a .txt shared from Files reached the Mac's clipboard as its raw text.)
    // Expected: .sent(3, 0); the Mac's History has, in order, two file clips titled with the names
    // and one text clip; each file's content is a file with the same name and bytes; the Mac's
    // clipboard rule puts the two files on the clipboard (the text is left out).
    func testKitSenderTextFilesArriveAsFiles() async throws {
        let (mac, phone, port) = try await pair()
        let sender = try KitSender(kit: try unwrap(try await phone.sendKit()))
        let notes = tempDir("send-src").appendingPathComponent("notes.txt")
        try Data("Buy milk\nCall Grandma\n".utf8).write(to: notes)
        let readme = tempDir("send-src").appendingPathComponent("README.md")
        try Data("# Trip\n".utf8).write(to: readme)
        let em = EventRecorder(mac)
        let out = try await sender.send(to: mac.deviceId, extraEndpoints: ["127.0.0.1:\(port)"], items: [
            SendItem(kind: .file, name: "notes.txt", mime: "text/plain", fileURL: notes),
            SendItem(kind: .file, name: "README.md", mime: "text/markdown", fileURL: readme),
            SendItem(kind: .text, text: "call Mom"),
        ], progress: { _, _ in })
        XCTAssertEqual(out, .sent(stored: 3, failed: 0))
        let ev = try unwrap(await em.wait("arrival") { if case .sentItemsArrived = $0 { return true }; return false })
        guard case .sentItemsArrived(_, _, let ids) = ev else { return XCTFail() }
        let clips = SentClipboardPlan.clips(ids, in: try await mac.history(search: ""))
        XCTAssertEqual(clips.map(\.kind), [.file, .file, .text])
        XCTAssertEqual(clips.map(\.text), ["notes.txt", "README.md", "call Mom"])
        for (i, src) in [notes, readme].enumerated() {
            guard case .file(let url) = try await mac.clipContent(id: ids[i]) else { return XCTFail("\(src.lastPathComponent) is not a file") }
            XCTAssertEqual(url.lastPathComponent, src.lastPathComponent)
            XCTAssertEqual(try Data(contentsOf: url), try Data(contentsOf: src))
        }
        let textContent = try await mac.clipContent(id: ids[2])
        XCTAssertEqual(textContent, .text("call Mom"))
        XCTAssertEqual(SentClipboardPlan.make(clips), .files(clipIds: [ids[0], ids[1]]))
    }

    // Case: the kit sender with no address that answers (a closed port, and the Mac shut down).
    // Expected: a thrown error, which reads as "Couldn't reach Studio Mac…".
    func testKitSenderUnreachableThrows() async throws {
        let (mac, phone, _) = try await pair()
        let kit = try unwrap(try await phone.sendKit())
        let id = mac.deviceId
        await mac.shutdown()
        cores.removeAll { $0 === mac }
        let sender = try KitSender(kit: kit)
        do {
            _ = try await sender.send(to: id, extraEndpoints: ["127.0.0.1:1"], items: [SendItem(kind: .text, text: "x")], progress: nil)
            XCTFail("sent to a device that is off")
        } catch {
            XCTAssertEqual(SendText.message(for: error, target: "Studio Mac"),
                           "Couldn't reach Studio Mac. Check that it's on, FaveShare is open there, and you're on the same Wi-Fi.")
        }
    }

    // Case: the Mac removes the iPhone. Expected: the iPhone's kit is gone (nil) and it has no targets.
    func testRemovedDeviceHasNoKit() async throws {
        let (mac, phone, _) = try await pair()
        let ep = EventRecorder(phone)
        try await mac.removeMember(deviceId: phone.deviceId)
        await ep.wait("removed", timeout: 10) { $0 == .removedFromGroup }
        let kit = try await phone.sendKit()
        XCTAssertNil(kit)
        let t = (try? await phone.sendTargets()) ?? []
        XCTAssertEqual(t, [])
    }

    // Case: mapping of every refusal code and of the event. Expected: one to one.
    func testMapping() {
        XCTAssertEqual(Map.sendOutcome(.sent(stored: 2, failed: 1)), .sent(stored: 2, failed: 1))
        XCTAssertEqual(Map.sendOutcome(.refused(reason: .historyOff, needed: 0)), .refused(.historyOff, neededBytes: 0))
        XCTAssertEqual(Map.sendOutcome(.refused(reason: .noSpace, needed: 42)), .refused(.noSpace, neededBytes: 42))
        XCTAssertEqual(Map.sendOutcome(.refused(reason: .notYourDevice, needed: 0)), .refused(.notYourDevice, neededBytes: 0))
        XCTAssertEqual(Map.sendOutcome(.refused(reason: .busy, needed: 0)), .refused(.busy, neededBytes: 0))
        XCTAssertEqual(Map.sendOutcome(.refused(reason: .needsUpdate, needed: 0)), .refused(.needsUpdate, neededBytes: 0))
        XCTAssertEqual(Map.events(.sentItemsArrived(from: "ab", fromName: "iPhone", clipIds: ["1", "2"])),
                       [.sentItemsArrived(fromDeviceId: "ab", fromName: "iPhone", clipIds: ["1", "2"]), .historyChanged])
        let t = Map.sendTarget(FfiSendTarget(deviceId: "ab", name: "PC", kind: .windows, online: true, lastSeenMs: 0, instance: "lp-1"))
        XCTAssertEqual(t, SendTarget(id: "ab", name: "PC", kind: .windows, online: true, lastSeen: nil, instance: "lp-1"))
        let i = Map.sendItem(SendItem(kind: .video, name: "a.mov", mime: "video/quicktime", fileURL: URL(fileURLWithPath: "/tmp/a.mov")))
        XCTAssertEqual(i, FfiSendItem(kind: .video, name: "a.mov", mime: "video/quicktime", text: nil, path: "/tmp/a.mov", thumb: nil))
    }

    // MARK: Computer clip → phone clipboard

    // Case: the Mac copies a text; the phone (same person) asks.
    // Expected: nil on the Mac itself (computers never); on the phone eventually .text with the
    // exact text, from "Studio Mac"; after markDesktopClipApplied the phone gets nil.
    func testDesktopTextClipReachesThePhoneOnceThenApplied() async throws {
        let (mac, phone, _) = try await pair()
        let text = "copied on the mac \(UUID().uuidString)"
        _ = try await mac.recordClip(NewClip(content: .text(text), sourceApp: nil))
        let onMac = await mac.desktopClipForClipboard()
        XCTAssertNil(onMac)
        await eventually("offered") { await phone.desktopClipForClipboard()?.clip.text == text }
        let d = try unwrap(await phone.desktopClipForClipboard())
        XCTAssertEqual(d.action, .text)
        XCTAssertEqual(d.clip.kind, .text)
        XCTAssertEqual(d.clip.fromDevice, "Studio Mac")
        await phone.markDesktopClipApplied(id: d.clip.id)
        let again = await phone.desktopClipForClipboard()
        XCTAssertNil(again)
    }

    // Case: the phone turns desktopClipToClipboard off, then the Mac copies a text.
    // Expected: the setting reads back false (default true) and the phone is offered nothing.
    func testDesktopClipSettingOffOffersNothing() async throws {
        let (mac, phone, _) = try await pair()
        var s = await phone.settings()
        XCTAssertTrue(s.desktopClipToClipboard)
        s.desktopClipToClipboard = false
        try await phone.updateSettings(s)
        let back = await phone.settings()
        XCTAssertFalse(back.desktopClipToClipboard)
        let text = "not for the phone \(UUID().uuidString)"
        _ = try await mac.recordClip(NewClip(content: .text(text), sourceApp: nil))
        await eventually("synced") { try await phone.history(search: "").contains { $0.text == text } }
        let d = await phone.desktopClipForClipboard()
        XCTAssertNil(d)
    }

    // Case: the Mac copies a 40 KB PNG image (bytes); the phone asks until it is here.
    // Expected: first .downloading or .ready; eventually .ready(url) whose file holds the same bytes.
    func testDesktopImageClipDownloadsThenReady() async throws {
        let (mac, phone, _) = try await pair()
        let bytes = Data((0..<40_000).map { UInt8($0 % 251) })
        _ = try await mac.recordClip(NewClip(content: .imageData(bytes, mime: "image/png"), sourceApp: nil))
        await eventually("offered") { await phone.desktopClipForClipboard() != nil }
        let first = try unwrap(await phone.desktopClipForClipboard())
        XCTAssertEqual(first.clip.kind, .image)
        XCTAssertTrue(first.action == .downloading || { if case .ready = first.action { return true }; return false }())
        await eventually("ready") {
            if case .ready = await phone.desktopClipForClipboard()?.action { return true }
            return false
        }
        guard case .ready(let url) = try unwrap(await phone.desktopClipForClipboard()).action else { return XCTFail("not ready") }
        XCTAssertEqual(try Data(contentsOf: url), bytes)
    }

    // MARK: Phone copy → computer clipboard

    // Case: the iPhone copies a text and a link; each reaches the Mac's History, the Mac takes.
    // Expected: the phone itself always gets nil (phones never); the Mac gets each exactly
    // once with the exact text, kind and from "iPhone 17"; the second take is nil.
    func testPhoneTextAndLinkReachTheMacClipboardOnce() async throws {
        let (mac, phone, _) = try await pair()
        let id = UUID().uuidString
        for (content, kind, expected) in [(NewClip.Content.text("milk and eggs \(id)"), FavoriteKind.text, "milk and eggs \(id)"),
                                          (.link("https://example.com/\(id)"), .link, "https://example.com/\(id)")] {
            _ = try await phone.recordClip(NewClip(content: content, sourceApp: nil))
            await eventually("in the Mac's History") { try await mac.history(search: "").contains { $0.text == expected } }
            let onPhone = await phone.takePhoneClipForClipboard(localChangeMs: 0)
            XCTAssertNil(onPhone)
            let c = try unwrap(await mac.takePhoneClipForClipboard(localChangeMs: 0))
            XCTAssertEqual(c.text, expected)
            XCTAssertEqual(c.kind, kind)
            XCTAssertEqual(c.fromDevice, "iPhone 17")
            let again = await mac.takePhoneClipForClipboard(localChangeMs: 0)
            XCTAssertNil(again)
        }
    }

    // Case: the Mac turns the setting off; the phone copies a text; then a clipboard change the
    // Mac noticed a minute after the copy; then the setting back on with no change.
    // Expected: off → nil; change after → nil; on → the text.
    func testPhoneClipSettingAndLocalChange() async throws {
        let (mac, phone, _) = try await pair()
        var s = await mac.settings()
        XCTAssertTrue(s.desktopClipToClipboard)
        s.desktopClipToClipboard = false
        try await mac.updateSettings(s)
        let text = "for the mac later \(UUID().uuidString)"
        _ = try await phone.recordClip(NewClip(content: .text(text), sourceApp: nil))
        await eventually("in the Mac's History") { try await mac.history(search: "").contains { $0.text == text } }
        let off = await mac.takePhoneClipForClipboard(localChangeMs: 0)
        XCTAssertNil(off)
        s.desktopClipToClipboard = true
        try await mac.updateSettings(s)
        let later = Int64(Date().timeIntervalSince1970 * 1000) + 60_000
        let afterLocal = await mac.takePhoneClipForClipboard(localChangeMs: later)
        XCTAssertNil(afterLocal)
        let c = await mac.takePhoneClipForClipboard(localChangeMs: 0)
        XCTAssertEqual(c?.text, text)
    }
}

final class Calls: @unchecked Sendable {
    private let lock = NSLock()
    private var calls: [(Int64, Int64)] = []
    func add(_ d: Int64, _ t: Int64) { lock.withLock { calls.append((d, t)) } }
    var all: [(Int64, Int64)] { lock.withLock { calls } }

}
