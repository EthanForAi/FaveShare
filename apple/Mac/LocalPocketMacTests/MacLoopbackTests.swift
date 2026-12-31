import XCTest
import AppKit
import LocalPocketKit
import LocalPocketRustCore
import LocalPocketUI
@testable import LocalPocketMac

/// The Mac's models on two or three real cores (RustCore in temp folders) talking over loopback TCP:
/// nearby invites (my device vs new person, decline), joining with an Add my device code, the
/// clipboard between my own devices in History (text, image downloading by itself, copy) and never to a
/// teammate, removal and leaving. Test mode only shortens timings.
@MainActor
final class MacLoopbackTests: XCTestCase {
    private var dirs: [URL] = []
    private var cores: [RustCore] = []
    private var envs: [AppEnvironment] = []

    private func core(_ name: String, kind: DeviceKind = .mac) throws -> RustCore {
        let d = FileManager.default.temporaryDirectory.appendingPathComponent("lp-mac-loop-\(UUID().uuidString)", isDirectory: true)
        dirs.append(d)
        let c = try RustCore.make(dataDirectory: d, deviceName: name, kind: kind, profile: .desktop, secrets: InMemorySecretStore(),
                                  options: .init(networkAllowed: true, thumbnails: false, testMode: true))
        cores.append(c)
        return c
    }

    /// An app environment on `core` (events routed like the app; Direct build: never charges).
    private func env(_ core: RustCore) -> AppEnvironment {
        let e = AppEnvironment(core: core, pasteboard: privatePasteboard())
        e.start()
        envs.append(e)
        return e
    }

    override func tearDown() async throws {
        envs = []
        for c in cores { await c.shutdown() }
        cores = []
        dirs.forEach { try? FileManager.default.removeItem(at: $0) }
        dirs = []
    }

    private func endpoint(_ c: RustCore) async throws -> PeerEndpoint {
        // The listener opens in the background: right after a start there is nothing to advertise yet.
        await waitUntil("advertises", timeout: 15) { await c.discoveryInfo() != nil }
        let found = await c.discoveryInfo()
        let info = try XCTUnwrap(found, "advertises")
        return PeerEndpoint(host: "127.0.0.1", port: info.port, name: info.txt["n"] ?? "Mac", kind: .mac, shortCode: info.txt["c"],
                            groupTag: info.txt["g"], instanceName: info.instanceName, acceptsInvites: info.txt["i"] == "1",
                            sharedTag: info.txt["s"])
    }

    /// Studio Mac creates the group; MacBook Air joins it as one of the same person's devices (code).
    private func myTwoMacs() async throws -> (AppEnvironment, AppEnvironment) {
        let a = env(try core("Studio Mac")), b = env(try core("MacBook Air"))
        // Setup through the core: the apps no longer join with a password (a known one links the two quickly).
        try await a.core.createGroup(password: "violet-comet-2741", personName: "Wen")
        await a.devices.refresh()
        let code = try await a.core.newDeviceCode()
        try await b.core.join(endpoint: try await endpoint(a.core as! RustCore), password: "violet-comet-2741", as: .myDevice(code: code))
        await b.devices.refresh()
        await waitUntil("A sees B online", timeout: 10) { try await a.core.groupState().members.contains { !$0.isThisDevice && $0.online } }
        await waitUntil("B sees A online", timeout: 10) { try await b.core.groupState().members.contains { !$0.isThisDevice && $0.online } }
        return (a, b)
    }

    private func receivedOn(_ e: AppEnvironment, _ text: String) async -> HistoryClip? {
        await e.history.refresh()
        return e.history.clips.first { $0.fromDevice != nil && $0.text == text }
    }

    // MARK: Clipboard between my devices

