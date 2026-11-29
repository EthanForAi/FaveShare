import XCTest
import AppKit
import LocalPocketKit
@testable import LocalPocketMac

/// History thumbnails: the preview that comes with a clip from my other devices, the file once it
/// is here, which one each size uses first, and when a miss is remembered.
@MainActor
final class HistoryThumbnailsTests: XCTestCase {
    /// Counts how often each source is asked.
    private final class Sources: @unchecked Sendable {
        private let lock = NSLock()
        private var _fileCalls = 0, _previewCalls = 0
        var fileURL: URL?
        var previewData: Data?
        var fileCalls: Int { lock.withLock { _fileCalls } }
        var previewCalls: Int { lock.withLock { _previewCalls } }
        func file() -> URL? { lock.withLock { _fileCalls += 1; return fileURL } }
        func preview() -> Data? { lock.withLock { _previewCalls += 1; return previewData } }
    }

    private var tmp: URL!
    override func setUp() {
        tmp = FileManager.default.temporaryDirectory.appendingPathComponent("lp-thumbs-\(UUID().uuidString)", isDirectory: true)
        try? FileManager.default.createDirectory(at: tmp, withIntermediateDirectories: true)
    }
    override func tearDown() { try? FileManager.default.removeItem(at: tmp) }

    /// A fresh cache per test, and a unique clip id (the app's cache is keyed by id).
    private let thumbs = HistoryThumbnails()
    private func id() -> String { UUID().uuidString }

    private func jpeg(_ w: Int, _ h: Int) -> Data {
        let rep = NSBitmapImageRep(data: pngData(w, h))!
        return rep.representation(using: .jpeg, properties: [.compressionFactor: 0.7])!
    }
    private func pngFile(_ w: Int, _ h: Int, ext: String = "png") -> URL {
        let u = tmp.appendingPathComponent("\(UUID().uuidString).\(ext)")
        try! pngData(w, h).write(to: u)
        return u
    }
    private func load(_ c: HistoryClip, _ px: Int, _ s: Sources) async -> NSImage? {
        await thumbs.thumbnail(for: c, maxPixel: px, file: { s.file() }, preview: { s.preview() })
    }
    private let notHere = ReceivedFile(requested: false, downloaded: false, expiresAt: Date().addingTimeInterval(600))
    private let here = ReceivedFile(requested: true, downloaded: true, expiresAt: Date().addingTimeInterval(600))
    private let row = HistoryThumbnails.rowPixels, big = HistoryThumbnails.previewPixels

    func test_received_photo_not_downloaded_shows_the_senders_preview() async {
        // Case: a photo copied on "iPhone 17", not downloaded; its 240×180 preview came with it. Row and large view.
        // Expected: both show the 240×180 preview; the file is never asked for (it isn't here).
        let s = Sources(); s.previewData = jpeg(240, 180)
        let c = clip(id: id(), from: "iPhone 17", received: notHere)
        let r = await load(c, row, s)
        XCTAssertEqual(r?.size, NSSize(width: 240, height: 180))
        let b = await load(c, big, s)
        XCTAssertEqual(b?.size, NSSize(width: 240, height: 180))
        XCTAssertEqual(s.fileCalls, 0)
    }

    func test_received_without_preview_yet_is_not_remembered_as_a_miss() async {
        // Case: a received photo whose preview has not arrived; then the preview arrives (same clip, still not downloaded).
        // Expected: first load nil, second load is the preview (the first miss was not remembered).
        let s = Sources()
        let c = clip(id: id(), from: "iPhone 17", received: notHere)
        let first = await load(c, row, s)
        XCTAssertNil(first)
        s.previewData = jpeg(200, 150)
        let second = await load(c, row, s)
        XCTAssertEqual(second?.size, NSSize(width: 200, height: 150))
        XCTAssertEqual(s.previewCalls, 2)
    }

    func test_after_download_the_large_view_uses_the_file_and_the_row_keeps_the_preview() async {
        // Case: a received 1600×1200 photo with a 240×180 preview: loaded while not here, then after it downloads.
        // Expected: before: both sizes are the preview. After: the large view is the file at 1200×900; the row is
        // still the preview (enough for a 40 pt tile), and the task key changed so the views load again.
        let s = Sources(); s.previewData = jpeg(240, 180); s.fileURL = pngFile(1600, 1200)
        let cid = id()
        let before = clip(id: cid, from: "iPhone 17", received: notHere)
        let beforeBig = await load(before, big, s)
        XCTAssertEqual(beforeBig?.size, NSSize(width: 240, height: 180))
        let after = clip(id: cid, from: "iPhone 17", received: here)
        XCTAssertNotEqual(HistoryThumbnails.taskKey(before), HistoryThumbnails.taskKey(after))
        let afterBig = await load(after, big, s)
        XCTAssertEqual(afterBig?.size, NSSize(width: 1200, height: 900))
        let afterRow = await load(after, row, s)
        XCTAssertEqual(afterRow?.size, NSSize(width: 240, height: 180))
        XCTAssertEqual(s.fileCalls, 1)
    }

