import XCTest
import UIKit
import UniformTypeIdentifiers
import LocalPocketKit
import LocalPocketInbox
import LocalPocketPlatform
@testable import LocalPocketiOS

// "Send to …" on iPhone (docs/protocol-send.md §8): the Share Extension's card (its sources are
// compiled into this bundle) and the app receiving sends while open, plus the kit it keeps fresh.

/// The extension builds its sender from the Keychain kit in `KitShareSender.swift`, which this
/// bundle doesn't compile; here there is none.
@MainActor func makeShareSender() -> ShareSending? { nil }
/// The unit tests never start the extension's file log.
@MainActor func startShareActivityLog() {}

@MainActor
final class FakeShareSender: ShareSending {
    var list: [SendTarget]
    var seen: Set<String> = []
    var result: Result<SendOutcome, Error> = .success(.sent(stored: 1, failed: 0))
    var progressSteps: [(Int64, Int64)] = []
    /// What each send got, with whether each file existed at send time.
    var sent: [(target: String, items: [SendItem], filesExisted: [Bool])] = []
    var browsed = 0
    /// How long a browse takes / a send takes before it answers (0: at once).
    var browseDelay: Duration = .zero
    var sendDelay: Duration = .zero
    /// "browse-start", "browse-end", "send" in the order they happened.
    var events: [String] = []

    init(_ targets: [SendTarget]) { list = targets }
    func targets() -> [SendTarget] { list }
    /// What each browse looked for (nil: the card's own).
    var lookedFor: [String?] = []
    /// What the browses see, one per browse, before `seen` applies again.
    var seenPerBrowse: [Set<String>] = []
    func browse(for target: SendTarget?) async -> (instances: Set<String>, endpoints: [String]) {
        browsed += 1
        lookedFor.append(target?.id)
        let seen = seenPerBrowse.isEmpty ? self.seen : seenPerBrowse.removeFirst()
        events.append("browse-start")
        if browseDelay > .zero { try? await Task.sleep(for: browseDelay) }
        events.append("browse-end")
        return (seen, [])
    }
    func send(to target: SendTarget, items: [SendItem], progress: @escaping SendProgressHandler) async throws -> SendOutcome {
        events.append("send")
        sent.append((target.id, items, items.map { $0.fileURL.map { FileManager.default.fileExists(atPath: $0.path) } ?? true }))
        if sendDelay > .zero { try? await Task.sleep(for: sendDelay) }
        for (d, t) in progressSteps { progress(d, t) }
        return try result.get()
    }
}

@MainActor
final class ShareSendTests: XCTestCase {
    private let mac = SendTarget(id: "mac1", name: "Studio Mac", kind: .mac, online: false, instance: "lp-mac")
    private let pc = SendTarget(id: "pc1", name: "Desk PC", kind: .windows, online: false, instance: "lp-pc")
    private let pixel = SendTarget(id: "px", name: "Pixel", kind: .android, online: false, instance: nil)

    private func textItem(_ s: String) -> SharedItem {
        SharedItem(type: .text, provider: NSItemProvider(object: s as NSString), typeIdentifier: UTType.plainText.identifier, title: s, detail: "")
    }

    private func linkItem(_ s: String) -> SharedItem {
        // As Safari hands it over: the URL object itself.
        let p = NSItemProvider()
        let url = URL(string: s)! as NSURL
        p.registerItem(forTypeIdentifier: UTType.url.identifier) { completion, _, _ in completion?(url, nil) }
        return SharedItem(type: .link, provider: p, typeIdentifier: UTType.url.identifier, title: s, detail: "")
    }

