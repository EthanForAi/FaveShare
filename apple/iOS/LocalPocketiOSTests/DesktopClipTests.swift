import XCTest
import UIKit
import UniformTypeIdentifiers
import LocalPocketKit
import LocalPocketInbox
import LocalPocketPlatform
@testable import LocalPocketiOS

/// What I copy on my computer lands on this iPhone's clipboard when FaveShare opens. The core
/// decides which clip (MockCore answers what each test sets); the app arms on open and stays armed
/// while open, asks on arming and on History changes, writes the named test pasteboard, marks it applied.
@MainActor
final class DesktopClipAppTests: XCTestCase {
    private var mac: MockCore!
    private var phone: MockCore!
    private var m: AppModel!
    private var pb: UIPasteboard!
    private var defaults: UserDefaults!

    override func setUp() async throws {
        phone = MockCore(deviceName: "iPhone 17", kind: .iphone, seed: false)
        mac = MockCore(deviceName: "Studio Mac", kind: .mac, seed: false)
        MockCore.link(phone, mac)
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("lp-app-\(UUID().uuidString)")
        let coordinator = SyncCoordinator(core: CoreAdapter(phone), monitor: StubMonitor(allowed: true), advertiser: StubAdvertiser(), browser: StubBrowser())
        // The clipboard check on open runs here too, but only on the named test pasteboard.
        m = AppModel(core: phone, coordinator: coordinator, group: AppGroup(root: root),
                     launch: AppTest.launch { $0.noClipboardCheck = false }, sendKitStore: MemorySendKitStore())
        pb = UIPasteboard(name: UIPasteboard.Name("lp-test-\(UUID().uuidString)"), create: true)
        defaults = UserDefaults(suiteName: "lp-pb-\(UUID().uuidString)")!
        m.pasteboard = pb
        m.pasteboardDefaults = defaults
        await m.start()
        // Whatever the named pasteboard starts with counts as already seen.
        ClipboardReader.markOwnWrite(pb, defaults: defaults)
    }

    override func tearDown() async throws {
        if let pb { UIPasteboard.remove(withName: pb.name) }
    }

    private func clip(_ id: String, _ kind: FavoriteKind, _ text: String, mime: String? = nil, bytes: Int64 = 10) -> HistoryClip {
        HistoryClip(id: id, kind: kind, text: text, sourceApp: nil, copiedAt: Date(timeIntervalSince1970: 1_000), byteSize: bytes,
                    storedAs: "", pinned: false, sourceMissing: false, favorited: false, fromDevice: "Studio Mac", mime: mime)
    }

    private func file(_ name: String, _ data: Data) -> URL {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("lp-dc-\(UUID().uuidString)")
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let u = dir.appendingPathComponent(name)
        try? data.write(to: u)
        return u
    }

    private var png: Data {
        UIGraphicsImageRenderer(size: CGSize(width: 4, height: 4)).image { $0.fill(CGRect(x: 0, y: 0, width: 4, height: 4)) }.pngData()!
    }

    /// The History clips the phone's own clipboard check recorded (none come from the mock answer).
    private func ownClips() async throws -> [HistoryClip] {
        try await phone.history(search: "").filter { $0.fromDevice == nil }
    }

    // MARK: Text, link

    func testTextGoesOnTheClipboardOnOpenAndIsNotRecaptured() async throws {
        // Case: the Mac's newest copy is a text; the app opens.
        // Expected: pasteboard string "Gate code 4711"; marked applied once (["t1"]); toast
        // "Text from Studio Mac · copied, ready to paste"; still armed; the next open's clipboard check
        // records nothing (own write), and the core is not asked to write again.
        phone.desktopClipAnswer = DesktopClip(clip: clip("t1", .text, "Gate code 4711"), action: .text)
        await m.didBecomeActive()
        XCTAssertEqual(pb.string, "Gate code 4711")
        XCTAssertEqual(phone.appliedDesktopClips, ["t1"])
        XCTAssertEqual(m.toast?.message, "Text from Studio Mac · copied, ready to paste")
        XCTAssertTrue(m.desktopClipArmed, "stays armed: a later copy on the Mac lands too")
        XCTAssertNil(ClipboardReader.readIfChanged(pb, defaults: defaults))
        let count = pb.changeCount
        await m.didBecomeActive()
        XCTAssertEqual(pb.changeCount, count, "never written twice")
        XCTAssertEqual(phone.appliedDesktopClips, ["t1"])
        let own = try await ownClips()
        XCTAssertEqual(own.count, 0, "not recorded again as a new History clip")
    }