    func test_downloaded_without_preview_draws_the_row_from_the_file() async {
        // Case: a received photo downloaded, no preview (sent by an older version); a local photo with no preview.
        // Expected: rows come from the file, longest side 120 px.
        for c in [clip(id: id(), from: "iPhone 17", received: here), clip(id: id())] {
            let s = Sources(); s.fileURL = pngFile(900, 600)
            let r = await load(c, row, s)
            XCTAssertEqual(r?.size, NSSize(width: 120, height: 80), c.fromDevice ?? "local")
        }
    }

    func test_bad_preview_falls_back_to_the_file_when_here_and_to_nothing_when_not() async {
        // Case: preview bytes that are not an image: on a downloaded clip, and on one not downloaded.
        // Expected: downloaded → the file (120×80); not downloaded → nil, and the file is not asked for.
        let s = Sources(); s.previewData = Data("not a jpeg".utf8); s.fileURL = pngFile(900, 600)
        let ok = await load(clip(id: id(), from: "iPhone 17", received: here), row, s)
        XCTAssertEqual(ok?.size, NSSize(width: 120, height: 80))
        let calls = s.fileCalls
        let none = await load(clip(id: id(), from: "iPhone 17", received: notHere), row, s)
        XCTAssertNil(none)
        XCTAssertEqual(s.fileCalls, calls)
    }

    func test_a_clip_that_is_here_with_nothing_to_draw_is_remembered() async {
        // Case: a local image whose file doesn't decode and that has no preview, loaded twice.
        // Expected: nil both times; the sources are asked only once (the miss is remembered).
        let s = Sources(); s.fileURL = tmp.appendingPathComponent("broken.png")
        try? Data("broken".utf8).write(to: s.fileURL!)
        let c = clip(id: id())
        let a = await load(c, row, s), b = await load(c, row, s)
        XCTAssertNil(a); XCTAssertNil(b)
        XCTAssertEqual(s.previewCalls, 1)
        XCTAssertEqual(s.fileCalls, 1)
    }

    func test_text_name_only_and_missing_clips_ask_no_source() async {
        // Case: text, a name-only file, a missing original, each with a preview available.
        // Expected: nil, and neither source is asked.
        let s = Sources(); s.previewData = jpeg(100, 100); s.fileURL = pngFile(100, 100)
        for c in [clip(id: id(), kind: .text, text: "hi"), clip(id: id(), kind: .file, nameOnly: true), clip(id: id(), missing: true)] {
            let r = await load(c, row, s)
            XCTAssertNil(r)
        }
        XCTAssertEqual(s.fileCalls + s.previewCalls, 0)
    }

    func test_received_video_and_document_use_their_preview() async {
        // Case: a video and a PDF copied on the iPhone, not downloaded, with 240×135 / 170×240 previews.
        // Expected: rows show the previews at those sizes.
        for (kind, w, h) in [(FavoriteKind.video, 240, 135), (.file, 170, 240)] {
            let s = Sources(); s.previewData = jpeg(w, h)
            let r = await load(clip(id: id(), kind: kind, text: "x", from: "iPhone 17", received: notHere), row, s)
            XCTAssertEqual(r?.size, NSSize(width: w, height: h), "\(kind)")
        }
    }

    func test_task_key_changes_with_download_and_missing_state() {
        // Case: one clip as not downloaded, downloaded, local, and local with its original missing.
        // Expected: not downloaded ≠ downloaded and present ≠ missing; downloaded equals local (both have the file);
        // all start with the clip id.
        let keys = [clip(id: "k", received: notHere), clip(id: "k", received: here), clip(id: "k"), clip(id: "k", missing: true)]
            .map(HistoryThumbnails.taskKey)
        XCTAssertEqual(Set(keys).count, 3, "\(keys)")   // received-and-here equals local: both have the file
        XCTAssertNotEqual(keys[0], keys[1])
        XCTAssertNotEqual(keys[2], keys[3])
        XCTAssertTrue(keys.allSatisfy { $0.hasPrefix("k|") })
    }
}
