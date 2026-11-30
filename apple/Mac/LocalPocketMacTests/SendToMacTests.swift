import XCTest
import AppKit
import LocalPocketKit
@testable import LocalPocketMac

/// "Send to …" arriving on the Mac (docs/protocol-send.md §8): History refresh, the clipboard
/// rule on a private pasteboard, the toast, the setting, History rows, and no re-capture.
@MainActor
final class SendToMacTests: XCTestCase {
    private var phone: MockCore!
    private var mac: MockCore!
    private var env: AppEnvironment!
    private var pb: NSPasteboard { env.history.pasteboard }

    override func setUp() async throws {
        phone = MockCore(deviceName: "iPhone 17", kind: .iphone, seed: false)
        mac = MockCore(deviceName: "Studio Mac", kind: .mac, seed: false)
        MockCore.link(phone, mac)
        env = startedEnv(mac)
        await settle()
    }

    override func tearDown() async throws {
        pb.releaseGlobally()
        env = nil
    }

    private func tempFile(_ name: String, _ data: Data) -> URL {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("lp-send-\(UUID().uuidString)")
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let u = dir.appendingPathComponent(name)
        try? data.write(to: u)
        return u
    }

    private func send(_ items: [SendItem]) async throws {
        let out = try await phone.sendItems(to: mac.deviceId, items: items, progress: nil)
        XCTAssertEqual(out, .sent(stored: items.count, failed: 0))
    }

    private func fileURLs() -> [URL] {
        (pb.pasteboardItems ?? []).compactMap { $0.string(forType: .fileURL).flatMap(URL.init(string:)) }
    }

    func test_single_link_is_copied_as_a_link_with_toast() async throws {
        // Case: one link sent from the iPhone, setting on (default).
        // Expected: History shows it; the pasteboard holds the link (.string and .URL), marked as
        // FaveShare's own write; toast "Link from iPhone 17 · copied, ready to paste".
        try await send([SendItem(kind: .link, text: "https://example.com/a")])
        await waitUntil("toast") { self.env.toasts.current?.message == "Link from iPhone 17 · copied, ready to paste" }
        XCTAssertEqual(pb.string(forType: .string), "https://example.com/a")
        XCTAssertEqual(pb.string(forType: .URL), "https://example.com/a")
        XCTAssertTrue(pb.types?.contains(ClipboardReader.ownWriteType) ?? false)
        XCTAssertTrue(PasteboardWriter.holdsOwnWrite(pb))
        XCTAssertEqual(env.history.clips.first?.text, "https://example.com/a")
        XCTAssertEqual(env.history.clips.first?.sent, true)
    }

    func test_texts_are_joined_with_newlines() async throws {
        // Case: a text, a link and code. Expected: "a\nhttps://b\nc" as plain text (no .URL), toast "3 items…".
        try await send([SendItem(kind: .text, text: "a"), SendItem(kind: .link, text: "https://b"), SendItem(kind: .code, text: "c")])
        await waitUntil("toast") { self.env.toasts.current?.message == "3 items from iPhone 17 · copied, ready to paste" }
        XCTAssertEqual(pb.string(forType: .string), "a\nhttps://b\nc")
        XCTAssertNil(pb.string(forType: .URL))
    }

    func test_one_picture_is_the_image_and_its_file() async throws {
        // Case: exactly one PNG. Expected: one pasteboard item with the PNG data and its file URL
        // named "Beach.png"; toast "Photo from iPhone 17 · copied, ready to paste".
        let png = pngData(4, 4)
        try await send([SendItem(kind: .image, name: "Beach.png", mime: "image/png", fileURL: tempFile("Beach.png", png))])
        await waitUntil("toast") { self.env.toasts.current?.message == "Photo from iPhone 17 · copied, ready to paste" }
        XCTAssertEqual(pb.pasteboardItems?.count, 1)
        XCTAssertEqual(pb.data(forType: .png), png)
        XCTAssertEqual(fileURLs().map(\.lastPathComponent), ["Beach.png"])
    }

    func test_mixed_items_copy_only_the_files() async throws {
        // Case: a picture, a text and a PDF. Expected: two file URLs (picture, PDF in order), the text
        // left out (it is in History); toast "3 items…".
        try await send([SendItem(kind: .image, name: "A.png", fileURL: tempFile("A.png", pngData())),
                        SendItem(kind: .text, text: "note"),
                        SendItem(kind: .file, name: "B.pdf", fileURL: tempFile("B.pdf", Data("pdf".utf8)))])
        await waitUntil("toast") { self.env.toasts.current?.message == "3 items from iPhone 17 · copied, ready to paste" }
        XCTAssertEqual(fileURLs().map(\.lastPathComponent), ["A.png", "B.pdf"])
        XCTAssertNotEqual(pb.string(forType: .string), "note")
    }