    private func fileItem(_ name: String, bytes: Int, type: InboxItemType = .file, uti: UTType = .pdf) throws -> (SharedItem, URL) {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("lp-share-src-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let u = dir.appendingPathComponent(name)
        try Data(count: bytes).write(to: u)
        let p = NSItemProvider()
        p.registerFileRepresentation(forTypeIdentifier: uti.identifier, visibility: .all) { done in done(u, false, nil); return nil }
        p.suggestedName = (name as NSString).deletingPathExtension
        return (SharedItem(type: type, provider: p, typeIdentifier: uti.identifier, title: name, detail: ""), u)
    }

    private func model(_ fake: FakeShareSender?, allowed: Bool = true) -> ShareModel {
        let m = ShareModel(context: nil, sender: fake)
        m.sendingAllowed = { allowed }
        m.closeDelay = .milliseconds(1)
        return m
    }

    func testNoKitNoTargetsSectionHidden() {
        // Case: no kit (no sender) / a kit with no other devices. Expected: no targets (the view hides the section).
        XCTAssertEqual(model(nil).targets, [])
        XCTAssertEqual(model(FakeShareSender([])).targets, [])
        XCTAssertEqual(makeShareSender() == nil, true)
    }

    func testTargetsComputersFirstAndNearbyFromTheBrowse() async {
        // Case: kit lists Pixel, PC, Mac; the browse sees the Mac's instance only.
        // Expected: computers first, keeping the kit order (PC, Mac), then Pixel; only the Mac is Nearby.
        let fake = FakeShareSender([pixel, pc, mac])
        fake.seen = ["lp-mac"]
        let m = model(fake)
        XCTAssertEqual(m.targets.map(\.id), ["pc1", "mac1", "px"])
        await m.discover()
        XCTAssertEqual(fake.browsed, 1)
        XCTAssertEqual(m.targets.map(\.online), [false, true, false])
    }

    func testSendingTextAndLinkSucceeds() async {
        // Case: the card has a text and a web link; tap the Mac.
        // Expected: one send to mac1 with .text "Hello" and .link "https://a.example/x"; phase .sent("Studio Mac")
        // (the card shows "Sent to Studio Mac" and closes).
        let fake = FakeShareSender([mac])
        let m = model(fake)
        m.items = [textItem("Hello"), linkItem("https://a.example/x")]
        m.phase = .ready
        await m.send(to: mac)
        XCTAssertEqual(fake.sent.count, 1)
        XCTAssertEqual(fake.sent[0].target, "mac1")
        XCTAssertEqual(fake.sent[0].items, [SendItem(kind: .text, text: "Hello"), SendItem(kind: .link, text: "https://a.example/x")])
        XCTAssertEqual(m.phase, .sent(name: "Studio Mac"))
        XCTAssertEqual(SendText.sent(to: "Studio Mac"), "Sent to Studio Mac")
    }

    func testFilesAreStreamedToTempAndDeletedAfter() async throws {
        // Case: a 3 MB PDF and a video on the card, sent to the PC with progress 0, 1.5 MB, 3 MB of 3 MB.
        // Expected: both items are files that exist while sending (copied into a temp folder, names kept),
        // kinds .file and .video, and the temp copies are gone afterwards; the originals stay.
        let (pdf, pdfURL) = try fileItem("Price list.pdf", bytes: 3_000_000)
        let (mov, _) = try fileItem("Beach.mov", bytes: 1000, type: .movie, uti: .quickTimeMovie)
        let fake = FakeShareSender([pc])
        fake.progressSteps = [(0, 3_000_000), (1_500_000, 3_000_000), (3_000_000, 3_000_000)]
        let m = model(fake)
        m.items = [pdf, mov]
        m.phase = .ready
        await m.send(to: pc)
        let got = try XCTUnwrap(fake.sent.first)
        XCTAssertEqual(got.items.map(\.kind), [.file, .video])
        XCTAssertEqual(got.items.map(\.name), ["Price list.pdf", "Beach.mov"])
        XCTAssertEqual(got.filesExisted, [true, true])
        XCTAssertEqual(got.items[0].mime, "application/pdf")
        for i in got.items { XCTAssertFalse(FileManager.default.fileExists(atPath: i.fileURL!.path), "temp copy deleted") }
        XCTAssertTrue(FileManager.default.fileExists(atPath: pdfURL.path))
        XCTAssertEqual(m.phase, .sent(name: "Desk PC"))
    }

    func testEveryFailureStaysUnderTheRowAndCanBeRetried() async {
        // Case: each failure in turn; then a success on the same row.
        // Expected: the §8 words under the row, phase back to .ready; the retry succeeds.
        let fake = FakeShareSender([mac])
        let m = model(fake)
        m.items = [textItem("x")]
        let cases: [(Result<SendOutcome, Error>, String)] = [
            (.failure(CoreError.other("timed out")), "Couldn't reach Studio Mac. Check that it's on, FaveShare is open there, and you're on the same Wi-Fi."),
            (.failure(CoreError.sourceMissing), "Couldn't read one of the items. Try sharing it again."),
            (.success(.refused(.historyOff, neededBytes: 0)), "Turn on History on Studio Mac to send things there."),
            (.success(.refused(.noSpace, neededBytes: 2_000_000)), "Studio Mac needs \(ByteCountFormatter.string(fromByteCount: 2_000_000, countStyle: .file)) more free space."),
            (.success(.refused(.notYourDevice, neededBytes: 0)), "Studio Mac isn't one of your devices any more."),
            (.success(.refused(.busy, neededBytes: 0)), "Studio Mac is busy. Try again in a moment."),
            (.success(.refused(.needsUpdate, neededBytes: 0)), "Update FaveShare on Studio Mac to send things there."),
            (.success(.sent(stored: 2, failed: 1)), "Sent 2 of 3 to Studio Mac. Send the others again."),
        ]
        for (result, words) in cases {
            m.phase = .ready
            fake.result = result
            await m.send(to: mac)
            XCTAssertEqual(m.sendRows["mac1"], .failed(words))
            XCTAssertEqual(m.phase, .ready)
        }
        fake.result = .success(.sent(stored: 1, failed: 0))
        await m.send(to: mac)
        XCTAssertEqual(m.phase, .sent(name: "Studio Mac"))
        XCTAssertEqual(m.sendRows["mac1"], .idle)
        XCTAssertEqual(fake.sent.count, cases.count + 1)
    }

    func testASendWaitsForTheBrowseThatIsStillRunning() async {
        // Case (2026-12-03 report): the card's browse takes 300 ms; the Mac is tapped while it runs.
        // Expected: the send starts only after the browse ended (so it gets the Mac's fresh address),
        // there is exactly one browse, the Mac is marked Nearby, and the send succeeds.
        let fake = FakeShareSender([mac])
        fake.seen = ["lp-mac"]
        fake.browseDelay = .milliseconds(300)
        let m = model(fake)
        m.items = [textItem("x")]
        m.phase = .ready
        let browse = Task { await m.discover() }
        await Task.yield()
        await m.send(to: mac)
        await browse.value
        XCTAssertEqual(fake.events, ["browse-start", "browse-end", "send"])
        XCTAssertEqual(fake.browsed, 1)
        XCTAssertEqual(m.targets.map(\.online), [true])
        XCTAssertEqual(m.phase, .sent(name: "Studio Mac"))
    }

    func testASendBeforeAnyBrowseBrowsesFirstAndOnlyOnce() async {
        // Case: a send with no browse started yet, which finds the Mac, then discover() again (as load would).
        // Expected: the send browses first; the later discover() reuses that browse (one browse in all).
        let fake = FakeShareSender([mac])
        fake.seen = ["lp-mac"]
        let m = model(fake)
        m.items = [textItem("x")]
        m.phase = .ready
        await m.send(to: mac)
        await m.discover()
        XCTAssertEqual(fake.events, ["browse-start", "browse-end", "send"])
        XCTAssertEqual(fake.browsed, 1)
    }

    func testASendLooksAgainWhenTheCardsBrowseMissedTheDevice() async {
        // Case (2026-12-15 report): the card's browse finds nothing; the Mac is there when tapped.
        // Expected: not Nearby at first; the tap browses again, for the Mac, before it sends; then
        // the Mac is Nearby and the send succeeds.
        let fake = FakeShareSender([pc, mac])
        fake.seenPerBrowse = [[]]
        fake.seen = ["lp-mac"]
        let m = model(fake)
        m.items = [textItem("x")]
        m.phase = .ready
        await m.discover()
        XCTAssertEqual(m.targets.map(\.online), [false, false])
        await m.send(to: mac)
        XCTAssertEqual(fake.lookedFor, [nil, "mac1"])
        XCTAssertEqual(fake.events, ["browse-start", "browse-end", "browse-start", "browse-end", "send"])
        XCTAssertEqual(m.targets.map(\.online), [false, true])
        XCTAssertEqual(m.phase, .sent(name: "Studio Mac"))
    }

    func testATapAfterAFailureLooksAgain() async {
        // Case: the browse saw the Mac, the send failed (it moved to another Wi-Fi: its address is
        // old now); tapped again on the same card.
        // Expected: the first tap uses the card's browse; the second browses again before it sends
        // and succeeds; two browses, two sends.
        let fake = FakeShareSender([mac])
        fake.seen = ["lp-mac"]
        fake.result = .failure(CoreError.other("timed out"))
        let m = model(fake)
        m.items = [textItem("x")]
        m.phase = .ready
        await m.discover()
        await m.send(to: mac)
        XCTAssertEqual(m.phase, .ready)
        XCTAssertEqual(fake.lookedFor, [nil])
        fake.result = .success(.sent(stored: 1, failed: 0))
        await m.send(to: mac)
        XCTAssertEqual(fake.events, ["browse-start", "browse-end", "send", "browse-start", "browse-end", "send"])
        XCTAssertEqual(fake.lookedFor, [nil, "mac1"])
        XCTAssertEqual(m.phase, .sent(name: "Studio Mac"))
    }

    func testADeviceThatIsGoneIsNotNearbyAnyMore() async {
        // Case: the card's browse saw the Mac; after a failed send the next browse doesn't.
        // Expected: Nearby, then not; the send is still tried (the kit's addresses may work).
        let fake = FakeShareSender([mac])
        fake.seenPerBrowse = [["lp-mac"]]
        fake.result = .failure(CoreError.other("timed out"))
        let m = model(fake)
        m.items = [textItem("x")]
        m.phase = .ready
        await m.discover()
        XCTAssertEqual(m.targets.map(\.online), [true])
        await m.send(to: mac)
        await m.send(to: mac)
        XCTAssertEqual(m.targets.map(\.online), [false])
        XCTAssertEqual(fake.sent.count, 2)
        XCTAssertEqual(m.phase, .ready)
    }

    func testADeviceNeverFoundByBonjourIsSentToWithoutASecondBrowse() async {
        // Case: a target with no Bonjour instance in the kit (nothing to look for); first tap.
        // Expected: the card's browse only, then the send.
        let fake = FakeShareSender([pixel])
        let m = model(fake)
        m.items = [textItem("x")]
        m.phase = .ready
        await m.discover()
        await m.send(to: pixel)
        XCTAssertEqual(fake.lookedFor, [nil])
        XCTAssertEqual(fake.sent.count, 1)
    }

    func testSendingAfterTryingAnotherDeviceLooksAgain() async {
        // Case: the browse saw both computers; the send to the PC fails; then the Mac is tapped.
        // Expected: the second tap browses again, for the Mac, and the Mac gets the send.
        let fake = FakeShareSender([pc, mac])
        fake.seen = ["lp-mac", "lp-pc"]
        fake.result = .failure(CoreError.other("timed out"))
        let m = model(fake)
        m.items = [textItem("x")]
        m.phase = .ready
        await m.discover()
        await m.send(to: pc)
        fake.result = .success(.sent(stored: 1, failed: 0))
        await m.send(to: mac)
        XCTAssertEqual(fake.lookedFor, [nil, "mac1"])
        XCTAssertEqual(fake.sent.map(\.target), ["pc1", "mac1"])
        XCTAssertEqual(m.phase, .sent(name: "Studio Mac"))
    }

    func testASecondTapDuringTheSubscriptionCheckSendsNothingMore() async {
        // Case (2026-12-03 report): the subscription check takes 200 ms; the Mac is tapped twice
        // within it, and once more while the first send is still running.
        // Expected: one send only; the row shows sending meanwhile; the card ends as Sent.
        let fake = FakeShareSender([mac])
        fake.sendDelay = .milliseconds(200)
        let m = model(fake)
        m.sendingAllowed = { try? await Task.sleep(for: .milliseconds(200)); return true }
        m.items = [textItem("x")]
        m.phase = .ready
        let first = Task { await m.send(to: mac) }
        await Task.yield()
        XCTAssertEqual(m.phase, .sending(name: "Studio Mac"))
        XCTAssertEqual(m.sendRows["mac1"], .sending(fraction: nil))
        await m.send(to: mac)                       // second tap, during the check
        try? await Task.sleep(for: .milliseconds(300))
        await m.send(to: mac)                       // third tap, while the first send runs
        await first.value
        XCTAssertEqual(fake.sent.count, 1)
        XCTAssertEqual(m.phase, .sent(name: "Studio Mac"))
    }

    func testSubscriptionGate() async {
        // Case: no subscription. Expected: nothing sent; the subscription words under the row; Save still possible (.ready).
        let fake = FakeShareSender([mac])
        let m = model(fake, allowed: false)
        m.items = [textItem("x")]
        m.phase = .ready
        await m.send(to: mac)
        XCTAssertEqual(fake.sent.count, 0)
        XCTAssertEqual(m.sendRows["mac1"], .failed("Sending needs a FaveShare subscription. Open FaveShare to start your free month."))
        XCTAssertEqual(m.phase, .ready)
    }

    func testNotWhileSavingOrLoading() async {
        // Case: tap a row while saving / loading. Expected: nothing sent.
        let fake = FakeShareSender([mac])
        let m = model(fake)
        m.items = [textItem("x")]
        m.phase = .saving
        await m.send(to: mac)
        m.phase = .loading
        await m.send(to: mac)
        XCTAssertEqual(fake.sent.count, 0)
    }

    func testAFileThatCantBeReadIsSourceMissing() async {
        // Case: an image provider that fails to hand over its file. Expected: "Couldn't read one of the items…", nothing sent.
        let p = NSItemProvider()
        p.registerFileRepresentation(forTypeIdentifier: UTType.jpeg.identifier, visibility: .all) { done in done(nil, false, CocoaError(.fileReadNoSuchFile)); return nil }
        let fake = FakeShareSender([mac])
        let m = model(fake)
        m.items = [SharedItem(type: .image, provider: p, typeIdentifier: UTType.jpeg.identifier, title: "x", detail: "")]
        m.phase = .ready
        await m.send(to: mac)
        XCTAssertEqual(fake.sent.count, 0)
        XCTAssertEqual(m.sendRows["mac1"], .failed("Couldn't read one of the items. Try sharing it again."))
    }

    func testDeviceIcons() {
        // Expected: a laptop for a Mac, a PC for Windows, a phone for phones.
        XCTAssertEqual(ShareComposeView.icon(.mac), "laptopcomputer")
        XCTAssertEqual(ShareComposeView.icon(.windows), "pc")
        XCTAssertEqual(ShareComposeView.icon(.android), "iphone")
    }
}

/// The app receiving a send while open, the Settings switch, History rows and the kit.
@MainActor
final class AppSendReceiveTests: XCTestCase {
    private var mac: MockCore!
    private var phone: MockCore!
    private var m: AppModel!
    private var pb: UIPasteboard!
    private var defaults: UserDefaults!
    private var kits: MemorySendKitStore!