    func testLinkGoesOnAsAURL() async {
        // Case: a link. Expected: pasteboard URL https://example.com/p and string the same.
        phone.desktopClipAnswer = DesktopClip(clip: clip("l1", .link, "https://example.com/p"), action: .text)
        await m.didBecomeActive()
        XCTAssertEqual(pb.url, URL(string: "https://example.com/p"))
        XCTAssertEqual(pb.string, "https://example.com/p")
        XCTAssertEqual(phone.appliedDesktopClips, ["l1"])
    }

    func testCodeGoesOnAsText() async {
        // Case: a code clip. Expected: the exact text as a string, no URL.
        phone.desktopClipAnswer = DesktopClip(clip: clip("c1", .code, "let x = 1"), action: .text)
        await m.didBecomeActive()
        XCTAssertEqual(pb.string, "let x = 1")
        XCTAssertFalse(pb.hasURLs)
    }

    // MARK: Files

    func testImageGoesOnAsAnImage() async {
        // Case: a ready PNG "Shot.png". Expected: the pasteboard holds public.png data (the same
        // bytes); marked applied; no own-write recapture.
        let data = png
        phone.desktopClipAnswer = DesktopClip(clip: clip("i1", .image, "Shot.png", mime: "image/png", bytes: Int64(data.count)),
                                              action: .ready(file("Shot.png", data)))
        await m.didBecomeActive()
        XCTAssertTrue(pb.contains(pasteboardTypes: [UTType.png.identifier]))
        XCTAssertEqual(pb.data(forPasteboardType: UTType.png.identifier), data)
        XCTAssertTrue(pb.hasImages)
        XCTAssertEqual(phone.appliedDesktopClips, ["i1"])
        XCTAssertNil(ClipboardReader.readIfChanged(pb, defaults: defaults), "own write is not recorded again")
    }

    func testJpegGoesOnAsJpeg() async {
        // Case: a ready JPEG. Expected: public.jpeg on the pasteboard.
        let img = UIGraphicsImageRenderer(size: CGSize(width: 4, height: 4)).image { $0.fill(CGRect(x: 0, y: 0, width: 4, height: 4)) }
        let jpeg = img.jpegData(compressionQuality: 0.9)!
        phone.desktopClipAnswer = DesktopClip(clip: clip("j1", .image, "Photo.jpg", mime: "image/jpeg"), action: .ready(file("Photo.jpg", jpeg)))
        await m.didBecomeActive()
        XCTAssertTrue(pb.contains(pasteboardTypes: [UTType.jpeg.identifier]))
        XCTAssertEqual(phone.appliedDesktopClips, ["j1"])
    }

    func testVideoGoesOnAsAMovie() async {
        // Case: a ready QuickTime video "Clip.mov". Expected: com.apple.quicktime-movie and
        // public.mpeg-4 data on the pasteboard (what Send to … writes), both the file's bytes.
        var bytes = Data([0, 0, 0, 20]); bytes += Data("ftypqt  ".utf8); bytes += Data(count: 20)
        phone.desktopClipAnswer = DesktopClip(clip: clip("v1", .video, "Clip.mov", mime: "video/quicktime"), action: .ready(file("Clip.mov", bytes)))
        await m.didBecomeActive()
        XCTAssertEqual(pb.data(forPasteboardType: UTType.quickTimeMovie.identifier), bytes)
        XCTAssertEqual(pb.data(forPasteboardType: UTType.mpeg4Movie.identifier), bytes)
        XCTAssertEqual(phone.appliedDesktopClips, ["v1"])
        XCTAssertEqual(m.toast?.message, "Video from Studio Mac · copied, ready to paste")
    }