    func test_copied_text_reaches_my_other_mac_history_and_copies_again_there() async throws {
        // Case: my two Macs (Add my device code); text copied on the Studio Mac.
        // Expected: it shows in the MacBook Air's History as "From Studio Mac"; Copy there puts the same text
        // on the pasteboard; the Studio Mac's own clip has no device name.
        let (a, b) = try await myTwoMacs()
        XCTAssertFalse(b.devices.group.isTeam, "one person, two devices")
        await a.history.record(NewClip(content: .text("pickup code 4471"), sourceApp: "Notes"))
        var got: HistoryClip?
        await waitUntil("text on the other Mac", timeout: 10) { got = await self.receivedOn(b, "pickup code 4471"); return got != nil }
        let c = try XCTUnwrap(got)
        XCTAssertEqual(c.fromDevice, "Studio Mac")
        XCTAssertNil(c.receivedFile)
        XCTAssertTrue(HistoryModel.subtitle(c).contains("From Studio Mac"), HistoryModel.subtitle(c))
        await b.history.copy(c)
        XCTAssertEqual(b.history.pasteboard.string(forType: .string), "pickup code 4471")
        await a.history.refresh()
        XCTAssertNil(a.history.clips.first { $0.text == "pickup code 4471" }?.fromDevice)
    }