    override func setUp() async throws {
        phone = MockCore(deviceName: "iPhone 17", kind: .iphone, seed: false)
        mac = MockCore(deviceName: "Studio Mac", kind: .mac, seed: false)
        MockCore.link(phone, mac)
        kits = MemorySendKitStore()
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("lp-app-\(UUID().uuidString)")
        let coordinator = SyncCoordinator(core: CoreAdapter(phone), monitor: StubMonitor(allowed: true), advertiser: StubAdvertiser(), browser: StubBrowser())
        m = AppModel(core: phone, coordinator: coordinator, group: AppGroup(root: root), launch: AppTest.launch(), sendKitStore: kits)
        pb = UIPasteboard(name: UIPasteboard.Name("lp-test-\(UUID().uuidString)"), create: true)
        defaults = UserDefaults(suiteName: "lp-pb-\(UUID().uuidString)")!
        m.pasteboard = pb
        m.pasteboardDefaults = defaults
        await m.start()
    }

    override func tearDown() async throws {
        if let pb { UIPasteboard.remove(withName: pb.name) }
    }

    private func file(_ name: String, _ data: Data) -> URL {
        let u = FileManager.default.temporaryDirectory.appendingPathComponent("lp-\(UUID().uuidString)-\(name)")
        try? data.write(to: u)
        return u
    }

