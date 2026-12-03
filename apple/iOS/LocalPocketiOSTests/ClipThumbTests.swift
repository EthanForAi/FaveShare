import XCTest
import UIKit
import LocalPocketKit
import LocalPocketUI
@testable import LocalPocketiOS

/// The picture at the start of a History row on the iPhone: the sender's preview, the file once it
/// is here, and when the row looks again (download finished, a preview that came later).
@MainActor
final class ClipThumbTests: XCTestCase {
    private let notHere = ReceivedFile(requested: false, downloaded: false, expiresAt: Date().addingTimeInterval(600))
    private let here = ReceivedFile(requested: true, downloaded: true, expiresAt: Date().addingTimeInterval(600))

    private func clip(_ id: String = UUID().uuidString, kind: FavoriteKind = .image, text: String = "Image",
                      received: ReceivedFile? = nil, from: String? = "MacBook", mime: String? = nil) -> HistoryClip {
        HistoryClip(id: id, kind: kind, text: text, sourceApp: nil, copiedAt: Date(), byteSize: 10, storedAs: "", pinned: false,
                    sourceMissing: false, favorited: false, fromDevice: received == nil ? nil : from, receivedFile: received, mime: mime)
    }
    private final class Calls: @unchecked Sendable { var file = 0, render = 0 }

    private func picture(_ c: HistoryClip, preview: Data?, file: URL?, _ calls: Calls = Calls()) async -> UIImage? {
        await ClipThumb.picture(for: c, preview: { preview }, file: { calls.file += 1; return file },
                                render: { url in calls.render += 1; return UIImage(contentsOfFile: url.path) })
    }
    private func tempFile(_ data: Data, ext: String = "") -> URL {
        let u = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + (ext.isEmpty ? "" : ".\(ext)"))
        try! data.write(to: u)
        return u
    }

    func test_received_photo_not_downloaded_shows_the_preview_without_asking_for_the_file() async {
        // Case: a photo copied on the MacBook, not downloaded, with a 240×180 preview.
        // Expected: the 240×180 preview; the file is never asked for.
        let calls = Calls()
        let img = await picture(clip(received: notHere), preview: MockCore.sampleJPEG(width: 240, height: 180), file: nil, calls)
        XCTAssertEqual(img?.size, CGSize(width: 240, height: 180))
        XCTAssertEqual(calls.file, 0)
    }

    func test_received_photo_not_downloaded_without_preview_shows_nothing() async {
        // Case: as above with no preview yet.
        // Expected: nil (the kind icon), and still no file asked for (it is not here).
        let calls = Calls()
        let img = await picture(clip(received: notHere), preview: nil, file: nil, calls)
        XCTAssertNil(img)
        XCTAssertEqual(calls.file, 0)
    }

    func test_downloaded_without_preview_draws_the_file_named_for_quick_look() async {
        // Case: downloaded photo, no preview, the file has no extension (as the core stores it), mime image/jpeg.
        // Expected: the file is drawn; the URL given to the renderer ends in ".jpeg" (named for Quick Look).
        var rendered: URL?
        let f = tempFile(MockCore.sampleJPEG(width: 90, height: 60))
        let img = await ClipThumb.picture(for: clip(received: here, mime: "image/jpeg"), preview: { nil }, file: { f },
                                          render: { url in rendered = url; return UIImage(contentsOfFile: url.path) })
        XCTAssertEqual(img?.size, CGSize(width: 90, height: 60))
        XCTAssertEqual(rendered?.pathExtension, "jpeg")
    }

    func test_bad_preview_falls_back_to_the_file_when_here() async {
        // Case: preview bytes that are not an image; a local photo file of 80×40.
        // Expected: the file's 80×40 picture.
        let img = await picture(clip(), preview: Data("nope".utf8), file: tempFile(MockCore.sampleJPEG(width: 80, height: 40), ext: "jpg"))
        XCTAssertEqual(img?.size, CGSize(width: 80, height: 40))
    }

    func test_text_asks_no_source() async {
        // Case: a text clip with a preview and a file available.
        // Expected: nil; neither the file nor the renderer is used.
        let calls = Calls()
        let img = await picture(clip(kind: .text, text: "hi"), preview: MockCore.sampleJPEG(width: 10, height: 10),
                                file: tempFile(Data([1])), calls)
        XCTAssertNil(img)
        XCTAssertEqual(calls.file + calls.render, 0)
    }

    func test_task_key_reloads_after_download_and_on_history_changes_only_without_a_picture() {
        // Case: one clip: not downloaded vs downloaded; History versions 1 and 2, with and without a picture.
        // Expected: the key changes when the download finishes; without a picture it changes with the version
        // (a late preview is looked for); with a picture it does not.
        let id = "k"
        let a = clip(id, received: notHere), b = clip(id, received: here)
        XCTAssertNotEqual(ClipThumb.taskKey(a, historyVersion: 1, hasImage: true), ClipThumb.taskKey(b, historyVersion: 1, hasImage: true))
        XCTAssertNotEqual(ClipThumb.taskKey(a, historyVersion: 1, hasImage: false), ClipThumb.taskKey(a, historyVersion: 2, hasImage: false))
        XCTAssertEqual(ClipThumb.taskKey(a, historyVersion: 1, hasImage: true), ClipThumb.taskKey(a, historyVersion: 2, hasImage: true))
    }

    func test_late_preview_moves_history_version_and_then_shows() async throws {
        // Case: the app on the fake core; a photo from "MacBook" over the automatic-download cap (so its file is not
        // here) arrives without a preview; then the preview arrives.
        // Expected: no picture at first; History's version goes up when the preview arrives (so the row's key changes),
        // and the picture is then the 240×180 preview.
        let core = MockCore(deviceName: "iPhone", kind: .iphone, seed: false)
        let model = AppTest.model(core)
        await model.start()
        let id = core.simulateReceivedClip(data: MockCore.sampleJPEG(width: 1600, height: 1200), from: "MacBook",
                                           byteSize: MockCore.clipAutoDownloadMaxBytes + 1)
        let list = try await core.history(search: "")
        let c = try XCTUnwrap(list.first { $0.id == id })
        let first = await ClipThumb.picture(for: c, preview: { await core.clipThumbnail(id: id) }, file: { nil }, render: { _ in nil })
        XCTAssertNil(first)
        let v = model.historyVersion
        let key1 = ClipThumb.taskKey(c, historyVersion: v, hasImage: false)
        core.simulateClipPreviewArrived(id: id, jpeg: MockCore.sampleJPEG(width: 240, height: 180))
        await AppTest.eventually("History version moved") { model.historyVersion > v }
        XCTAssertNotEqual(ClipThumb.taskKey(c, historyVersion: model.historyVersion, hasImage: false), key1)
        let second = await ClipThumb.picture(for: c, preview: { await core.clipThumbnail(id: id) }, file: { nil }, render: { _ in nil })
        XCTAssertEqual(second?.size, CGSize(width: 240, height: 180))
    }
}
