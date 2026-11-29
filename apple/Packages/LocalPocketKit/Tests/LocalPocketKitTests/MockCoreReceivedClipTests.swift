import XCTest
@testable import LocalPocketKit

/// MockCore's clips copied on my other devices, checked against the Rust core's behaviour
/// (lp-ffi `history` received_file, `clip_content`; lp-store `download_clip`, `expire_received`,
/// the preview that may come after the offer). The same scenario also runs against two real
/// cores in the Mac's ReceivedClipContractTests, which require identical results.
final class MockCoreReceivedClipTests: XCTestCase {
    private func core() -> MockCore { MockCore(deviceName: "Mac", kind: .mac, seed: false) }
    private func get(_ c: MockCore, _ id: String) async throws -> HistoryClip {
        let all = try await c.history(search: "")
        return try XCTUnwrap(all.first { $0.id == id })
    }

    func test_received_photo_arrives_not_downloaded_with_its_preview() async throws {
        // Case: a 1600×1200 JPEG copied on "iPhone 17" at time T, with a 240×180 preview, clipboard file setting 30 min.
        // Expected: kind image, text "Image", byteSize = data size, fromDevice "iPhone 17", receivedFile requested false,
        // downloaded false, expiresAt T + 30 min; clipContent .unavailable; clipThumbnail = the preview bytes.
        let c = core()
        let data = MockCore.sampleJPEG(width: 1600, height: 1200), preview = MockCore.sampleJPEG(width: 240, height: 180)
        let t = Date(timeIntervalSinceNow: -60)
        let id = c.simulateReceivedClip(data: data, mime: "image/jpeg", preview: preview, copiedAt: t)
        let clip = try await get(c, id)
        XCTAssertEqual(clip.kind, .image)
        XCTAssertEqual(clip.text, "Image")
        XCTAssertEqual(clip.byteSize, Int64(data.count))
        XCTAssertEqual(clip.fromDevice, "iPhone 17")
        XCTAssertEqual(clip.mime, "image/jpeg")
        XCTAssertEqual(clip.receivedFile?.requested, false)
        XCTAssertEqual(clip.receivedFile?.downloaded, false)
        XCTAssertEqual(clip.receivedFile?.expiresAt.timeIntervalSince(t) ?? 0, 1800, accuracy: 0.001)
        let content = try await c.clipContent(id: id)
        XCTAssertEqual(content, .unavailable)
        let thumb = await c.clipThumbnail(id: id)
        XCTAssertEqual(thumb, preview)
    }

    func test_download_in_two_steps_then_the_file_is_here_without_an_extension() async throws {
        // Case: finishClipDownloads = false; download; then the transfer finishes.
        // Expected: after download: requested true, downloaded false, content still .unavailable, one historyChanged.
        // After finishing: downloaded true, expiresAt ≈ now + 30 min, content is a file with the exact bytes and no
        // extension (like the core's asset store), one more historyChanged.
        let c = core()
        c.finishClipDownloads = false
        let data = MockCore.sampleJPEG(width: 64, height: 48)
        let id = c.simulateReceivedClip(data: data)
        let log = EventLog(c)
        try await c.downloadClip(id: id)
        var clip = try await get(c, id)
        XCTAssertEqual(clip.receivedFile?.requested, true)
        XCTAssertEqual(clip.receivedFile?.downloaded, false)
        let during = try await c.clipContent(id: id)
        XCTAssertEqual(during, .unavailable)
        c.simulateClipDownloadFinished(id: id)
        clip = try await get(c, id)
        XCTAssertEqual(clip.receivedFile?.downloaded, true)
        XCTAssertEqual(clip.receivedFile?.expiresAt.timeIntervalSinceNow ?? 0, 1800, accuracy: 5)
        guard case .file(let url) = try await c.clipContent(id: id) else { return XCTFail("expected a file") }
        XCTAssertEqual(try Data(contentsOf: url), data)
        XCTAssertEqual(url.pathExtension, "")
        let events = await log.settled(atLeast: 2)
        XCTAssertEqual(events, [.historyChanged, .historyChanged])
    }

    func test_download_finishes_at_once_by_default() async throws {
        // Case: default finishClipDownloads; download a received video.
        // Expected: downloaded true straight after downloadClip; content is the file.
        let c = core()
        let id = c.simulateReceivedClip(kind: .video, text: "Lake.mov", data: Data(repeating: 7, count: 2048), mime: "video/quicktime")
        try await c.downloadClip(id: id)
        let clip = try await get(c, id)
        XCTAssertEqual(clip.receivedFile?.downloaded, true)
        guard case .file(let url) = try await c.clipContent(id: id) else { return XCTFail("expected a file") }
        XCTAssertEqual(try Data(contentsOf: url).count, 2048)
    }

    func test_download_after_the_copy_expired_is_not_found() async throws {
        // Case: copied 31 minutes ago (setting 30 min), not downloaded; download.
        // Expected: CoreError.notFound (the core: "this copy has expired"); still not requested, not downloaded.
        let c = core()
        let id = c.simulateReceivedClip(data: Data([1, 2, 3]), copiedAt: Date(timeIntervalSinceNow: -31 * 60))
        await assertThrows(.notFound) { try await c.downloadClip(id: id) }
        let clip = try await get(c, id)
        XCTAssertEqual(clip.receivedFile?.requested, false)
        XCTAssertEqual(clip.receivedFile?.downloaded, false)
    }