    func testTextFromTheMacGoesOnTheClipboardAndIsNotRecapturedOnOpen() async throws {
        // Case: the Mac sends two texts while the iPhone app is open (setting on).
        // Expected: pasteboard "first\nsecond"; toast "2 items from Studio Mac · copied, ready to paste";
        // the next "check clipboard on open" sees nothing new (own write), so History keeps only the 2 sent clips.
        _ = try await mac.sendItems(to: phone.deviceId, items: [SendItem(kind: .text, text: "first"), SendItem(kind: .text, text: "second")], progress: nil)
        await AppTest.eventually("toast") { self.m.toast?.message == "2 items from Studio Mac · copied, ready to paste" }
        XCTAssertEqual(pb.string, "first\nsecond")
        XCTAssertNil(ClipboardReader.readIfChanged(pb, defaults: defaults))
        let h = try await phone.history(search: "")
        XCTAssertEqual(h.map(\.text), ["second", "first"])
        XCTAssertTrue(h.allSatisfy(\.sent))
    }

    func testOneLinkStaysALink() async throws {
        // Case: one link. Expected: pasteboard URL and string; toast "Link from Studio Mac · copied, ready to paste".
        _ = try await mac.sendItems(to: phone.deviceId, items: [SendItem(kind: .link, text: "https://example.com/p")], progress: nil)
        await AppTest.eventually("toast") { self.m.toast?.message == "Link from Studio Mac · copied, ready to paste" }
        XCTAssertEqual(pb.url, URL(string: "https://example.com/p"))
    }

