import XCTest
@testable import LocalPocketKit

/// MockCore's clips copied on my other devices, checked against the Rust core's behaviour
/// (lp-ffi `history` received_file, `clip_content`; lp-store `download_clip`, `expire_received`,
/// `auto_download_clips`, the preview that may come after the offer). The same scenario also runs against two real
/// cores in the Mac's ReceivedClipContractTests, which require identical results.
final class MockCoreReceivedClipTests: XCTestCase {
    private func core(_ kind: DeviceKind = .mac) -> MockCore { MockCore(deviceName: "\(kind)", kind: kind, seed: false) }
    /// Over the 200 MB cap for automatic downloads: waits for a tap on every device.
    private let overCap = MockCore.clipAutoDownloadMaxBytes + 1
    private func setPhoneLimit(_ c: MockCore, _ mb: Int) async throws {
        var s = await c.settings()
        s.phoneAutoDownloadMB = mb
        try await c.updateSettings(s)
    }
    private func get(_ c: MockCore, _ id: String) async throws -> HistoryClip {
        let all = try await c.history(search: "")
        return try XCTUnwrap(all.first { $0.id == id })
    }

    func test_received_photo_downloads_by_itself_with_its_preview() async throws {
        // Case: a 1600×1200 JPEG copied on "iPhone 17" a minute ago, with a 240×180 preview, clipboard file setting
        // 30 min, default settings, on a Mac; no tap.
        // Expected: kind image, text "Image", byteSize = data size, fromDevice "iPhone 17"; receivedFile requested
        // true, downloaded true, expiresAt ≈ now + 30 min (kept from the download); clipContent is a file with the
        // exact bytes; clipThumbnail = the preview bytes.
        let c = core()
        let data = MockCore.sampleJPEG(width: 1600, height: 1200), preview = MockCore.sampleJPEG(width: 240, height: 180)
        let id = c.simulateReceivedClip(data: data, mime: "image/jpeg", preview: preview, copiedAt: Date(timeIntervalSinceNow: -60))
        let clip = try await get(c, id)
        XCTAssertEqual(clip.kind, .image)
        XCTAssertEqual(clip.text, "Image")
        XCTAssertEqual(clip.byteSize, Int64(data.count))
        XCTAssertEqual(clip.fromDevice, "iPhone 17")
        XCTAssertEqual(clip.receivedFile?.requested, true)
        XCTAssertEqual(clip.receivedFile?.downloaded, true)
        XCTAssertEqual(clip.receivedFile?.expiresAt.timeIntervalSinceNow ?? 0, 1800, accuracy: 5)
        guard case .file(let url) = try await c.clipContent(id: id) else { return XCTFail("expected a file") }
        XCTAssertEqual(try Data(contentsOf: url), data)
        let thumb = await c.clipThumbnail(id: id)
        XCTAssertEqual(thumb, preview)
    }

    func test_received_photo_over_the_cap_arrives_not_downloaded_with_its_preview() async throws {
        // Case: a JPEG whose offer says 200 MiB + 1 byte, copied on "iPhone 17" at time T, with a 240×180 preview,
        // clipboard file setting 30 min.
        // Expected: kind image, text "Image", byteSize 200 MiB + 1, fromDevice "iPhone 17", receivedFile requested
        // false, downloaded false, expiresAt T + 30 min; clipContent .unavailable; clipThumbnail = the preview bytes.
        let c = core()
        let data = MockCore.sampleJPEG(width: 1600, height: 1200), preview = MockCore.sampleJPEG(width: 240, height: 180)
        let t = Date(timeIntervalSinceNow: -60)
        let id = c.simulateReceivedClip(data: data, mime: "image/jpeg", preview: preview, copiedAt: t, byteSize: overCap)
        let clip = try await get(c, id)
        XCTAssertEqual(clip.kind, .image)
        XCTAssertEqual(clip.text, "Image")
        XCTAssertEqual(clip.byteSize, overCap)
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
        // Case: finishClipDownloads = false; a clip over the cap (no automatic download); download; then the
        // transfer finishes.
        // Expected: after download: requested true, downloaded false, content still .unavailable, one historyChanged.
        // After finishing: downloaded true, expiresAt ≈ now + 30 min, content is a file with the exact bytes and no
        // extension (like the core's asset store), one more historyChanged.
        let c = core()
        c.finishClipDownloads = false
        let data = MockCore.sampleJPEG(width: 64, height: 48)
        let id = c.simulateReceivedClip(data: data, byteSize: overCap)
        let arrived = try await get(c, id)
        XCTAssertEqual(arrived.receivedFile?.requested, false)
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
        // Case: default finishClipDownloads; download a received video over the cap.
        // Expected: not downloaded before the tap; downloaded true straight after downloadClip; content is the file.
        let c = core()
        let id = c.simulateReceivedClip(kind: .video, text: "Lake.mov", data: Data(repeating: 7, count: 2048), mime: "video/quicktime",
                                        byteSize: overCap)
        let before = try await get(c, id)
        XCTAssertEqual(before.receivedFile?.downloaded, false)
        try await c.downloadClip(id: id)
        let clip = try await get(c, id)
        XCTAssertEqual(clip.receivedFile?.downloaded, true)
        guard case .file(let url) = try await c.clipContent(id: id) else { return XCTFail("expected a file") }
        XCTAssertEqual(try Data(contentsOf: url).count, 2048)
    }