    func testPdfGoesOnAsAFileWithItsName() async {
        // Case: a ready PDF "Tickets.pdf". Expected: one pasteboard item of type com.adobe.pdf;
        // marked applied.
        let u = file("Tickets.pdf", Data("%PDF-1.4\n%%EOF".utf8))
        phone.desktopClipAnswer = DesktopClip(clip: clip("p1", .file, "Tickets.pdf", mime: "application/pdf"), action: .ready(u))
        await m.didBecomeActive()
        XCTAssertEqual(pb.numberOfItems, 1)
        XCTAssertTrue(pb.contains(pasteboardTypes: [UTType.pdf.identifier]), "\(pb.types)")
        XCTAssertEqual(phone.appliedDesktopClips, ["p1"])
    }

    func testMissingFileWritesNothingAndIsNotApplied() async {
        // Case: ready, but the file is gone. Expected: pasteboard unchanged ("before"), not
        // marked applied, still armed (a later History change may bring it).
        pb.string = "before"
        ClipboardReader.markOwnWrite(pb, defaults: defaults)
        phone.desktopClipAnswer = DesktopClip(clip: clip("x1", .file, "Gone.pdf"), action: .ready(URL(fileURLWithPath: "/nonexistent/Gone.pdf")))
        await m.didBecomeActive()
        XCTAssertEqual(pb.string, "before")
        XCTAssertEqual(phone.appliedDesktopClips, [])
        XCTAssertTrue(m.desktopClipArmed)
    }

    // MARK: Setting, too big, downloading

    func testSettingOffWritesNothing() async throws {
        // Case: the Settings switch off (stored in the core); a text is waiting.
        // Expected: pasteboard unchanged ("before"); nothing applied; no "Copied" toast.
        m.updateSettings { $0.desktopClipToClipboard = false }
        await AppTest.eventually("stored") { await self.phone.settings().desktopClipToClipboard == false }
        pb.string = "before"
        ClipboardReader.markOwnWrite(pb, defaults: defaults)
        phone.desktopClipAnswer = DesktopClip(clip: clip("t1", .text, "secret"), action: .text)
        await m.didBecomeActive()
        XCTAssertEqual(pb.string, "before")
        XCTAssertEqual(phone.appliedDesktopClips, [])
        XCTAssertNotEqual(m.toast?.message, "Text from Studio Mac · copied, ready to paste")
    }

    func testClipboardSharingOffWritesNothing() async throws {
        // Case: clipboard sharing off. Expected: nothing written or applied.
        m.updateSettings { $0.clipboardSync = false }
        await AppTest.eventually("stored") { await self.phone.settings().clipboardSync == false }
        pb.string = "before"
        ClipboardReader.markOwnWrite(pb, defaults: defaults)
        phone.desktopClipAnswer = DesktopClip(clip: clip("t1", .text, "x"), action: .text)
        await m.didBecomeActive()
        XCTAssertEqual(pb.string, "before")
        XCTAssertEqual(phone.appliedDesktopClips, [])
    }

    func testTooBigShowsAHintMarksAppliedWritesNothing() async {
        // Case: a 900 MB video, too big. Expected: toast "What you copied on Studio Mac is too big to get automatically.
        // Download it in History."; marked applied; pasteboard unchanged; still armed;
        // the next open shows nothing again.
        pb.string = "before"
        ClipboardReader.markOwnWrite(pb, defaults: defaults)
        phone.desktopClipAnswer = DesktopClip(clip: clip("b1", .video, "Big.mov", bytes: 900_000_000), action: .tooBig)
        await m.didBecomeActive()
        XCTAssertEqual(m.toast?.message, "What you copied on Studio Mac is too big to get automatically. Download it in History.")
        XCTAssertEqual(phone.appliedDesktopClips, ["b1"])
        XCTAssertEqual(pb.string, "before")
        XCTAssertTrue(m.desktopClipArmed)
        m.toast = nil
        await m.didBecomeActive()
        XCTAssertNil(m.toast)
        XCTAssertEqual(phone.appliedDesktopClips, ["b1"])
    }