    func testOnePictureGoesOnAsAnImage() async throws {
        // Case: one PNG. Expected: the pasteboard holds image data (public.png); toast "Photo from Studio Mac · copied, ready to paste".
        let png = UIGraphicsImageRenderer(size: CGSize(width: 4, height: 4)).image { $0.fill(CGRect(x: 0, y: 0, width: 4, height: 4)) }.pngData()!
        _ = try await mac.sendItems(to: phone.deviceId, items: [SendItem(kind: .image, name: "Shot.png", mime: "image/png", fileURL: file("Shot.png", png))], progress: nil)
        await AppTest.eventually("toast") { self.m.toast?.message == "Photo from Studio Mac · copied, ready to paste" }
        XCTAssertTrue(pb.contains(pasteboardTypes: [UTType.png.identifier]))
        XCTAssertNil(ClipboardReader.readIfChanged(pb, defaults: defaults), "own write is not recorded again")
    }

    func testSeveralFilesGoOnAsFiles() async throws {
        // Case: two PDFs and a text. Expected: two pasteboard items (the files); toast "3 items…".
        _ = try await mac.sendItems(to: phone.deviceId, items: [SendItem(kind: .file, name: "A.pdf", fileURL: file("A.pdf", Data("a".utf8))),
                                                                  SendItem(kind: .text, text: "t"),
                                                                  SendItem(kind: .file, name: "B.pdf", fileURL: file("B.pdf", Data("b".utf8)))], progress: nil)
        await AppTest.eventually("toast") { self.m.toast?.message == "3 items from Studio Mac · copied, ready to paste" }
        XCTAssertEqual(pb.numberOfItems, 2)
    }