    func test_copied_image_downloads_by_itself_then_copies_as_file() async throws {
        // Case: an image copied on the Studio Mac; nobody clicks Download on the MacBook Air.
        // Expected: on the MacBook Air the clip downloads by itself (requested and downloaded); Show in Finder
        // applies; Copy puts a file URL with the same bytes; no "Download it first" warning.
        let (a, b) = try await myTwoMacs()
        let png = pngData(40, 30)
        await a.history.record(NewClip(content: .imageData(png, mime: "image/png"), sourceApp: "Screenshot"))
        var got: HistoryClip?
        await waitUntil("image downloaded on the other Mac by itself", timeout: 10) {
            await b.history.refresh()
            got = b.history.clips.first { $0.fromDevice == "Studio Mac" && $0.kind == .image }
            return got?.receivedFile?.downloaded == true
        }
        let c = try XCTUnwrap(got)
        XCTAssertEqual(c.receivedFile?.requested, true)
        XCTAssertTrue(HistoryModel.canShowInFinder(c))
        await b.history.copy(c)
        XCTAssertNotEqual(b.toasts.current?.message, "Download it first: it's still on Studio Mac.")
        let urls = b.history.pasteboard.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL]
        let url = try XCTUnwrap(urls?.first)
        XCTAssertEqual(try Data(contentsOf: url), png)
    }

    func test_copied_photo_shows_its_picture_on_my_other_mac() async throws {
        // Case: a 1600×1200 photo copied on the Studio Mac (as from an iPhone: a large image); it downloads by itself.
        // Expected: on the MacBook Air the preview arrives and the file is here without a click; the large view is
        // drawn from the file (1200×900) and the History row has a picture (longest side ≤ 240 px, 4:3).
        let (a, b) = try await myTwoMacs()
        await a.history.record(NewClip(content: .imageData(pngData(1600, 1200), mime: "image/png"), sourceApp: "Photos"))
        var got: HistoryClip?
        await waitUntil("photo downloaded on the other Mac by itself", timeout: 10) {
            await b.history.refresh()
            got = b.history.clips.first { $0.fromDevice == "Studio Mac" && $0.kind == .image }
            return got?.receivedFile?.downloaded == true
        }
        let c = try XCTUnwrap(got)
        await waitUntil("preview arrived", timeout: 10) { await b.core.clipThumbnail(id: c.id) != nil }
        let thumbs = HistoryThumbnails()
        let late = await thumbs.thumbnail(for: c, core: b.core, maxPixel: HistoryThumbnails.previewPixels)
        XCTAssertEqual(late?.size, NSSize(width: 1200, height: 900), "large view from the downloaded file")
        let row = await thumbs.thumbnail(for: c, core: b.core, maxPixel: HistoryThumbnails.rowPixels)
        let rowSize = try XCTUnwrap(row, "row has a picture").size
        XCTAssertLessThanOrEqual(max(rowSize.width, rowSize.height), 240)
        XCTAssertEqual(rowSize.width / rowSize.height, 4.0 / 3.0, accuracy: 0.05)
    }

    // MARK: Contract: the fake core behaves like the real one

    /// What a receiving device can observe about a clip from another device, at each step.
    private struct ReceivedTrace: Equatable {
        var kind: FavoriteKind, text: String, byteSize: Int64?, fromDevice: String?, mime: String?, storedAs: String
        var requested: Bool?, downloaded: Bool?, deadlineMinutes: Int?
        var content: String          // "unavailable", "text:<…>", "file:<bytes>:<ext>"
        var hasPreview: Bool
    }

    private func trace(_ c: HistoryClip, _ core: any LocalPocketCore) async -> ReceivedTrace {
        let content: String
        switch try? await core.clipContent(id: c.id) {
        case .text(let t)?: content = "text:\(t)"
        case .file(let u)?: content = "file:\((try? Data(contentsOf: u))?.count ?? -1):\(u.pathExtension)"
        default: content = "unavailable"
        }
        let deadline = c.receivedFile.map { Int((($0.expiresAt.timeIntervalSince(c.receivedFile!.downloaded ? Date() : c.copiedAt)) / 60).rounded()) }
        return ReceivedTrace(kind: c.kind, text: c.text, byteSize: c.byteSize, fromDevice: c.fromDevice, mime: c.mime, storedAs: c.storedAs,
                             requested: c.receivedFile?.requested, downloaded: c.receivedFile?.downloaded, deadlineMinutes: deadline,
                             content: content, hasPreview: await core.clipThumbnail(id: c.id) != nil)
    }

    func test_contract_fake_core_matches_real_core_for_clips_from_my_other_devices() async throws {
        // Case: the same scenario on two real cores (Studio Mac → MacBook Air) and on the fake core (simulated from
        // "Studio Mac"): a 1600×1200 PNG copied with its preview, which downloads by itself (no click); and a text
        // copied.
        // Expected: the receiving side observes identical traces: once the image is here (image, "Image", size,
        // device, mime, requested and downloaded, deadline 30 min from the download, the same bytes in a file named
        // with its extension, preview present) and for text (no file, content is the text).
        let png = pngData(1600, 1200)
        // Real cores.
        let (a, b) = try await myTwoMacs()
        await a.history.record(NewClip(content: .imageData(png, mime: "image/png"), sourceApp: nil))
        var real: HistoryClip?
        await waitUntil("image on the other Mac", timeout: 10) {
            await b.history.refresh()
            real = b.history.clips.first { $0.fromDevice == "Studio Mac" && $0.kind == .image }
            if let r = real { return await b.core.clipThumbnail(id: r.id) != nil }
            return false
        }
        var r = try XCTUnwrap(real)
        await waitUntil("downloaded by itself", timeout: 10) {
            await b.history.refresh()
            r = b.history.clips.first { $0.id == r.id } ?? r
            return r.receivedFile?.downloaded == true
        }
        let realDownloaded = await trace(r, b.core)
        await a.history.record(NewClip(content: .text("pickup code 4471"), sourceApp: nil))
        var realText: HistoryClip?
        await waitUntil("text on the other Mac", timeout: 10) { realText = await self.receivedOn(b, "pickup code 4471"); return realText != nil }
        let realTextTrace = await trace(try XCTUnwrap(realText), b.core)

        // Fake core.
        let fake = MockCore(deviceName: "MacBook Air", kind: .mac, seed: false)
        let preview = await ClipThumbnails.jpeg(for: { let u = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID()).png"); try? png.write(to: u); return u }())
        let fid = fake.simulateReceivedClip(kind: .image, data: png, mime: "image/png", from: "Studio Mac", preview: preview)
        var fakeList = try await fake.history(search: "")
        let f = try XCTUnwrap(fakeList.first { $0.id == fid })
        let fakeDownloaded = await trace(f, fake)
        let tid = fake.simulateReceivedClip(kind: .text, data: Data("pickup code 4471".utf8), from: "Studio Mac")
        fakeList = try await fake.history(search: "")
        let fakeTextTrace = await trace(try XCTUnwrap(fakeList.first { $0.id == tid }), fake)

        XCTAssertEqual(fakeDownloaded, realDownloaded, "downloaded by itself")
        XCTAssertEqual(fakeTextTrace, realTextTrace, "text")
        // The traces describe the expected behaviour, not just agreement.
        XCTAssertEqual(realDownloaded.requested, true)
        XCTAssertEqual(realDownloaded.downloaded, true)
        XCTAssertTrue(realDownloaded.hasPreview)
        XCTAssertEqual(realDownloaded.content, "file:\(png.count):png", "copies as a picture: named with its extension, like the core since fa8ae85")
        XCTAssertEqual(realDownloaded.deadlineMinutes, 30)
        XCTAssertEqual(realTextTrace.content, "text:pickup code 4471")
        XCTAssertNil(realTextTrace.downloaded)
    }

    func test_clip_not_sent_to_teammate_who_joined_with_the_password() async throws {
        // Case: my two Macs plus Lin's Mac (joined with the password as a new person); text copied on the Studio Mac.
        // Expected: it reaches my MacBook Air; Lin's Mac's History never gets it; Lin's Mac is in a Team.
        let (a, b) = try await myTwoMacs()
        let lin = env(try core("Lin's Mac"))
        try await lin.core.join(endpoint: try await endpoint(a.core as! RustCore), password: "violet-comet-2741", as: .newPerson(name: "Lin"))
        await lin.devices.refresh()
        XCTAssertTrue(lin.devices.group.isTeam)
        XCTAssertEqual(lin.devices.group.myPersonName, "Lin")
        await waitUntil("Lin online", timeout: 10) { try await a.core.groupState().members.filter { !$0.isThisDevice && $0.online }.count == 2 }
        await a.history.record(NewClip(content: .text("only for my devices"), sourceApp: nil))
        await waitUntil("on my other Mac", timeout: 10) { await self.receivedOn(b, "only for my devices") != nil }
        await settle(500)
        await lin.history.refresh()
        XCTAssertTrue(lin.history.clips.isEmpty, "\(lin.history.clips.map(\.text))")
        // The Studio Mac's Team list shows Lin as another person.
        await a.devices.refresh()
        let people = a.devices.group.people
        XCTAssertEqual(people.map { PersonHeader.title($0) }, ["You (Wen)", "Lin"])
        XCTAssertEqual(people[0].devices.count, 2)
    }

    func test_clipboard_sharing_off_stops_sending_and_receiving() async throws {
        // Case: my two Macs; the Studio Mac turns off "Share the clipboard with my devices"; it copies text, the
        // MacBook Air copies text too, then the Air saves a favorite as a barrier (proves the link still syncs).
        // Expected: the favorite reaches the Studio Mac; neither copy crosses (the core: sharing off stops sending
        // and drops offers from the other side).
        let (a, b) = try await myTwoMacs()
        await a.settings.refresh()
        await a.settings.update { $0.clipboardSync = false }
        await a.history.record(NewClip(content: .text("stays on the studio mac"), sourceApp: nil))
        await b.history.record(NewClip(content: .text("from the air"), sourceApp: nil))
        let note = try await b.core.createText(title: "Barrier", body: "barrier", kind: .text, collectionId: nil)
        await waitUntil("barrier on A", timeout: 10) { (try? await a.core.favorite(id: note)) != nil }
        await settle(300)
        let toB = await receivedOn(b, "stays on the studio mac")
        let toA = await receivedOn(a, "from the air")
        XCTAssertNil(toB)
        XCTAssertNil(toA)
    }

    func test_history_off_on_the_receiving_mac_drops_shared_clips() async throws {
        // Case: my two Macs; the MacBook Air turns History off; the Studio Mac copies text, then saves a favorite (barrier).
        // Expected: the favorite reaches the Air; the copied text never shows in its History (History off stops receiving).
        let (a, b) = try await myTwoMacs()
        await b.settings.refresh()
        await b.settings.update { $0.historyEnabled = false }
        await a.history.record(NewClip(content: .text("history is off there"), sourceApp: nil))
        let note = try await a.core.createText(title: "Barrier", body: "barrier", kind: .text, collectionId: nil)
        await waitUntil("barrier on B", timeout: 10) { (try? await b.core.favorite(id: note)) != nil }
        await settle(300)
        let got = await receivedOn(b, "history is off there")
        XCTAssertNil(got)
    }

    func test_clip_copied_while_other_mac_was_offline_arrives_when_it_is_back() async throws {
        // Case: my two Macs; the MacBook Air goes off the network; the Studio Mac copies text; the Air comes back.
        // Expected: nothing while it is away; the text shows in its History after it reconnects, from the Studio Mac.
        let (a, b) = try await myTwoMacs()
        await b.core.setNetworkAllowed(false)
        await waitUntil("apart", timeout: 10) { try await a.core.groupState().members.allSatisfy { $0.isThisDevice || !$0.online } }
        await a.history.record(NewClip(content: .text("copied while you were away"), sourceApp: nil))
        await settle(300)
        let early = await receivedOn(b, "copied while you were away")
        XCTAssertNil(early)
        await b.core.setNetworkAllowed(true)
        var got: HistoryClip?
        await waitUntil("after reconnect", timeout: 15) { got = await self.receivedOn(b, "copied while you were away"); return got != nil }
        XCTAssertEqual(got?.fromDevice, "Studio Mac")
    }

    // MARK: Removal and leaving

    func test_removed_mac_shows_start_screen_and_gets_no_more_clips() async throws {
        // Case: the Studio Mac removes the MacBook Air, then copies text.
        // Expected: the Air gets the removed event (toast), Devices shows the start screen with removedFromGroup,
        // the pill says "Removed from group"; the Studio Mac is nudged to change the password; the later copy never arrives.
        let (a, b) = try await myTwoMacs()
        await a.devices.refresh()
        a.devices.memberToRemove = try XCTUnwrap(a.devices.others.first)
        await a.devices.confirmRemove()
        XCTAssertEqual(a.toasts.current?.message, "MacBook Air removed from your sync group")
        await waitUntil("removed on B", timeout: 10) { b.devices.group.removedFromGroup }
        XCTAssertTrue(b.devices.showsStartScreen)
        XCTAssertFalse(b.devices.group.hasGroup)
        await waitUntil("pill", timeout: 5) { b.status.pill.text == "Removed from group" }
        XCTAssertEqual(b.toasts.current?.message, "This Mac was removed from your sync group.")
        XCTAssertTrue(a.devices.group.passwordChangeRecommended)
        await a.history.record(NewClip(content: .text("after removal"), sourceApp: nil))
        await settle(600)
        let after = await receivedOn(b, "after removal")
        XCTAssertNil(after)
    }

    func test_left_mac_gets_no_more_clips_and_other_mac_drops_it() async throws {
        // Case: the MacBook Air clicks Stop syncing; then the Studio Mac copies text.
        // Expected: the Air has no group (not "removed"), its toast says it stopped syncing; the Studio Mac no longer
        // lists it; the copy never reaches it.
        let (a, b) = try await myTwoMacs()
        await b.devices.leaveGroup()
        XCTAssertEqual(b.toasts.current?.message, "This Mac stopped syncing. Its favorites stay here.")
        XCTAssertFalse(b.devices.group.hasGroup)
        XCTAssertFalse(b.devices.group.removedFromGroup)
        await waitUntil("A drops B", timeout: 10) {
            await a.devices.refresh()
            return a.devices.others.isEmpty
        }
        await a.history.record(NewClip(content: .text("after leaving"), sourceApp: nil))
        await settle(600)
        let after = await receivedOn(b, "after leaving")
        XCTAssertNil(after)
    }

    // MARK: Nearby invites

    private func nearbyPair(_ aName: String = "Wen's Mac", _ bName: String = "王的 MacBook 🍎") async throws -> (AppEnvironment, AppEnvironment, NearbyDevice) {
        let a = env(try core(aName)), b = env(try core(bName))
        let ep = try await endpoint(b.core as! RustCore)
        XCTAssertTrue(ep.acceptsInvites)
        await a.core.peersChanged([ep])
        await a.devices.reloadNearby()
        let d = try XCTUnwrap(a.devices.invitable.first)
        XCTAssertEqual(a.devices.invitable.count, 1)
        XCTAssertFalse(d.inOtherGroup)
        return (a, b, d)
    }

    func test_nearby_add_my_device_then_clipboard_reaches_it() async throws {
        // Case: Wen's Mac (no group) invites a nearby Mac named "王的 MacBook 🍎" with Add my device; it sees the same
        // number and accepts; then Wen's Mac copies text.
        // Expected: the prompt says it adds this Mac as one of Wen's Mac's own devices, same two digits; the inviter's sheet
        // ends "王的 MacBook 🍎 is now one of your devices"; both in one group made by the invite (no password card, nothing
        // to reveal), one person; the copied text reaches the new device's History.
        let (a, b, d) = try await nearbyPair()
        await a.devices.invite(d, mine: true)
        let out = try XCTUnwrap(a.devices.outgoing)
        await waitUntil("prompt on B", timeout: 10) { b.devices.incomingInvite != nil }
        let inv = try XCTUnwrap(b.devices.incomingInvite)
        XCTAssertTrue(inv.mine)
        XCTAssertEqual(inv.fromName, "Wen's Mac")
        XCTAssertEqual(inv.numberText, out.invite.numberText)
        XCTAssertNil(DevicesModel.leaveWarning(b.devices.group, mine: true), "B had no group")
        let err = await b.devices.answerInvite(inv, accept: true, name: "")
        XCTAssertNil(err)
        XCTAssertEqual(b.toasts.current?.message, "This Mac is now linked with Wen's Mac")
        await waitUntil("answer on A", timeout: 10) { a.devices.outgoing?.outcome != nil }
        XCTAssertEqual(a.devices.outgoing?.outcome, .joined)
        let name = try XCTUnwrap(a.devices.outgoing?.answeredName)
        XCTAssertEqual(name, "王的 MacBook 🍎")
        XCTAssertEqual(a.devices.outcomeText(.joined, name: name, mine: true), "王的 MacBook 🍎 is now one of your devices")
        await waitUntil("A in group", timeout: 10) { a.devices.group.hasGroup }
        await b.devices.refresh()
        XCTAssertTrue(a.devices.group.autoPassword && b.devices.group.autoPassword)
        XCTAssertFalse(b.devices.group.isTeam)
        let shown = try await b.core.revealPassword()
        XCTAssertNil(shown, "a group joined by invite has no password to show")
        await waitUntil("connected", timeout: 10) { try await a.core.groupState().members.contains { !$0.isThisDevice && $0.online } }
        await a.history.record(NewClip(content: .text("hello my own mac"), sourceApp: nil))
        await waitUntil("clip on B", timeout: 10) { await self.receivedOn(b, "hello my own mac") != nil }
    }

    func test_clip_not_sent_to_teammate_invited_a_moment_ago() async throws {
        // Case: Wen's Mac invites a nearby Mac as a new person ("Anna"); accepted; Wen's Mac copies text at once.
        // Expected: Anna's Mac is in a Team as "Anna"; the inviter's sheet ends "… joined your shared group";
        // Anna's History never gets the text.
        let (a, b, d) = try await nearbyPair("Wen's Mac", "Anna's Mac")
        await a.devices.invite(d, mine: false)
        await waitUntil("prompt on B", timeout: 10) { b.devices.incomingInvite != nil }
        let inv = try XCTUnwrap(b.devices.incomingInvite)
        XCTAssertFalse(inv.mine)
        _ = await b.devices.answerInvite(inv, accept: true, name: " Anna ")
        await waitUntil("answer on A", timeout: 10) { a.devices.outgoing?.outcome == .joined }
        XCTAssertEqual(a.devices.outcomeText(.joined, name: a.devices.outgoing!.answeredName!), "Anna's Mac joined your shared group")
        XCTAssertTrue(b.devices.group.isTeam)
        XCTAssertEqual(b.devices.group.myPersonName, "Anna")
        await waitUntil("connected", timeout: 10) { try await a.core.groupState().members.contains { !$0.isThisDevice && $0.online } }
        await a.history.record(NewClip(content: .text("not for anna"), sourceApp: nil))
        await settle(700)
        await b.history.refresh()
        XCTAssertFalse(b.history.clips.contains { $0.text == "not for anna" })
    }

    func test_long_cjk_device_name_is_capped_in_invite_answer_and_device_list() async throws {
        // Case: the invited Mac is named 50 × "王" (150 UTF-8 bytes); Wen's Mac invites it with Add my device; accepted.
        // Expected: the core caps the name at 128 bytes (42 × "王", cut at a character): the inviter's answer, its
        // My devices list and the joined Mac's own line all show that same capped name.
        let capped = String(repeating: "王", count: 42)
        let (a, b, d) = try await nearbyPair("Wen's Mac", String(repeating: "王", count: 50))
        await a.devices.invite(d, mine: true)
        await waitUntil("prompt on B", timeout: 10) { b.devices.incomingInvite != nil }
        _ = await b.devices.answerInvite(b.devices.incomingInvite!, accept: true, name: "")
        await waitUntil("answer on A", timeout: 10) { a.devices.outgoing?.outcome == .joined }
        XCTAssertEqual(a.devices.outgoing?.answeredName, capped)
        await a.devices.refresh()
        XCTAssertEqual(a.devices.others.map(\.name), [capped])
        XCTAssertEqual(b.devices.thisDevice?.name, capped)
        XCTAssertLessThanOrEqual(capped.utf8.count, 128)
    }

    func test_nearby_invite_declined_leaves_both_alone() async throws {
        // Case: Wen's Mac invites a nearby Mac, which declines.
        // Expected: the inviter's sheet ends declined ("… said no this time"); neither has a group; the prompt is gone.
        let (a, b, d) = try await nearbyPair("Wen's Mac", "Anna's Mac")
        await a.devices.invite(d)
        await waitUntil("prompt on B", timeout: 10) { b.devices.incomingInvite != nil }
        _ = await b.devices.answerInvite(b.devices.incomingInvite!, accept: false, name: "")
        XCTAssertNil(b.devices.incomingInvite)
        await waitUntil("answer on A", timeout: 10) { a.devices.outgoing?.outcome != nil }
        XCTAssertEqual(a.devices.outgoing?.outcome, .declined)
        XCTAssertTrue(a.devices.outcomeText(.declined, name: a.devices.outgoing!.answeredName!).hasSuffix(" said no this time"))
        await a.devices.refresh(); await b.devices.refresh()
        XCTAssertFalse(a.devices.group.hasGroup)
        XCTAssertFalse(b.devices.group.hasGroup)
    }

    func test_cancelled_invite_closes_the_prompt_on_the_other_mac() async throws {
        // Case: Wen's Mac invites a nearby Mac, then cancels before it answers.
        // Expected: the other Mac's prompt closes by itself (inviteClosed); no group anywhere.
        let (a, b, d) = try await nearbyPair("Wen's Mac", "Anna's Mac")
        await a.devices.invite(d)
        await waitUntil("prompt on B", timeout: 10) { b.devices.incomingInvite != nil }
        await a.devices.cancelOutgoing()
        XCTAssertNil(a.devices.outgoing)
        await waitUntil("prompt closed on B", timeout: 10) { b.devices.incomingInvite == nil }
        await b.devices.refresh()
        XCTAssertFalse(b.devices.group.hasGroup)
    }

    func test_invite_into_existing_group_warns_the_invited_mac_it_leaves_its_group() async throws {
        // Case: the invited Mac is already in its own group with another Mac of its own; Wen's Mac (no group) invites it
        // to a shared group.
        // Expected (1.1: My devices and the shared group are two memberships): the nearby row says it is in another
        // group; the prompt has no leave warning (My devices stay linked); the same group with an "Add my device"
        // invitation would say that Mac comes along; after accepting, Studio Mac and its
        // MacBook Air stay linked and both are in Wen's shared group with Wen's Mac.
        let (b, other) = try await myTwoMacs()   // "Studio Mac" + "MacBook Air"
        let a = env(try core("Wen's Mac"))
        await a.core.peersChanged([try await endpoint(b.core as! RustCore)])
        await a.devices.reloadNearby()
        let d = try XCTUnwrap(a.devices.invitable.first)
        XCTAssertTrue(d.inOtherGroup)
        await a.devices.invite(d)
        await waitUntil("prompt on B", timeout: 10) { b.devices.incomingInvite != nil }
        await b.devices.refresh()
        XCTAssertEqual(b.devices.incomingInvite?.mine, false)
        XCTAssertNil(DevicesModel.leaveWarning(b.devices.group, mine: false))
        XCTAssertEqual(DevicesModel.leaveWarning(b.devices.group, mine: true),
                       "Your other devices come along: MacBook Air. All your devices stay linked.")
        _ = await b.devices.answerInvite(b.devices.incomingInvite!, accept: true, name: "Bo")
        await waitUntil("answer on A", timeout: 10) { a.devices.outgoing?.outcome == .joined }
        await b.devices.refresh()
        XCTAssertEqual(Set(b.devices.group.members.map(\.name)), ["Studio Mac", "MacBook Air", "Wen's Mac"])
        XCTAssertTrue(b.devices.group.inShared)
        let mineOnB = b.devices.group.people.first(where: \.isMe)?.devices.map(\.name)
        XCTAssertEqual(Set(mineOnB ?? []), ["Studio Mac", "MacBook Air"])
        withExtendedLifetime(other) {}
    }

    // MARK: Activity log sent to the Mac (docs/activity-log.md "Logs sent to the Mac")

    func test_activity_log_sent_over_the_real_link_lands_in_received_logs() async throws {
        // Case: my two Macs; the MacBook Air sends its activity-log export to the Studio Mac with
        // Send to … (the same `send_items` the iPhone's Settings › Send activity log uses), together
        // with a note. Expected: the Studio Mac keeps the log byte for byte in
        // `received-logs/MacBook Air/<name>`, the real core's History no longer has it, the note is
        // in History, and the toast is "Activity log from MacBook Air saved".
        let (a, b) = try await myTwoMacs()
        let folder = a.receivedLogs.root.appendingPathComponent("MacBook Air")
        try? FileManager.default.removeItem(at: folder)
        defer { try? FileManager.default.removeItem(at: folder) }
        let name = "FaveShare-log-MacBook Air-2026-12-03-1700.txt"
        let body = "FaveShare activity log\nLines: 1\n\n2026-12-03 17:00:00.000 +08:00 INFO  ui       Tapped Sync now\n"
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("lp-loop-log-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let file = dir.appendingPathComponent(name)
        try Data(body.utf8).write(to: file)

        let targets = try await b.core.sendTargets()
        let target = try XCTUnwrap(targets.first { $0.name == "Studio Mac" })
        let out = try await b.core.sendItems(to: target.id, items: [
            SendItem(kind: .file, name: name, mime: "text/plain", fileURL: file),
            SendItem(kind: .text, text: "see the log"),
        ], progress: nil)
        XCTAssertEqual(out, .sent(stored: 2, failed: 0))

        let saved = folder.appendingPathComponent(name)
        await waitUntil("log kept on the Studio Mac", timeout: 10) { FileManager.default.fileExists(atPath: saved.path) }
        XCTAssertEqual(try String(contentsOf: saved, encoding: .utf8), body)
        await waitUntil("toast", timeout: 5) { a.toasts.current?.message == "Activity log from MacBook Air saved" }
        let history = try await a.core.history(search: "")
        XCTAssertFalse(history.contains { $0.text == name }, "the log left History")
        XCTAssertTrue(history.contains { $0.text == "see the log" && $0.sent }, "the note stays in History")
    }
}