    func test_setting_off_leaves_the_clipboard_alone() async throws {
        // Case: the setting is off and the pasteboard holds "before". One video, then two texts.
        // Expected: pasteboard unchanged; toasts "Video from iPhone 17 is in History" then
        // "2 items from iPhone 17 are in History"; the items are in History.
        await env.settings.update { $0.sentToClipboard = false }
        pb.clearContents(); pb.setString("before", forType: .string)
        try await send([SendItem(kind: .video, name: "Clip.mov", fileURL: tempFile("Clip.mov", Data(count: 64)))])
        await waitUntil("toast 1") { self.env.toasts.current?.message == "Video from iPhone 17 is in History" }
        try await send([SendItem(kind: .text, text: "x"), SendItem(kind: .text, text: "y")])
        await waitUntil("toast 2") { self.env.toasts.current?.message == "2 items from iPhone 17 are in History" }
        XCTAssertEqual(pb.string(forType: .string), "before")
        await waitUntil("history") { self.env.history.clips.filter(\.sent).count == 3 }
    }

    func test_history_off_on_the_mac_refuses_and_shows_nothing() async throws {
        // Case: History off on the Mac. Expected: the phone gets refused historyOff; no toast; History empty.
        await env.settings.update { $0.historyEnabled = false }
        let out = try await phone.sendItems(to: mac.deviceId, items: [SendItem(kind: .text, text: "x")], progress: nil)
        XCTAssertEqual(out, .refused(.historyOff, neededBytes: 0))
        await settle()
        XCTAssertNil(env.toasts.current)
        XCTAssertEqual(env.history.clips.count, 0)
    }

    func test_sent_item_is_not_recaptured_by_the_clipboard_monitor() async throws {
        // Case: a clipboard monitor running on the same pasteboard; a text is sent, then the user copies "marker".
        // Expected: the monitor records only "marker" (FaveShare's own write is skipped), so History
        // gains no second clip for the sent text.
        var recorded: [NewClip] = []
        let monitor = ClipboardMonitor(pasteboard: pb, settings: { CoreSettings() }, record: { recorded.append($0) })
        monitor.assumeConsent = true
        monitor.interval = 0.03
        monitor.start()
        defer { monitor.stop() }
        try await send([SendItem(kind: .text, text: "sent text")])
        await waitUntil("copied") { self.pb.string(forType: .string) == "sent text" }
        await settle(150)
        pb.clearContents(); pb.setString("marker", forType: .string)
        await waitUntil("marker") { !recorded.isEmpty }
        let texts = recorded.compactMap { c -> String? in if case .text(let t) = c.content { return t }; return nil }
        XCTAssertEqual(texts, ["marker"])
        let h = try await mac.history(search: "sent text")
        XCTAssertEqual(h.count, 1)
    }

    func test_rows_of_sent_items_have_no_expiry_and_actions_work() async throws {
        // Case: a sent 2 KB PDF. Expected: subtitle "Just now · From iPhone 17 · 2 KB" (no "Here until"),
        // storage line the size, Show in Finder applies, Copy puts the file on the pasteboard, Save to
        // Favorites makes a favorite and stars the row, Remove deletes it.
        try await send([SendItem(kind: .file, name: "Doc.pdf", fileURL: tempFile("Doc.pdf", Data(count: 2000)))])
        await waitUntil("row") { self.env.history.clips.first?.sent == true }
        let c = env.history.clips[0]
        let size = ByteCountFormatter.string(fromByteCount: 2000, countStyle: .file)
        XCTAssertEqual(HistoryModel.subtitle(c, now: c.copiedAt), "Just now · From iPhone 17 · \(size)")
        XCTAssertEqual(HistoryModel.storageLine(c), size)
        XCTAssertTrue(HistoryModel.canShowInFinder(c))
        pb.clearContents()
        await env.history.copy(c)
        XCTAssertEqual(fileURLs().map(\.lastPathComponent), ["Doc.pdf"])
        let r = try await mac.favoriteFromHistory(clipId: c.id)
        XCTAssertFalse(r.favoriteId.isEmpty)
        try await mac.removeClips(ids: [c.id])
        let h = try await mac.history(search: "")
        XCTAssertEqual(h.count, 0)
    }

    func test_subtitle_of_a_sent_text_and_a_sent_file_without_size() {
        // Case: hand-built sent rows. Expected: no size for text, no expiry for either.
        let now = Date()
        let t = HistoryClip(id: "t", kind: .text, text: "hi", sourceApp: nil, copiedAt: now, byteSize: 2, storedAs: "Text · 2 characters",
                            pinned: false, sourceMissing: false, favorited: false, fromDevice: "Pixel", sent: true)
        let f = HistoryClip(id: "f", kind: .file, text: "a.zip", sourceApp: nil, copiedAt: now, byteSize: nil, storedAs: "x",
                            pinned: false, sourceMissing: false, favorited: false, fromDevice: "Pixel",
                            receivedFile: ReceivedFile(requested: true, downloaded: true, expiresAt: Date(timeIntervalSince1970: 0)), sent: true)
        XCTAssertEqual(HistoryModel.subtitle(t, now: now), "Just now · From Pixel")
        XCTAssertEqual(HistoryModel.subtitle(f, now: now), "Just now · From Pixel")
        XCTAssertEqual(HistoryModel.storageLine(f), "")
    }

    func test_setting_switch_round_trips() async {
        // Case: the Settings switch is turned off then on. Expected: the core's setting follows (default on).
        XCTAssertTrue(env.settings.settings.sentToClipboard)
        await env.settings.update { $0.sentToClipboard = false }
        let off = await mac.settings().sentToClipboard
        XCTAssertFalse(off)
        await env.settings.update { $0.sentToClipboard = true }
        let on = await mac.settings().sentToClipboard
        XCTAssertTrue(on)
    }
}