    func testSettingOffOnlyToasts() async throws {
        // Case: the Settings switch turned off; the pasteboard holds "before"; one video arrives.
        // Expected: pasteboard unchanged; toast "Video from Studio Mac is in History"; the setting is stored in the core.
        m.updateSettings { $0.sentToClipboard = false }
        await AppTest.eventually("stored") { await self.phone.settings().sentToClipboard == false }
        pb.string = "before"
        _ = try await mac.sendItems(to: phone.deviceId, items: [SendItem(kind: .video, name: "v.mov", fileURL: file("v.mov", Data(count: 10)))], progress: nil)
        await AppTest.eventually("toast") { self.m.toast?.message == "Video from Studio Mac is in History" }
        XCTAssertEqual(pb.string, "before")
    }

    func testHistoryRowOfASentFileHasNoExpiry() {
        // Case: a sent, downloaded file with expiry 1970. Expected: "Just now · From Studio Mac" (no "Here until").
        let c = HistoryClip(id: "s", kind: .file, text: "a.pdf", sourceApp: nil, copiedAt: Date(), byteSize: 1, storedAs: "",
                            pinned: false, sourceMissing: false, favorited: false, fromDevice: "Studio Mac",
                            receivedFile: ReceivedFile(requested: true, downloaded: true, expiresAt: Date(timeIntervalSince1970: 0)), sent: true)
        XCTAssertEqual(HistoryRow(clip: c, onStar: {}, onCopy: {}).meta, "Just now · From Studio Mac")
    }