    func testDownloadingThenHistoryChangeWritesOnce() async {
        // Case: an image still downloading on open; then the download finishes (History change).
        // Expected: at first nothing written, nothing applied, toast "Getting what you copied on
        // Studio Mac…", still armed; after the change: the PNG is on the pasteboard, applied once;
        // more History changes write nothing more.
        pb.string = "before"
        ClipboardReader.markOwnWrite(pb, defaults: defaults)
        let c = clip("d1", .image, "Shot.png", mime: "image/png")
        phone.desktopClipAnswer = DesktopClip(clip: c, action: .downloading)
        await m.didBecomeActive()
        XCTAssertEqual(pb.string, "before")
        XCTAssertEqual(phone.appliedDesktopClips, [])
        XCTAssertEqual(m.toast?.message, "Getting what you copied on Studio Mac…")
        XCTAssertTrue(m.desktopClipArmed)
        // A History change while still downloading: no second "Getting" toast, nothing written.
        m.toast = nil
        phone.simulateHistoryChanged()
        await AppTest.eventually("asked again") { self.phone.desktopClipAsks >= 2 }
        await AppTest.settle()
        XCTAssertNil(m.toast)
        XCTAssertEqual(pb.string, "before")
        phone.desktopClipAnswer = DesktopClip(clip: c, action: .ready(file("Shot.png", png)))
        phone.simulateHistoryChanged()
        await AppTest.eventually("written") { self.phone.appliedDesktopClips == ["d1"] }
        XCTAssertTrue(pb.contains(pasteboardTypes: [UTType.png.identifier]))
        XCTAssertEqual(m.toast?.message, "Photo from Studio Mac · copied, ready to paste")
        let count = pb.changeCount
        phone.simulateHistoryChanged()
        phone.simulateHistoryChanged()
        await AppTest.settle()
        XCTAssertEqual(pb.changeCount, count)
        XCTAssertEqual(phone.appliedDesktopClips, ["d1"])
    }

    func testDownloadingThenBackgroundStopsAsking() async {
        // Case: downloading on open, then the app goes to the background before it finishes.
        // Expected: disarmed; a History change afterwards writes nothing and asks nothing.
        pb.string = "before"
        ClipboardReader.markOwnWrite(pb, defaults: defaults)
        let c = clip("d2", .file, "A.pdf")
        phone.desktopClipAnswer = DesktopClip(clip: c, action: .downloading)
        await m.didBecomeActive()
        m.didEnterBackground()
        XCTAssertFalse(m.desktopClipArmed)
        let asks = phone.desktopClipAsks
        phone.desktopClipAnswer = DesktopClip(clip: c, action: .ready(file("A.pdf", Data("a".utf8))))
        phone.simulateHistoryChanged()
        await AppTest.settle()
        XCTAssertEqual(phone.desktopClipAsks, asks)
        XCTAssertEqual(pb.string, "before")
        XCTAssertEqual(phone.appliedDesktopClips, [])
    }

    func testWindowExpiryDisarms() async throws {
        // Case: a 0.2 s window; nothing waiting on open; a clip shows up after the window.
        // Expected: armed right after opening, disarmed after 0.2 s; the later History change is
        // not acted on (nothing written, not applied).
        m.desktopClipWindow = 0.2
        await m.didBecomeActive()
        XCTAssertTrue(m.desktopClipArmed)
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertFalse(m.desktopClipArmed)
        pb.string = "before"
        ClipboardReader.markOwnWrite(pb, defaults: defaults)
        phone.desktopClipAnswer = DesktopClip(clip: clip("late", .text, "late"), action: .text)
        phone.simulateHistoryChanged()
        await AppTest.settle()
        XCTAssertEqual(pb.string, "before")
        XCTAssertEqual(phone.appliedDesktopClips, [])
    }