    func test_preview_that_comes_after_the_clip() async throws {
        // Case: a received photo with no preview; then the preview arrives.
        // Expected: clipThumbnail nil, then the preview bytes, with a historyChanged so views can load again.
        let c = core()
        let id = c.simulateReceivedClip(data: Data([9, 9]))
        let before = await c.clipThumbnail(id: id)
        XCTAssertNil(before)
        let log = EventLog(c)
        let jpeg = MockCore.sampleJPEG(width: 120, height: 90)
        c.simulateClipPreviewArrived(id: id, jpeg: jpeg)
        let after = await c.clipThumbnail(id: id)
        XCTAssertEqual(after, jpeg)
        let events = await log.settled(atLeast: 1)
        XCTAssertEqual(events, [.historyChanged])
    }

    func test_expiry_removes_old_received_files_but_keeps_pinned_and_recent_ones() async throws {
        // Case: received clips: expired, expired but pinned, expired after download (downloaded 31 min ago … simulated by
        // a 1-minute setting and a cleanup 2 minutes later), recent; plus a local text clip.
        // Expected: the expired unpinned ones leave History, their preview goes too; pinned, recent and local stay.
        let c = core()
        var s = await c.settings()
        s.clipFileMinutes = 1
        try await c.updateSettings(s)
        let old = c.simulateReceivedClip(data: Data([1]), preview: Data([0xFF]), copiedAt: Date(timeIntervalSinceNow: -30))
        let pinned = c.simulateReceivedClip(data: Data([2]), copiedAt: Date(timeIntervalSinceNow: -30))
        try await c.setClipPinned(id: pinned, pinned: true)
        let downloaded = c.simulateReceivedClip(data: Data([3]), copiedAt: Date(timeIntervalSinceNow: -30))
        try await c.downloadClip(id: downloaded)
        let recent = c.simulateReceivedClip(data: Data([4]))
        let local = try await c.recordClip(NewClip(content: .text("local"), sourceApp: nil))
        c.simulateClipFilesExpired(now: Date(timeIntervalSinceNow: 45))      // old: 75 s > 60 s
        var ids = Set((try await c.history(search: "")).map(\.id))
        XCTAssertEqual(ids, [pinned, downloaded, recent, local!])
        let gonePreview = await c.clipThumbnail(id: old)
        XCTAssertNil(gonePreview)
        c.simulateClipFilesExpired(now: Date(timeIntervalSinceNow: 120))     // downloaded ≥ 60 s ago too; recent copied now
        ids = Set((try await c.history(search: "")).map(\.id))
        XCTAssertEqual(ids, [pinned, local!])
    }

    func test_text_from_another_device_has_no_file_to_download() async throws {
        // Case: text "pickup 4471" copied on the iPhone.
        // Expected: kind text, no receivedFile, content .text("pickup 4471").
        let c = core()
        let id = c.simulateReceivedClip(kind: .text, data: Data("pickup 4471".utf8))
        let clip = try await get(c, id)
        XCTAssertEqual(clip.kind, .text)
        XCTAssertNil(clip.receivedFile)
        let content = try await c.clipContent(id: id)
        XCTAssertEqual(content, .text("pickup 4471"))
    }

    func test_received_file_setting_sets_the_download_deadline() async throws {
        // Case: clipboard file setting 5 minutes; a clip copied at T.
        // Expected: "Download until" T + 5 min.
        let c = core()
        var s = await c.settings()
        s.clipFileMinutes = 5
        try await c.updateSettings(s)
        let t = Date()
        let id = c.simulateReceivedClip(data: Data([1]), copiedAt: t)
        let clip = try await get(c, id)
        XCTAssertEqual(clip.receivedFile?.expiresAt.timeIntervalSince(t) ?? 0, 300, accuracy: 0.001)
    }

    func test_received_samples_for_mock_mode() async throws {
        // Case: a seeded Mac mock, then seedReceivedSamples(); a seeded iPhone mock without it.
        // Expected: before: no clip from another device (the default sample is unchanged). After: two photos from
        // "iPhone 17": one not downloaded with a preview (content unavailable) and one downloaded (content is a file),
        // both older than the sample screenshot. The iPhone sample has none.
        let mac = MockCore(deviceName: "Mac", kind: .mac)
        let before = try await mac.history(search: "")
        XCTAssertEqual(before.filter { $0.fromDevice != nil }.count, 0)
        mac.seedReceivedSamples()
        let all = try await mac.history(search: "")
        XCTAssertEqual(all.count, before.count + 2)
        let received = all.filter { $0.fromDevice == "iPhone 17" }
        XCTAssertEqual(received.count, 2)
        let notYet = try XCTUnwrap(received.first { $0.receivedFile?.downloaded == false })
        let here = try XCTUnwrap(received.first { $0.receivedFile?.downloaded == true })
        let preview = await mac.clipThumbnail(id: notYet.id)
        XCTAssertNotNil(preview)
        let a = try await mac.clipContent(id: notYet.id), b = try await mac.clipContent(id: here.id)
        XCTAssertEqual(a, .unavailable)
        if case .file = b {} else { XCTFail("downloaded sample should be a file") }
        let shot = try XCTUnwrap(all.first { $0.text == "Screenshot 10.42.png" })
        XCTAssertTrue(received.allSatisfy { $0.copiedAt < shot.copiedAt })
        let phone = MockCore(deviceName: "iPhone", kind: .iphone)
        let phoneAll = try await phone.history(search: "")
        XCTAssertEqual(phoneAll.filter { $0.fromDevice != nil }.count, 0)
    }
}