    func test_download_after_the_copy_expired_is_not_found() async throws {
        // Case: copied 31 minutes ago (setting 30 min): outside the window, so not downloaded by itself; download.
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
        // Case: clipboard file setting 1 minute; received clips copied 30 s ago: one over the cap (never downloaded),
        // one over the cap and pinned, one that downloaded by itself just now; one copied now (downloads by itself);
        // plus a local text clip. Cleanup at now + 45 s, then at now + 120 s.
        // Expected: at +45 s the not-downloaded unpinned one (75 s since its copy) leaves History and its preview
        // goes too; the downloaded one stays (its minute counts from the download). At +120 s every unpinned
        // received clip is gone; pinned and local stay.
        let c = core()
        var s = await c.settings()
        s.clipFileMinutes = 1
        try await c.updateSettings(s)
        let old = c.simulateReceivedClip(data: Data([1]), preview: Data([0xFF]), copiedAt: Date(timeIntervalSinceNow: -30), byteSize: overCap)
        let pinned = c.simulateReceivedClip(data: Data([2]), copiedAt: Date(timeIntervalSinceNow: -30), byteSize: overCap)
        try await c.setClipPinned(id: pinned, pinned: true)
        let downloaded = c.simulateReceivedClip(data: Data([3]), copiedAt: Date(timeIntervalSinceNow: -30))
        let dl = try await get(c, downloaded)
        XCTAssertEqual(dl.receivedFile?.downloaded, true)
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
        // Case: clipboard file setting 5 minutes; a clip copied now, which downloads by itself at once.
        // Expected: kept until 5 min after the download, so between 5 min after the copy and 5 min from now.
        let c = core()
        var s = await c.settings()
        s.clipFileMinutes = 5
        try await c.updateSettings(s)
        let t = Date()
        let id = c.simulateReceivedClip(data: Data([1]), copiedAt: t)
        let clip = try await get(c, id)
        let now = Date()
        XCTAssertEqual(clip.receivedFile?.downloaded, true)
        let until = try XCTUnwrap(clip.receivedFile?.expiresAt)
        XCTAssertGreaterThanOrEqual(until, t.addingTimeInterval(300))
        XCTAssertLessThanOrEqual(until, now.addingTimeInterval(300))
    }