    func testCopiesOnTheMacWhileTheAppStaysOpenEachLand() async {
        // Case: the app opens with nothing waiting (default window: the whole time it is open);
        // the Mac copies "Gate B12", it arrives by sync; then the Mac copies "Seat 14C".
        // Expected: no window by default; each lands on the pasteboard in turn with the toast
        // "Text from Studio Mac · copied, ready to paste"; applied ["live1", "live2"]; still armed.
        XCTAssertNil(m.desktopClipWindow)
        await m.didBecomeActive()
        phone.desktopClipAnswer = DesktopClip(clip: clip("live1", .text, "Gate B12"), action: .text)
        phone.simulateHistoryChanged()
        await AppTest.eventually("first written") { self.pb.string == "Gate B12" }
        XCTAssertEqual(m.toast?.message, "Text from Studio Mac · copied, ready to paste")
        phone.desktopClipAnswer = DesktopClip(clip: clip("live2", .text, "Seat 14C"), action: .text)
        phone.simulateHistoryChanged()
        await AppTest.eventually("second written") { self.pb.string == "Seat 14C" }
        XCTAssertEqual(phone.appliedDesktopClips, ["live1", "live2"])
        XCTAssertTrue(m.desktopClipArmed)
    }

    func testClipArrivingWhileArmedIsWritten() async {
        // Case: nothing on open; the Mac's copy arrives by sync a moment later (History change).
        // Expected: written then, applied once.
        await m.didBecomeActive()
        XCTAssertTrue(m.desktopClipArmed)
        phone.desktopClipAnswer = DesktopClip(clip: clip("s1", .text, "arrived"), action: .text)
        phone.simulateHistoryChanged()
        await AppTest.eventually("written") { self.pb.string == "arrived" }
        XCTAssertEqual(phone.appliedDesktopClips, ["s1"])
    }

    // MARK: Ordering and Send to …

    func testPhoneCopyIsRecordedBeforeTheFirstAsk() async throws {
        // Case: the phone's own clipboard holds a new copy "phone copy" when the app opens; the core
        // answers nothing (it saw the phone copy as newer).
        // Expected: the phone copy is in History before the core is asked (asked once, after
        // it); the pasteboard still holds "phone copy".
        pb.string = "phone copy"
        await m.didBecomeActive()
        let own = try await ownClips()
        XCTAssertEqual(own.map(\.text), ["phone copy"])
        XCTAssertEqual(phone.desktopClipAsks, 1)
        XCTAssertEqual(pb.string, "phone copy")
    }

    func testSendToArrivalWhileArmedIsNotOverwritten() async throws {
        // Case: armed with nothing waiting; the Mac sends a text with Send to … (the core then
        // never offers an older computer copy, so it answers nil).
        // Expected: the sent text is on the pasteboard and stays; the History change was asked
        // about (asks ≥ 2) but nothing applied.
        await m.didBecomeActive()
        _ = try await mac.sendItems(to: phone.deviceId, items: [SendItem(kind: .text, text: "sent on purpose")], progress: nil)
        await AppTest.eventually("sent written") { self.pb.string == "sent on purpose" }
        await AppTest.eventually("asked on the History change") { self.phone.desktopClipAsks >= 2 }
        await AppTest.settle()
        XCTAssertEqual(pb.string, "sent on purpose")
        XCTAssertEqual(phone.appliedDesktopClips, [])
    }

    // MARK: Settings screen

    func testSettingDefaultsOnAndIsStored() async {
        // Case: a new phone; the switch turned off and on. Expected: on by default; the core follows.
        XCTAssertTrue(m.settings.desktopClipToClipboard)
        m.updateSettings { $0.desktopClipToClipboard = false }
        await AppTest.eventually("off") { await self.phone.settings().desktopClipToClipboard == false }
        m.updateSettings { $0.desktopClipToClipboard = true }
        await AppTest.eventually("on") { await self.phone.settings().desktopClipToClipboard == true }
    }
}
