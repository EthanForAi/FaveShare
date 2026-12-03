import XCTest
import AppKit
import LocalPocketKit
@testable import LocalPocketMac

/// Several items sent to the Mac go on the clipboard as one batch (docs/batch-clipboard.md):
/// every file in one paste, files only, names unique, the core told which clipboard change is
/// its own and when the clipboard changes after it; History's Copy uses a batch too.
@MainActor
final class BatchClipboardMacTests: XCTestCase {
    private var phone: MockCore!
    private var mac: MockCore!
    private var env: AppEnvironment!
    private var pb: NSPasteboard { env.history.pasteboard }

    override func setUp() async throws {
        phone = MockCore(deviceName: "iPhone 17", kind: .iphone, seed: false)
        mac = MockCore(deviceName: "Studio Mac", kind: .mac, seed: false)
        MockCore.link(phone, mac)
        env = startedEnv(mac)
        env.clipboard.interval = 0.03
        env.clipboard.stop()
        env.clipboard.start()
        await settle()
    }

    override func tearDown() async throws {
        env.clipboard.stop()
        pb.releaseGlobally()
        env = nil
    }

    private func tempFile(_ name: String, _ data: Data) -> URL {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("lp-batch-\(UUID().uuidString)")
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

    /// 2 photos + 3 documents + 1 video, and a note.
    private func sixAndANote() -> [SendItem] {
        [SendItem(kind: .image, name: "Beach.png", mime: "image/png", fileURL: tempFile("Beach.png", pngData(3, 3))),
         SendItem(kind: .image, name: "Kids.png", mime: "image/png", fileURL: tempFile("Kids.png", pngData(4, 4))),
         SendItem(kind: .file, name: "Lease.pdf", fileURL: tempFile("Lease.pdf", Data("%PDF".utf8))),
         SendItem(kind: .file, name: "预算 表.xlsx", fileURL: tempFile("预算 表.xlsx", Data("xlsx".utf8))),
         SendItem(kind: .file, name: "Notes.txt", fileURL: tempFile("Notes.txt", Data("notes".utf8))),
         SendItem(kind: .video, name: "Party.mov", fileURL: tempFile("Party.mov", Data(repeating: 7, count: 50_000))),
         SendItem(kind: .text, text: "Dinner at 7")]
    }

    func test_six_mixed_files_are_one_paste_of_files_only() async throws {
        // Case: 2 photos + 3 documents + 1 video + 1 note sent from the iPhone; setting on.
        // Expected: toast "7 items from iPhone 17 · copied, ready to paste"; 6 pasteboard items in the
        // order sent, each a file URL under its real name with the sent bytes, none with image data
        // (no PNG, no TIFF), all marked as FaveShare's own write; the core got the batch of 6 and the
        // pasteboard's change count right after the write; History has 7 rows (nothing re-captured).
        let items = sixAndANote()
        try await send(items)
        await waitUntil("toast") { self.env.toasts.current?.message == "7 items from iPhone 17 · copied, ready to paste" }
        XCTAssertEqual(fileURLs().map(\.lastPathComponent), ["Beach.png", "Kids.png", "Lease.pdf", "预算 表.xlsx", "Notes.txt", "Party.mov"])
        XCTAssertEqual(pb.pasteboardItems?.count, 6)
        for item in pb.pasteboardItems ?? [] {
            XCTAssertNil(item.data(forType: .png))
            XCTAssertNil(item.data(forType: .tiff))
            XCTAssertTrue(item.types.contains(ClipboardReader.ownWriteType))
        }
        for (u, i) in zip(fileURLs(), items) {
            XCTAssertEqual(try Data(contentsOf: u), try Data(contentsOf: i.fileURL!))
        }
        XCTAssertTrue(mac.clipboardLog.contains("batch 6"), "\(mac.clipboardLog)")
        XCTAssertTrue(mac.clipboardLog.contains("written \(pb.changeCount)"), "\(mac.clipboardLog)")
        XCTAssertEqual(mac.clipboardBatch?.files.count, 6)
        XCTAssertEqual(mac.clipboardBatch?.replaced, false)
        await settle(200)
        XCTAssertEqual(env.history.clips.count, 7)
        XCTAssertEqual(mac.clipboardBatch?.replaced, false, "our own write is not a change")
        // Our own write is never reported as a change, so it can't race the write's own report.
        XCTAssertFalse(mac.clipboardLog.contains("changed \(pb.changeCount)"), "\(mac.clipboardLog)")
    }

    func test_the_next_copy_tells_the_core_the_batch_left_the_clipboard() async throws {
        // Case: a batch of two files is on the pasteboard; another app copies text.
        // Expected: the core hears the new change count (different from the write's) and marks the
        // batch replaced; the files are still there right away (the core deletes them 15 min later).
        try await send([SendItem(kind: .file, name: "A.pdf", fileURL: tempFile("A.pdf", Data("a".utf8))),
                        SendItem(kind: .file, name: "B.pdf", fileURL: tempFile("B.pdf", Data("b".utf8)))])
        await waitUntil("batch") { self.mac.clipboardBatch?.change != nil }
        let files = mac.clipboardBatch!.files
        pb.clearContents()
        pb.setString("copied elsewhere", forType: .string)
        let count = pb.changeCount
        await waitUntil("changed") { self.mac.clipboardLog.contains("changed \(count)") }
        XCTAssertEqual(mac.clipboardBatch?.replaced, true)
        XCTAssertTrue(files.allSatisfy { FileManager.default.fileExists(atPath: $0.url.path) })
    }

    func test_a_change_is_reported_while_history_is_paused() async throws {
        // Case: History off (the monitor reads nothing), a batch was written earlier, another app copies.
        // Expected: the change still reaches the core (no content read needed), the batch is replaced,
        // nothing is recorded in History.
        try await send([SendItem(kind: .file, name: "A.pdf", fileURL: tempFile("A.pdf", Data("a".utf8))),
                        SendItem(kind: .file, name: "B.pdf", fileURL: tempFile("B.pdf", Data("b".utf8)))])
        await waitUntil("batch") { self.mac.clipboardBatch?.change != nil }
        await env.settings.update { $0.historyEnabled = false }
        await waitUntil("paused") { self.env.clipboard.access == .paused }
        let rows = env.history.clips.count
        pb.clearContents()
        pb.setString("while paused", forType: .string)
        await waitUntil("replaced") { self.mac.clipboardBatch?.replaced == true }
        XCTAssertEqual(env.history.clips.count, rows)
    }

    func test_start_reports_the_current_count() async {
        // Case: the monitor starts (app launch, maybe with a batch left from before the quit).
        // Expected: the core hears the pasteboard's count at once, so a batch whose write isn't the
        // current content starts its grace period.
        env.clipboard.stop()
        pb.clearContents()
        pb.setString("from before", forType: .string)
        let count = pb.changeCount
        env.clipboard.start()
        await waitUntil("start") { self.mac.clipboardLog.last == "changed \(count)" }
    }

    func test_one_picture_alone_keeps_its_image_data_through_a_batch() async throws {
        // Case: exactly one PNG. Expected: one item with the PNG data and its file "Beach.png" (the
        // single-picture rule), from a one-file batch.
        let png = pngData(4, 4)
        try await send([SendItem(kind: .image, name: "Beach.png", mime: "image/png", fileURL: tempFile("Beach.png", png))])
        await waitUntil("toast") { self.env.toasts.current?.message == "Photo from iPhone 17 · copied, ready to paste" }
        XCTAssertEqual(pb.data(forType: .png), png)
        XCTAssertEqual(fileURLs().map(\.lastPathComponent), ["Beach.png"])
        XCTAssertTrue(mac.clipboardLog.contains("batch 1"))
    }

    func test_fifty_files_paste_together() async throws {
        // Case: 50 files "Doc 1.txt" … "Doc 50.txt". Expected: 50 file URLs in order; toast "50 items…".
        let items = (1...50).map { SendItem(kind: .file, name: "Doc \($0).txt", fileURL: tempFile("Doc \($0).txt", Data("d\($0)".utf8))) }
        try await send(items)
        await waitUntil("toast", timeout: 10) { self.env.toasts.current?.message == "50 items from iPhone 17 · copied, ready to paste" }
        XCTAssertEqual(fileURLs().map(\.lastPathComponent), (1...50).map { "Doc \($0).txt" })
    }

    func test_duplicate_names_get_a_number() async throws {
        // Case: two different photos both called "IMG_0001.HEIC" and a file "Scan.pdf" twice.
        // Expected: "IMG_0001.HEIC", "IMG_0001 2.HEIC", "Scan.pdf", "Scan 2.pdf".
        try await send([SendItem(kind: .image, name: "IMG_0001.HEIC", fileURL: tempFile("IMG_0001.HEIC", Data("one".utf8))),
                        SendItem(kind: .image, name: "IMG_0001.HEIC", fileURL: tempFile("IMG_0001.HEIC", Data("two".utf8))),
                        SendItem(kind: .file, name: "Scan.pdf", fileURL: tempFile("Scan.pdf", Data("s".utf8))),
                        SendItem(kind: .file, name: "Scan.pdf", fileURL: tempFile("Scan.pdf", Data("s2".utf8)))])
        await waitUntil("toast") { self.env.toasts.current?.message == "4 items from iPhone 17 · copied, ready to paste" }
        XCTAssertEqual(fileURLs().map(\.lastPathComponent), ["IMG_0001.HEIC", "IMG_0001 2.HEIC", "Scan.pdf", "Scan 2.pdf"])
        XCTAssertEqual(try Data(contentsOf: fileURLs()[1]), Data("two".utf8))
    }

    func test_setting_off_makes_no_batch() async throws {
        // Case: "Put items sent … on the clipboard" off; two files sent.
        // Expected: toast "2 items from iPhone 17 are in History", no batch asked for, the pasteboard
        // keeps "before".
        await env.settings.update { $0.sentToClipboard = false }
        pb.clearContents(); pb.setString("before", forType: .string)
        try await send([SendItem(kind: .file, name: "A.pdf", fileURL: tempFile("A.pdf", Data("a".utf8))),
                        SendItem(kind: .file, name: "B.pdf", fileURL: tempFile("B.pdf", Data("b".utf8)))])
        await waitUntil("toast") { self.env.toasts.current?.message == "2 items from iPhone 17 are in History" }
        XCTAssertFalse(mac.clipboardLog.contains { $0.hasPrefix("batch") })
        XCTAssertEqual(pb.string(forType: .string), "before")
    }

    func test_history_copy_of_a_sent_file_is_a_batch_and_replaces_the_last_one() async throws {
        // Case: a batch of two files arrives; later the user copies the second one again from History.
        // Expected: the pasteboard holds just "B.pdf" (a new one-file batch), the core recorded the
        // write; the earlier batch counts as replaced; toast "Copied “B.pdf”. Paste it anywhere."
        try await send([SendItem(kind: .file, name: "A.pdf", fileURL: tempFile("A.pdf", Data("a".utf8))),
                        SendItem(kind: .file, name: "B.pdf", fileURL: tempFile("B.pdf", Data("b".utf8)))])
        await waitUntil("batch") { self.mac.clipboardBatch?.change != nil }
        let first = mac.clipboardBatch!.files.map(\.url)
        guard let b = env.history.clips.first(where: { $0.text == "B.pdf" }) else { return XCTFail("no row") }
        await env.history.copy(b)
        XCTAssertEqual(fileURLs().map(\.lastPathComponent), ["B.pdf"])
        XCTAssertEqual(mac.clipboardBatch?.files.count, 1)
        XCTAssertNotEqual(mac.clipboardBatch?.files.first?.url, first[1])
        XCTAssertTrue(mac.clipboardLog.contains("written \(pb.changeCount)"))
        XCTAssertEqual(env.toasts.current?.message, "Copied “B.pdf”. Paste it anywhere.")
    }

    func test_favorites_copy_of_two_pictures_keeps_their_image_data() {
        // Case: the Favorites path (not a sent batch) writes two pictures; then the same with imageData off.
        // Expected: by default both items carry PNG data (unchanged behaviour); with imageData false,
        // neither does but both file URLs are there.
        let a = tempFile("a.png", pngData(2, 2)), b = tempFile("b.png", pngData(3, 3))
        let pb = privatePasteboard()
        defer { pb.releaseGlobally() }
        XCTAssertTrue(PasteboardWriter.write([.file(a, kind: .image), .file(b, kind: .image)], to: pb))
        XCTAssertEqual(pb.pasteboardItems?.compactMap { $0.data(forType: .png) }.count, 2)
        XCTAssertTrue(PasteboardWriter.write([.file(a, kind: .image), .file(b, kind: .image)], to: pb, imageData: false))
        XCTAssertEqual(pb.pasteboardItems?.compactMap { $0.data(forType: .png) }.count, 0)
        XCTAssertEqual(pb.pasteboardItems?.compactMap { $0.string(forType: .fileURL) }.count, 2)
    }

    // MARK: Sent one at a time (sends within a minute join the batch on the clipboard)

    private func photo(_ name: String, _ size: Int) -> SendItem {
        SendItem(kind: .image, name: name, mime: "image/png", fileURL: tempFile(name, pngData(size, size)))
    }

    private func pngItems() -> Int { (pb.pasteboardItems ?? []).compactMap { $0.data(forType: .png) }.count }

    func test_two_photos_sent_one_at_a_time_paste_together() async throws {
        // Case: the phone shares one photo, then 2 seconds later another (a share sheet that takes one
        // photo per share); the Mac puts sent items on the clipboard.
        // Expected: after the first, one item "Beach.png" with its image data. After the second, the
        // pasteboard holds both files "Beach.png", "Kids.png" in that order and no image data (several
        // files: files only); the core joined 1 to 2; the write is recorded and the batch stays on the
        // clipboard; toast "2 items from iPhone 17 · copied, ready to paste".
        try await send([photo("Beach.png", 3)])
        await waitUntil("first") { self.mac.clipboardBatch?.change == self.pb.changeCount }
        XCTAssertEqual(fileURLs().map(\.lastPathComponent), ["Beach.png"])
        XCTAssertEqual(pngItems(), 1)
        let c1 = pb.changeCount
        try await send([photo("Kids.png", 4)])
        await waitUntil("second") { self.fileURLs().count == 2 }
        XCTAssertEqual(fileURLs().map(\.lastPathComponent), ["Beach.png", "Kids.png"])
        XCTAssertEqual(pngItems(), 0)
        XCTAssertTrue(mac.clipboardLog.contains("joined 1 to 2"), "\(mac.clipboardLog)")
        await waitUntil("written") { self.mac.clipboardBatch?.change == self.pb.changeCount }
        XCTAssertEqual(mac.clipboardBatch?.replaced, false)
        XCTAssertEqual(env.toasts.current?.message, "2 items from iPhone 17 · copied, ready to paste")
        await settle(150)
        let c2 = pb.changeCount
        XCTAssertFalse(mac.clipboardLog.contains("changed \(c1)") || mac.clipboardLog.contains("changed \(c2)"),
                       "our batch writes are not changes: \(mac.clipboardLog)")
    }

    func test_three_sends_add_up_and_same_names_get_a_number() async throws {
        // Case: three one-photo shares in a row, two of them both called "IMG_0001.png", then a share
        // of two documents.
        // Expected: one batch growing to 5 files: "IMG_0001.png", "IMG_0001 2.png", "Kids.png",
        // "Lease.pdf", "Notes.txt"; toast "5 items from iPhone 17 · copied, ready to paste".
        try await send([photo("IMG_0001.png", 2)])
        await waitUntil("1") { self.fileURLs().count == 1 }
        try await send([photo("IMG_0001.png", 5)])
        await waitUntil("2") { self.fileURLs().count == 2 }
        try await send([photo("Kids.png", 3)])
        await waitUntil("3") { self.fileURLs().count == 3 }
        try await send([SendItem(kind: .file, name: "Lease.pdf", fileURL: tempFile("Lease.pdf", Data("%PDF".utf8))),
                        SendItem(kind: .file, name: "Notes.txt", fileURL: tempFile("Notes.txt", Data("n".utf8)))])
        await waitUntil("5") { self.fileURLs().count == 5 }
        XCTAssertEqual(fileURLs().map(\.lastPathComponent), ["IMG_0001.png", "IMG_0001 2.png", "Kids.png", "Lease.pdf", "Notes.txt"])
        XCTAssertEqual(Set(fileURLs().map { $0.deletingLastPathComponent() }).count, 1, "one folder")
        XCTAssertEqual(env.toasts.current?.message, "5 items from iPhone 17 · copied, ready to paste")
    }

    func test_a_send_after_the_minute_starts_a_new_batch() async throws {
        // Case: the join window is over (shortened to 0 s here) when the second photo arrives.
        // Expected: the pasteboard holds only "Kids.png", with its image data; two separate batches
        // ("batch 1" twice, no "joined"); toast "Photo from iPhone 17 · copied, ready to paste".
        mac.clipboardJoinSeconds = 0
        try await send([photo("Beach.png", 3)])
        await waitUntil("first") { self.mac.clipboardBatch?.change == self.pb.changeCount }
        try await send([photo("Kids.png", 4)])
        await waitUntil("second") { self.fileURLs().map(\.lastPathComponent) == ["Kids.png"] }
        XCTAssertEqual(fileURLs().map(\.lastPathComponent), ["Kids.png"])
        XCTAssertEqual(pngItems(), 1)
        XCTAssertEqual(mac.clipboardLog.filter { $0 == "batch 1" }.count, 2, "\(mac.clipboardLog)")
        XCTAssertFalse(mac.clipboardLog.contains { $0.hasPrefix("joined") })
        XCTAssertEqual(env.toasts.current?.message, "Photo from iPhone 17 · copied, ready to paste")
    }

    func test_a_copy_in_another_app_in_between_starts_a_new_batch() async throws {
        // Case: one photo arrives, the user copies text in another app, then the next photo arrives
        // within the minute.
        // Expected: the copy is reported and ends the first batch; the pasteboard then holds only
        // "Kids.png" (with its image data), not the earlier photo.
        try await send([photo("Beach.png", 3)])
        await waitUntil("first") { self.mac.clipboardBatch?.change == self.pb.changeCount }
        pb.clearContents()
        pb.setString("copied elsewhere", forType: .string)
        let count = pb.changeCount
        await waitUntil("changed") { self.mac.clipboardLog.contains("changed \(count)") }
        try await send([photo("Kids.png", 4)])
        await waitUntil("second") { !self.fileURLs().isEmpty }
        XCTAssertEqual(fileURLs().map(\.lastPathComponent), ["Kids.png"])
        XCTAssertEqual(pngItems(), 1)
        XCTAssertFalse(mac.clipboardLog.contains { $0.hasPrefix("joined") }, "\(mac.clipboardLog)")
    }

    func test_a_text_sent_in_between_ends_the_batch() async throws {
        // Case: a photo arrives, then a text sent from the phone (FaveShare writes the text itself),
        // then another photo within the minute.
        // Expected: FaveShare's own text write is reported as a change (it isn't a batch) and ends
        // the first batch; after the text the pasteboard holds "Dinner at 7"; after the last photo it
        // holds only "Kids.png".
        try await send([photo("Beach.png", 3)])
        await waitUntil("first") { self.mac.clipboardBatch?.change == self.pb.changeCount }
        try await send([SendItem(kind: .text, text: "Dinner at 7")])
        await waitUntil("text") { self.pb.string(forType: .string) == "Dinner at 7" }
        let count = pb.changeCount
        await waitUntil("changed") { self.mac.clipboardLog.contains("changed \(count)") }
        XCTAssertEqual(mac.clipboardBatch?.replaced, true)
        try await send([photo("Kids.png", 4)])
        await waitUntil("second") { !self.fileURLs().isEmpty }
        XCTAssertEqual(fileURLs().map(\.lastPathComponent), ["Kids.png"])
    }

    func test_history_copy_never_joins_and_is_never_joined() async throws {
        // Case: a photo arrives; within the minute the user copies it again from History; then another
        // photo arrives within the minute.
        // Expected: the History copy is a fresh one-file batch (not added to); the next send doesn't
        // join a History copy either: the pasteboard holds only "Kids.png".
        try await send([photo("Beach.png", 3)])
        await waitUntil("first") { self.mac.clipboardBatch?.change == self.pb.changeCount }
        guard let beach = env.history.clips.first(where: { $0.text == "Beach.png" }) else { return XCTFail("no row") }
        await env.history.copy(beach)
        XCTAssertEqual(fileURLs().map(\.lastPathComponent), ["Beach.png"])
        XCTAssertEqual(mac.clipboardLog.filter { $0 == "batch 1" }.count, 2, "\(mac.clipboardLog)")
        try await send([photo("Kids.png", 4)])
        await waitUntil("second") { self.fileURLs().map(\.lastPathComponent) == ["Kids.png"] }
        XCTAssertEqual(fileURLs().map(\.lastPathComponent), ["Kids.png"])
        XCTAssertFalse(mac.clipboardLog.contains { $0.hasPrefix("joined") }, "\(mac.clipboardLog)")
    }

    func test_favorites_copy_is_reported_as_a_change() {
        // Case: FaveShare writes a non-batch (a favorite, a text) and then a batch to the same pasteboard.
        // Expected: after the non-batch write, holdsOwnWrite is true but holdsOwnBatchWrite false (so the
        // monitor reports it and the batch ends); after a batch write both are true.
        let pb = privatePasteboard()
        defer { pb.releaseGlobally() }
        XCTAssertTrue(PasteboardWriter.write([.text("hello")], to: pb))
        XCTAssertTrue(PasteboardWriter.holdsOwnWrite(pb))
        XCTAssertFalse(PasteboardWriter.holdsOwnBatchWrite(pb))
        XCTAssertTrue(PasteboardWriter.write([.file(tempFile("a.pdf", Data("a".utf8)), kind: .file)], to: pb, batch: true))
        XCTAssertTrue(PasteboardWriter.holdsOwnWrite(pb))
        XCTAssertTrue(PasteboardWriter.holdsOwnBatchWrite(pb))
        XCTAssertTrue(PasteboardWriter.write([.text("again")], to: pb))
        XCTAssertFalse(PasteboardWriter.holdsOwnBatchWrite(pb))
    }
}