    func testKitIsWrittenOnStartAndDeletedWhenLeaving() async throws {
        // Case: the app started in a group with the Mac. Expected: the kit is stored.
        await AppTest.eventually("kit written") { self.kits.read() != nil }
        let expected = try await phone.sendKit()
        XCTAssertEqual(kits.read(), expected)
        // Case: this iPhone leaves the group (membersChanged). Expected: the kit is deleted.
        try await phone.leaveGroup()
        await AppTest.eventually("kit deleted") { self.kits.read() == nil }
    }

    func testKitIsDeletedWhenThisPhoneIsRemoved() async throws {
        // Case: the Mac removes this iPhone. Expected: removedFromGroup → the kit is deleted.
        await AppTest.eventually("kit written") { self.kits.read() != nil }
        try await mac.removeMember(deviceId: phone.deviceId)
        await AppTest.eventually("kit deleted") { self.kits.read() == nil }
    }

    func testKitSignatureFollowsMembership() {
        // Expected: empty without a group or when removed; changes when a member's name changes.
        XCTAssertEqual(AppModel.kitSignature(nil), "")
        let a = GroupState(hasGroup: true, members: [DeviceInfo(id: "1", name: "Mac", kind: .mac, isThisDevice: false, online: true, status: "", favoriteCount: nil)],
                           passwordChangeRecommended: false, removedFromGroup: false)
        var b = a; b.members[0].name = "Studio Mac"
        var r = a; r.removedFromGroup = true
        XCTAssertEqual(AppModel.kitSignature(a), "1=Mac")
        XCTAssertNotEqual(AppModel.kitSignature(a), AppModel.kitSignature(b))
        XCTAssertEqual(AppModel.kitSignature(r), "")
    }

    func testPhoneSendsToTheMacFromTheApp() async throws {
        // Case: the app's core sends to the Mac (an Android-style send from a running app).
        // Expected: the Mac is the only target; sent; the Mac's History has it as sent "From iPhone 17".
        let t = try await phone.sendTargets()
        XCTAssertEqual(t.map(\.name), ["Studio Mac"])
        let out = try await phone.sendItems(to: mac.deviceId, items: [SendItem(kind: .text, text: "to mac")], progress: nil)
        XCTAssertEqual(out, .sent(stored: 1, failed: 0))
        let h = try await mac.history(search: "")
        XCTAssertEqual(h.first?.fromDevice, "iPhone 17")
        XCTAssertEqual(h.first?.sent, true)
    }
}