    func test_received_samples_for_mock_mode() async throws {
        // Case: a seeded Mac mock, then seedReceivedSamples(); a seeded iPhone mock without it.
        // Expected: before: no clip from another device (the default sample is unchanged). After: two clips from
        // "iPhone 17": a 480 MiB video over the automatic-download cap, not downloaded, with a preview (content
        // unavailable), and a photo that downloaded by itself (content is a file), both older than the sample
        // screenshot. The iPhone sample has none.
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
        XCTAssertEqual(notYet.kind, .video)
        XCTAssertEqual(notYet.byteSize, 480 * 1_048_576)
        XCTAssertEqual(notYet.receivedFile?.requested, false)
        XCTAssertEqual(here.kind, .image)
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

    // MARK: Downloading by itself (like lp-store `auto_download_clips`)

    func test_every_device_kind_downloads_a_photo_by_itself_with_default_settings() async throws {
        // Case: a 1 MiB photo from "iPhone 17" reaches a Mac, a Windows PC, an iPhone, an iPad and an Android phone,
        // each with default settings (phones: "Download automatically" Always).
        // Expected: on every one: requested true, downloaded true, content is the exact bytes.
        let data = Data(repeating: 5, count: 1_048_576)
        for kind: DeviceKind in [.mac, .windows, .iphone, .ipad, .android] {
            let c = core(kind)
            let id = c.simulateReceivedClip(data: data)
            let clip = try await get(c, id)
            XCTAssertEqual(clip.receivedFile?.requested, true, "\(kind)")
            XCTAssertEqual(clip.receivedFile?.downloaded, true, "\(kind)")
            guard case .file(let url) = try await c.clipContent(id: id) else { XCTFail("\(kind): no file"); continue }
            XCTAssertEqual(try Data(contentsOf: url), data, "\(kind)")
        }
    }

    func test_phone_setting_decides_which_sizes_download_by_themselves() async throws {
        // Case: on an iPhone and on an Android phone, for each "Download automatically" value, clips whose offers say
        // 1 byte, 5 MiB, 5 MiB + 1, 20 MiB, 20 MiB + 1, 100 MiB, 100 MiB + 1, 200 MiB and 200 MiB + 1 arrive.
        // Expected (downloaded sizes): 0 Never → none; 5 → 1 B and 5 MiB; 20 → up to 20 MiB; 100 → up to 100 MiB;
        // -1 Always → everything up to 200 MiB (the cap), never 200 MiB + 1. The others wait, not requested.
        let mib: Int64 = 1_048_576
        let sizes: [Int64] = [1, 5 * mib, 5 * mib + 1, 20 * mib, 20 * mib + 1, 100 * mib, 100 * mib + 1, 200 * mib, 200 * mib + 1]
        let table: [(mb: Int, downloaded: [Int64])] = [
            (0, []), (5, [1, 5 * mib]), (20, [1, 5 * mib, 5 * mib + 1, 20 * mib]),
            (100, [1, 5 * mib, 5 * mib + 1, 20 * mib, 20 * mib + 1, 100 * mib]),
            (-1, [1, 5 * mib, 5 * mib + 1, 20 * mib, 20 * mib + 1, 100 * mib, 100 * mib + 1, 200 * mib]),
        ]
        for kind: DeviceKind in [.iphone, .android] {
            for row in table {
                let c = core(kind)
                try await setPhoneLimit(c, row.mb)
                for size in sizes { c.simulateReceivedClip(data: Data([1]), byteSize: size) }
                let all = try await c.history(search: "")
                let got = all.filter { $0.receivedFile?.downloaded == true }.compactMap(\.byteSize).sorted()
                XCTAssertEqual(got, row.downloaded, "\(kind) \(row.mb)")
                let waiting = all.filter { $0.receivedFile?.downloaded == false }
                XCTAssertTrue(waiting.allSatisfy { $0.receivedFile?.requested == false }, "\(kind) \(row.mb)")
                XCTAssertEqual(waiting.count, sizes.count - row.downloaded.count, "\(kind) \(row.mb)")
            }
        }
    }

    func test_computers_ignore_the_phone_setting_but_keep_the_cap() async throws {
        // Case: a Mac and a Windows PC with "Download automatically" stored as 0 (Never); clips of 150 MiB,
        // 200 MiB and 200 MiB + 1 arrive.
        // Expected: 150 MiB and 200 MiB download by themselves; 200 MiB + 1 waits (not requested).
        let mib: Int64 = 1_048_576
        for kind: DeviceKind in [.mac, .windows] {
            let c = core(kind)
            try await setPhoneLimit(c, 0)
            let ids = [150 * mib, 200 * mib, 200 * mib + 1].map { c.simulateReceivedClip(data: Data([2]), byteSize: $0) }
            var states: [Bool?] = []
            for id in ids { states.append(try await get(c, id).receivedFile?.downloaded) }
            XCTAssertEqual(states, [true, true, false], "\(kind)")
        }
    }

    func test_raising_the_phone_setting_starts_waiting_downloads_and_lowering_keeps_done_ones() async throws {
        // Case: an iPhone set to 5 MB gets a 10 MiB video (waits); then it picks 20 MB; then 5 MB again; then a
        // second 10 MiB clip arrives.
        // Expected: at 5 MB the first waits (not requested); right after picking 20 MB it is downloaded; going
        // back to 5 MB keeps it downloaded; the second one waits.
        let c = core(.iphone)
        try await setPhoneLimit(c, 5)
        let first = c.simulateReceivedClip(kind: .video, data: Data([3]), byteSize: 10 * 1_048_576)
        var r = try await get(c, first).receivedFile
        XCTAssertEqual(r?.requested, false)
        XCTAssertEqual(r?.downloaded, false)
        try await setPhoneLimit(c, 20)
        r = try await get(c, first).receivedFile
        XCTAssertEqual(r?.downloaded, true)
        try await setPhoneLimit(c, 5)
        r = try await get(c, first).receivedFile
        XCTAssertEqual(r?.downloaded, true)
        let second = c.simulateReceivedClip(kind: .video, data: Data([4]), byteSize: 10 * 1_048_576)
        r = try await get(c, second).receivedFile
        XCTAssertEqual(r?.downloaded, false)
    }

    func test_nothing_downloads_by_itself_while_sharing_or_history_is_off() async throws {
        // Case: a Mac with "Share the clipboard with my devices" off gets a photo; sharing goes back on. Then
        // History goes off, a second photo arrives, History goes back on.
        // Expected: each photo waits (not requested) while its setting is off and downloads by itself as soon
        // as the setting is back on.
        let c = core()
        var s = await c.settings()
        s.clipboardSync = false
        try await c.updateSettings(s)
        let a = c.simulateReceivedClip(data: Data([5]))
        var r = try await get(c, a).receivedFile
        XCTAssertEqual(r?.requested, false)
        s.clipboardSync = true
        try await c.updateSettings(s)
        r = try await get(c, a).receivedFile
        XCTAssertEqual(r?.downloaded, true)
        s.historyEnabled = false
        try await c.updateSettings(s)
        let b = c.simulateReceivedClip(data: Data([6]))
        r = try await get(c, b).receivedFile
        XCTAssertEqual(r?.requested, false)
        s.historyEnabled = true
        try await c.updateSettings(s)
        r = try await get(c, b).receivedFile
        XCTAssertEqual(r?.downloaded, true)
    }

    func test_only_clips_inside_the_window_download_by_themselves() async throws {
        // Case: clipboard file setting 30 min; photos copied 29 min 50 s ago and 30 min 10 s ago; then any
        // settings save.
        // Expected: the first downloads by itself; the second never does (not requested), not even after the
        // save; a tap on it is CoreError.notFound.
        let c = core()
        let inside = c.simulateReceivedClip(data: Data([7]), copiedAt: Date(timeIntervalSinceNow: -(29 * 60 + 50)))
        let outside = c.simulateReceivedClip(data: Data([8]), copiedAt: Date(timeIntervalSinceNow: -(30 * 60 + 10)))
        try await setPhoneLimit(c, 100)
        let ri = try await get(c, inside).receivedFile, ro = try await get(c, outside).receivedFile
        XCTAssertEqual(ri?.downloaded, true)
        XCTAssertEqual(ro?.requested, false)
        XCTAssertEqual(ro?.downloaded, false)
        await assertThrows(.notFound) { try await c.downloadClip(id: outside) }
    }

    func test_automatic_download_shows_as_downloading_until_it_finishes() async throws {
        // Case: finishClipDownloads = false; a photo arrives; then the transfer finishes; then a tap.
        // Expected: on arrival requested true, downloaded false, content .unavailable (the row shows the
        // spinner); after finishing downloaded true with the exact bytes; the tap changes nothing.
        let c = core()
        c.finishClipDownloads = false
        let data = Data(repeating: 9, count: 100)
        let id = c.simulateReceivedClip(data: data)
        var r = try await get(c, id).receivedFile
        XCTAssertEqual(r?.requested, true)
        XCTAssertEqual(r?.downloaded, false)
        let during = try await c.clipContent(id: id)
        XCTAssertEqual(during, .unavailable)
        c.simulateClipDownloadFinished(id: id)
        r = try await get(c, id).receivedFile
        XCTAssertEqual(r?.downloaded, true)
        try await c.downloadClip(id: id)
        let after = try await get(c, id).receivedFile
        XCTAssertEqual(after, r)
        guard case .file(let url) = try await c.clipContent(id: id) else { return XCTFail("expected a file") }
        XCTAssertEqual(try Data(contentsOf: url), data)
    }

    func test_text_never_has_a_download_and_a_removed_clip_stays_removed() async throws {
        // Case: text and a link arrive on an iPhone with Always; a photo arrives and is removed from History;
        // then a settings save.
        // Expected: text and link have no receivedFile; the removed photo is not listed after the save.
        let c = core(.iphone)
        let t = c.simulateReceivedClip(kind: .text, data: Data("pickup".utf8))
        let l = c.simulateReceivedClip(kind: .link, data: Data("https://example.com".utf8))
        let tr = try await get(c, t).receivedFile, lr = try await get(c, l).receivedFile
        XCTAssertNil(tr)
        XCTAssertNil(lr)
        let photo = c.simulateReceivedClip(data: Data([1, 2]))
        try await c.removeClips(ids: [photo])
        try await setPhoneLimit(c, 100)
        let ids = try await c.history(search: "").map(\.id)
        XCTAssertFalse(ids.contains(photo))
    }
}
