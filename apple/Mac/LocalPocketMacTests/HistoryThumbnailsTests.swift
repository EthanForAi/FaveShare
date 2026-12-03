import XCTest
import AppKit
import ImageIO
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
            .map { HistoryThumbnails.taskKey($0) }
        XCTAssertEqual(Set(keys).count, 3, "\(keys)")   // received-and-here equals local: both have the file
        XCTAssertNotEqual(keys[0], keys[1])
        XCTAssertNotEqual(keys[2], keys[3])
        XCTAssertTrue(keys.allSatisfy { $0.hasPrefix("k|") })
    }

    func test_task_key_follows_history_loads_only_while_there_is_no_picture() {
        // Case: one clip, History loads 1 and 2, with and without a picture in the view.
        // Expected: without a picture the key changes from load 1 to load 2 (a late preview is looked for again);
        // with a picture both loads give the same key (no reload, no flicker), equal to the plain key.
        let c = clip(id: "k", from: "iPhone 17", received: notHere)
        let none1 = HistoryThumbnails.taskKey(c, generation: 1, hasImage: false)
        let none2 = HistoryThumbnails.taskKey(c, generation: 2, hasImage: false)
        let pic1 = HistoryThumbnails.taskKey(c, generation: 1, hasImage: true)
        let pic2 = HistoryThumbnails.taskKey(c, generation: 2, hasImage: true)
        XCTAssertNotEqual(none1, none2)
        XCTAssertEqual(pic1, pic2)
        XCTAssertEqual(pic1, HistoryThumbnails.taskKey(c))
    }

    // MARK: With the History model and the (fake) core

    func test_late_preview_shows_after_the_next_history_load() async throws {
        // Case: a photo from "iPhone 17" over the 200 MB automatic-download cap (so it waits for a tap) arrives with
        // no preview; the row loads (nothing); then the preview arrives (the core emits a History change and the
        // model reloads).
        // Expected: first load nil; the model's generation went up, so the row's key changed; loading again gives the
        // 240×180 preview, before any download.
        let core = MockCore(deviceName: "Mac", kind: .mac, seed: false)
        let env = startedEnv(core)
        let id = core.simulateReceivedClip(data: MockCore.sampleJPEG(width: 1600, height: 1200), mime: "image/jpeg",
                                           byteSize: MockCore.clipAutoDownloadMaxBytes + 1)
        await waitUntil("clip listed") { await env.history.refresh(); return env.history.clips.contains { $0.id == id } }
        let c = try XCTUnwrap(env.history.clips.first { $0.id == id })
        let first = await thumbs.thumbnail(for: c, core: core, maxPixel: row)
        XCTAssertNil(first)
        let key1 = HistoryThumbnails.taskKey(c, generation: env.history.generation, hasImage: false)
        let gen = env.history.generation
        core.simulateClipPreviewArrived(id: id, jpeg: MockCore.sampleJPEG(width: 240, height: 180))
        await waitUntil("History reloaded after the preview") { env.history.generation > gen }
        let c2 = try XCTUnwrap(env.history.clips.first { $0.id == id })
        XCTAssertNotEqual(HistoryThumbnails.taskKey(c2, generation: env.history.generation, hasImage: false), key1)
        let second = await thumbs.thumbnail(for: c2, core: core, maxPixel: row)
        XCTAssertEqual(second?.size, NSSize(width: 240, height: 180))
        XCTAssertEqual(c2.receivedFile?.downloaded, false)
    }

    func test_received_photo_through_download_with_the_fake_core() async throws {
        // Case: a 1600×1200 photo from "iPhone 17" over the automatic-download cap, with its preview: row and large
        // view before download; download (two steps: requested, then finished); large view again.
        // Expected: before: both the 240×180 preview. While downloading: still the preview (key unchanged, file not here).
        // After: the large view is the file at 1200×900 and the row key changed.
        let core = MockCore(deviceName: "Mac", kind: .mac, seed: false)
        core.finishClipDownloads = false
        let env = startedEnv(core)
        let id = core.simulateReceivedClip(data: MockCore.sampleJPEG(width: 1600, height: 1200), mime: "image/jpeg",
                                           preview: MockCore.sampleJPEG(width: 240, height: 180),
                                           byteSize: MockCore.clipAutoDownloadMaxBytes + 1)
        await env.history.refresh()
        var c = try XCTUnwrap(env.history.clips.first { $0.id == id })
        let r0 = await thumbs.thumbnail(for: c, core: core, maxPixel: row)
        let b0 = await thumbs.thumbnail(for: c, core: core, maxPixel: big)
        XCTAssertEqual(r0?.size, NSSize(width: 240, height: 180))
        XCTAssertEqual(b0?.size, NSSize(width: 240, height: 180))
        let key0 = HistoryThumbnails.taskKey(c)
        await env.history.download(c)
        c = try XCTUnwrap(env.history.clips.first { $0.id == id })
        XCTAssertEqual(c.receivedFile?.requested, true)
        XCTAssertEqual(HistoryThumbnails.taskKey(c), key0)
        let b1 = await thumbs.thumbnail(for: c, core: core, maxPixel: big)
        XCTAssertEqual(b1?.size, NSSize(width: 240, height: 180))
        core.simulateClipDownloadFinished(id: id)
        await waitUntil("downloaded") {
            await env.history.refresh()
            return env.history.clips.first { $0.id == id }?.receivedFile?.downloaded == true
        }
        c = try XCTUnwrap(env.history.clips.first { $0.id == id })
        XCTAssertNotEqual(HistoryThumbnails.taskKey(c), key0)
        let b2 = await thumbs.thumbnail(for: c, core: core, maxPixel: big)
        XCTAssertEqual(b2?.size, NSSize(width: 1200, height: 900))
    }

    func test_expired_received_clip_leaves_history() async throws {
        // Case: a received photo copied 31 minutes ago (setting 30 min); the core's cleanup runs.
        // Expected: it is no longer in the History list; asking for its picture gives nil.
        let core = MockCore(deviceName: "Mac", kind: .mac, seed: false)
        let env = startedEnv(core)
        let id = core.simulateReceivedClip(data: MockCore.sampleJPEG(width: 64, height: 48), preview: MockCore.sampleJPEG(width: 64, height: 48),
                                           copiedAt: Date(timeIntervalSinceNow: -31 * 60))
        await env.history.refresh()
        let c = try XCTUnwrap(env.history.clips.first { $0.id == id })
        core.simulateClipFilesExpired()
        await waitUntil("removed") { await env.history.refresh(); return !env.history.clips.contains { $0.id == id } }
        let t = await thumbs.thumbnail(for: c, core: core, maxPixel: row)
        XCTAssertNil(t)
    }

    // MARK: Real-world files (as the core stores them: no extension)

    private func heic(_ w: Int, _ h: Int) -> Data? {
        let cg = NSBitmapImageRep(data: pngData(w, h))!.cgImage!
        let out = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(out, "public.heic" as CFString, 1, nil) else { return nil }
        CGImageDestinationAddImage(dest, cg, nil)
        return CGImageDestinationFinalize(dest) ? out as Data : nil
    }
    private func file(_ data: Data, ext: String = "") -> URL {
        let u = tmp.appendingPathComponent(UUID().uuidString + (ext.isEmpty ? "" : ".\(ext)"))
        try! data.write(to: u)
        return u
    }

    func test_downloaded_heic_without_extension_draws_from_the_file() async throws {
        // Case: an iPhone HEIC photo 4032×3024 downloaded into a file with no extension, no preview.
        // Expected: row 120×90 and large view 1200×900, both from the file.
        let data = try XCTUnwrap(heic(4032, 3024), "HEIC encoder available")
        let s = Sources(); s.fileURL = file(data)
        let c = clip(id: id(), text: "Image", from: "iPhone 17", received: here)
        let r = await load(c, row, s), b = await load(c, big, s)
        XCTAssertEqual(r?.size, NSSize(width: 120, height: 90))
        XCTAssertEqual(b?.size, NSSize(width: 1200, height: 900))
    }

    func test_large_photo_row_uses_the_preview_and_never_decodes_the_file() async throws {
        // Case: a received, downloaded 6000×4000 JPEG (several MB) with a 240×160 preview; the row loads.
        // Expected: the row is the 240×160 preview and the file is not read (cheap rows for 30 MB photos).
        let s = Sources(); s.previewData = jpeg(240, 160); s.fileURL = file(MockCore.sampleJPEG(width: 6000, height: 4000))
        let r = await load(clip(id: id(), from: "iPhone 17", received: here), row, s)
        XCTAssertEqual(r?.size, NSSize(width: 240, height: 160))
        XCTAssertEqual(s.fileCalls, 0)
    }

    func test_downloaded_video_without_extension_falls_back_to_its_preview() async throws {
        // Case: a received video downloaded into a file with no extension (Quick Look cannot tell its type), with a
        // 240×135 preview; the large view loads (file first).
        // Expected: the 240×135 preview (not the type tile).
        let s = Sources(); s.previewData = jpeg(240, 135); s.fileURL = file(Data(repeating: 0, count: 4096))
        let b = await load(clip(id: id(), kind: .video, text: "Lake.mov", from: "iPhone 17", received: here), big, s)
        XCTAssertEqual(b?.size, NSSize(width: 240, height: 135))
    }

    func test_downloaded_pdf_without_extension_and_without_preview_still_gets_a_picture() async throws {
        // Case: a PDF copied on a device that sent no preview, downloaded into a file with no extension; text "Contract.pdf".
        // Expected: a picture of the page (Quick Look needs the type: the file is named after the clip for it).
        let pdf = NSMutableData()
        var box = CGRect(x: 0, y: 0, width: 595, height: 842)
        let ctx = CGContext(consumer: CGDataConsumer(data: pdf)!, mediaBox: &box, nil)!
        ctx.beginPDFPage(nil); ctx.setFillColor(NSColor.systemOrange.cgColor); ctx.fill(CGRect(x: 50, y: 50, width: 300, height: 300)); ctx.endPDFPage(); ctx.closePDF()
        let s = Sources(); s.fileURL = file(pdf as Data)
        let c = HistoryClip(id: id(), kind: .file, text: "Contract.pdf", sourceApp: nil, copiedAt: Date(), byteSize: Int64(pdf.length),
                            storedAs: "", pinned: false, sourceMissing: false, favorited: false, fromDevice: "iPhone 17",
                            receivedFile: here, mime: "application/pdf")
        let r = await load(c, row, s)
        XCTAssertNotNil(r)
    }

}
