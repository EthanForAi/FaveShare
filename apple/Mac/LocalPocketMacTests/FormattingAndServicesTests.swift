import XCTest
import AppKit
import LocalPocketKit
@testable import LocalPocketMac

/// Pure helpers: wording tables (Fmt, status pill, menu bar), address parsing, password strength,
/// temporary-image decisions, the quick panel, the file secret store.
@MainActor
final class StatusWordingTests: XCTestCase {
    private let me = member("Studio Mac", .mac, this: true)

    private func model(_ phase: SyncPhase, others: [DeviceInfo], online: Int = 0, pending: Int = 0, has: Bool = true,
                       removed: Bool = false) -> SyncStatusModel {
        let s = SyncStatusModel(core: MockCore(deviceName: "Mac", kind: .mac))
        s.apply(status: SyncStatus(phase: phase, onlinePeers: online, totalPeers: others.count, pendingChanges: pending),
                group: GroupState(hasGroup: has, members: [me] + others, passwordChangeRecommended: false, removedFromGroup: removed))
        return s
    }

    func test_pill_table() {
        // Case: each phase and member combination of the toolbar pill.
        // Expected: the text and tone in each row.
        let phone = member("Wen's iPhone"), away = member("iPad", .ipad, online: false), phone2 = member("Anna's iPhone")
        let rows: [(String, SyncStatusModel, String, SyncStatusModel.Tone)] = [
            ("removed", model(.noGroup, others: [], has: false, removed: true), "Removed from group", .warn),
            ("no group", model(.noGroup, others: [], has: false), "Sync not set up", .quiet),
            ("paused", model(.paused, others: [phone], online: 1), "Sync paused", .quiet),
            ("offline", model(.offline, others: [phone]), "Offline", .warn),
            ("no wifi", model(.waitingForWiFi, others: [phone]), "Waiting for Wi-Fi", .warn),
            ("alone", model(.idle, others: []), "No other devices yet", .quiet),
            ("one nearby", model(.idle, others: [phone], online: 1), "Wen's iPhone nearby", .good),
            ("syncing one", model(.syncing, others: [phone], online: 1), "Syncing with Wen's iPhone", .busy),
            ("two nearby", model(.idle, others: [phone, phone2], online: 2), "2 devices nearby", .good),
            ("one of two here", model(.idle, others: [phone, away], online: 1), "Wen's iPhone nearby", .good),
            ("one away", model(.idle, others: [away]), "iPad away", .warn),
            ("two away", model(.idle, others: [away, member("Old Mac", .mac, online: false)]), "2 devices away", .warn),
        ]
        for (label, s, text, tone) in rows {
            XCTAssertEqual(s.pill.text, text, label)
            XCTAssertEqual(s.pill.tone, tone, label)
        }
    }

    func test_menu_title_and_saved_and_delete_wording_table() {
        // Case: menu bar first line, "saved" toast and delete wording for typical states.
        // Expected: the exact strings in each row.
        let phone = member("Wen's iPhone"), away = member("Wen's iPhone", online: false)
        let rows: [(String, SyncStatusModel, String, String, String)] = [   // menu, saved, delete button
            ("no group", model(.noGroup, others: [], has: false), "Sync is not set up", "Saved to Favorites", "Delete"),
            ("removed", model(.noGroup, others: [], has: false, removed: true), "This Mac was removed from its sync group", "Saved to Favorites", "Delete"),
            ("alone", model(.idle, others: []), "No other devices yet", "Saved to Favorites", "Delete"),
            ("paused", model(.paused, others: [phone], online: 1), "Sync is paused", "Saved. It will reach your iPhone on Wi-Fi.", "Delete on all devices"),
            ("offline", model(.offline, others: [phone]), "Waiting for Wi-Fi or Ethernet", "Saved. It will reach your iPhone on Wi-Fi.", "Delete on all devices"),
            ("up to date", model(.idle, others: [phone], online: 1), "Up to date with your iPhone", "Saved. On its way to your iPhone.", "Delete on all devices"),
            ("syncing", model(.syncing, others: [phone], online: 1), "Syncing with your iPhone…", "Saved. On its way to your iPhone.", "Delete on all devices"),
            ("away, nothing waiting", model(.idle, others: [away]), "Your iPhone is away", "Saved. It will reach your iPhone on Wi-Fi.", "Delete on all devices"),
            ("away, 3 waiting", model(.idle, others: [away], pending: 3), "3 changes waiting for your iPhone", "Saved. It will reach your iPhone on Wi-Fi.", "Delete on all devices"),
            ("two others", model(.idle, others: [phone, member("Mac mini", .mac)], online: 2), "Up to date with your other devices", "Saved. On its way to your other devices.", "Delete on all devices"),
        ]
        for (label, s, menu, saved, button) in rows {
            XCTAssertEqual(s.menuTitle, menu, label)
            XCTAssertEqual(s.savedMessage, saved, label)
            XCTAssertEqual(s.deleteButtonTitle, button, label)
        }
        let alone = model(.noGroup, others: [], has: false)
        XCTAssertEqual(alone.deleteExplanation, "It moves to Recently deleted. You can restore it for 30 days.")
        XCTAssertEqual(alone.deletedToast, "Moved to Recently deleted")
        XCTAssertEqual(alone.restoredToast, "Restored")
        let synced = model(.idle, others: [phone], online: 1)
        XCTAssertEqual(synced.deleteExplanation, "It leaves your Mac and your iPhone. You can restore it from Recently deleted for 30 days.")
        XCTAssertEqual(synced.deletedToast, "Deleted on all your devices")
        XCTAssertEqual(synced.restoredToast, "Restored on all your devices")
    }

    func test_paused_in_settings_overrides_phase() async {
        // Case: the core says idle with the phone online, but Settings has sync paused (refresh reads both).
        // Expected: isPaused, pill "Sync paused", nobody reachable.
        let core = MockCore(deviceName: "Mac", kind: .mac)
        var s = await core.settings(); s.syncPaused = true
        try? await core.updateSettings(s)
        let m = SyncStatusModel(core: core)
        await m.refresh()
        XCTAssertTrue(m.isPaused)
        XCTAssertFalse(m.peerReachable)
        XCTAssertEqual(m.pill.text, "Sync paused")
    }
}

final class FmtTests: XCTestCase {
    func test_short_boundaries() {
        // Case: Fmt.short at, under and over the limit, with CJK and emoji.
        // Expected: unchanged up to n characters, else the first n characters and "…".
        XCTAssertEqual(Fmt.short("abc", 3), "abc")
        XCTAssertEqual(Fmt.short("abcd", 3), "abc…")
        XCTAssertEqual(Fmt.short("会议纪要周三", 4), "会议纪要…")
        XCTAssertEqual(Fmt.short("👨‍👩‍👧👍", 1), "👨‍👩‍👧…")
        XCTAssertEqual(Fmt.short("", 0), "")
    }

    func test_relative_just_now_boundary() {
        // Case: 0 s, 44.9 s and 45 s ago; 10 s in the future.
        // Expected: "Just now" for the first two and the future; the formatter's text from 45 s.
        let now = Date(timeIntervalSinceReferenceDate: 500_000_000)
        XCTAssertEqual(Fmt.relative(now, now: now), "Just now")
        XCTAssertEqual(Fmt.relative(now.addingTimeInterval(-44.9), now: now), "Just now")
        XCTAssertNotEqual(Fmt.relative(now.addingTimeInterval(-45), now: now), "Just now")
        XCTAssertEqual(Fmt.relative(now.addingTimeInterval(10), now: now), "Just now")
    }

    func test_member_lines_for_every_code() {
        // Case: every MemberStatusCode (online/offline where it matters) and no code.
        // Expected: the localized line in each row; no code or thisDevice → the core's text.
        func line(_ c: MemberStatusCode?, online: Bool = true, pending: Int = 0) -> String {
            Fmt.memberLine(DeviceInfo(id: "d", name: "n", kind: .iphone, isThisDevice: false, online: online, status: "core text",
                                      favoriteCount: nil, statusCode: c, pendingChanges: pending))
        }
        let rows: [(String, String, String)] = [
            ("upToDate online", line(.upToDate), "Nearby · up to date"),
            ("upToDate away", line(.upToDate, online: false), "Up to date"),
            ("sending 3", line(.sending, pending: 3), "Nearby · sending 3 changes"),
            ("sending 0", line(.sending), "Nearby · sending…"),
            ("waiting", line(.waitingForNetwork), "Off Wi-Fi · catches up when it is back"),
            ("paused", line(.paused), "Sync paused"),
            ("offline", line(.offline), "Not nearby · catches up when it is back"),
            ("update", line(.updateRequired), "Needs a FaveShare update"),
            ("receiving", line(.receiving), "Receiving…"),
            ("connected", line(.connected), "Nearby"),
            ("this device", line(.thisDevice), "core text"),
            ("no code", line(nil), "core text"),
        ]
        for (label, got, expected) in rows { XCTAssertEqual(got, expected, label) }
    }

    func test_delivery_lines_for_remaining_codes() {
        // Case: delivery codes not covered by testDeliveryLinesUseCodes, and downloading without a number.
        // Expected: the exact line in each row.
        func line(_ code: DeliveryCode, _ status: String = "x") -> String {
            Fmt.deliveryLine(DeviceDelivery(deviceId: "d", deviceName: "iPhone", deviceKind: .iphone, isThisDevice: false, status: status, ok: true, code: code))
        }
        let rows: [(DeliveryCode, String, String)] = [
            (.savedHere, "x", "Saved here"), (.sending, "x", "Sending…"), (.offline, "x", "Offline · catches up when it is back"),
            (.downloadsWhenOpened, "x", "Downloads when opened"), (.downloading, "Downloading…", "Downloading…"),
            (.differentVersion, "x", "Has a different version"), (.notPaired, "x", "Not paired"),
            (.updateRequired, "x", "Needs a FaveShare update"),
        ]
        for (code, status, expected) in rows { XCTAssertEqual(line(code, status), expected, "\(code)") }
    }

    func test_pause_reasons_and_kind_names() {
        // Case: every TransferPauseReason; every KindFilter, FavoriteKind and DeviceKind.
        // Expected: the exact texts and symbols below.
        XCTAssertEqual(Fmt.pauseReason(.noSpace(neededBytes: 5_000_000)), "Not enough space on this Mac. Free up 5 MB and it continues.")
        XCTAssertEqual(Fmt.pauseReason(.networkNotAllowed), "Sync is paused or this Mac is off the network. It continues by itself.")
        XCTAssertEqual(Fmt.pauseReason(.disconnected), "The other device went away. It continues when it is back.")
        XCTAssertEqual([KindFilter.all, .text, .links, .images, .files].map(\.title), ["All", "Text", "Links", "Images", "Files"])
        XCTAssertEqual([FavoriteKind.text, .link, .image, .video, .file, .code].map(\.localizedName), ["Text", "Link", "Image", "Video", "File", "Code"])
        let kinds: [DeviceKind] = [.mac, .iphone, .ipad, .windows, .android, .other]
        XCTAssertEqual(kinds.map(\.displayName), ["Mac", "iPhone", "iPad", "PC", "Android phone", "device"])
        XCTAssertEqual(kinds.map(\.symbol), ["laptopcomputer", "iphone", "ipad", "pc", "smartphone", "desktopcomputer"])
    }
}

final class AddressAndPasswordTests: XCTestCase {
    func test_parse_address_more_rows() {
        // Case: more typed addresses (ports at the limits, junk, brackets, spaces).
        // Expected: the host/port or nil in each row.
        let rows: [(String, String?, UInt16?)] = [
            ("host:65535", "host", 65535), ("host:65536", nil, nil), ("host:abc", nil, nil), ("host:", nil, nil),
            (":80", nil, nil), ("[::1]:8080", "::1", 8080), ("[::1]8080", nil, nil), ("[::1", nil, nil),
            ("host :80", "host", 80), ("  10.0.0.2   7000  ", "10.0.0.2", 7000), ("Mac.local:-1", nil, nil),
            ("王的Mac.local:4000", "王的Mac.local", 4000),
        ]
        for (input, host, port) in rows {
            let r = LocalAddress.parse(input)
            XCTAssertEqual(r?.host, host, "host of \(input)")
            XCTAssertEqual(r?.port, port, "port of \(input)")
        }
    }

    func test_file_secret_store_sanitizes_key_names() throws {
        // Case: a key with a slash, spaces and a colon.
        // Expected: stored as one file "lp_identity_sign_key_1" inside the folder (never a subfolder), read back.
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("lp-secrets-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }
        let s = FileSecretStore(directory: dir)
        try s.set(key: "lp/identity sign:key 1", value: Data([9]))
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: dir.path), ["lp_identity_sign_key_1"])
        XCTAssertEqual(try s.get(key: "lp/identity sign:key 1"), Data([9]))
        try s.delete(key: "missing")
    }
}

final class TemporaryImagesTests: XCTestCase {
    func test_is_temporary_table() {
        // Case: file URLs in temp, cache, Application Support, other apps' containers, our own container, and the user's folders.
        // Expected: true for temporary/cache/Application Support/other-app places, false for user folders,
        // iCloud Drive, own container and non-file URLs.
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        let own = Bundle.main.bundleIdentifier ?? "com.localpocket.mac"
        let rows: [(String, URL, Bool)] = [
            ("NSTemporaryDirectory", URL(fileURLWithPath: NSTemporaryDirectory() + "a.png"), true),
            ("/tmp", URL(fileURLWithPath: "/tmp/a.png"), true),
            ("/var/folders", URL(fileURLWithPath: "/var/folders/xy/T/a.png"), true),
            ("Caches", URL(fileURLWithPath: home + "/Library/Caches/com.tencent.xinWeChat/a.png"), true),
            ("other container", URL(fileURLWithPath: home + "/Library/Containers/com.tencent.xinWeChat/Data/a.png"), true),
            ("group container", URL(fileURLWithPath: home + "/Library/Group Containers/5A4RE8SF68.com.tencent.xinWeChat/a.png"), true),
            ("Application Support (OpenIM)", URL(fileURLWithPath: home + "/Library/Application Support/OpenCorp-ER/OpenIMData/2174131105/imageCache/msg_picture_57c0.png"), true),
            ("own container", URL(fileURLWithPath: home + "/Library/Containers/\(own)/Data/a.png"), false),
            ("iCloud Drive", URL(fileURLWithPath: home + "/Library/Mobile Documents/com~apple~CloudDocs/a.png"), false),
            ("Pictures", URL(fileURLWithPath: home + "/Pictures/a.png"), false),
            ("Desktop", URL(fileURLWithPath: home + "/Desktop/a.png"), false),
            ("Downloads", URL(fileURLWithPath: home + "/Downloads/a.png"), false),
            ("web URL", URL(string: "https://example.com/a.png")!, false),
        ]
        for (label, url, expected) in rows { XCTAssertEqual(TemporaryImages.isTemporary(url), expected, label) }
        XCTAssertTrue(TemporaryImages.isTemporaryImage(URL(fileURLWithPath: "/tmp/b.JPG")))
        XCTAssertFalse(TemporaryImages.isTemporaryImage(URL(fileURLWithPath: "/tmp/b.pdf")))
        XCTAssertEqual(TemporaryImages.normalizedPath(URL(fileURLWithPath: "/tmp/x")), "/private/tmp/x")
        XCTAssertEqual(TemporaryImages.normalizedPath(URL(fileURLWithPath: "/var/folders/x")), "/private/var/folders/x")
    }

    func test_candidate_bundle_ids_and_attribution() {
        // Case: container, team-prefixed and group.-prefixed group containers, a reverse-DNS cache folder; frontmost apps.
        // Expected: the bundle ids in path order; Finder, FaveShare and "no frontmost app" attribute to the owner, others not.
        let c = URL(fileURLWithPath: "/Users/u/Library/Containers/com.tencent.xinWeChat/Data/tmp/a.png")
        XCTAssertEqual(TemporaryImages.candidateBundleIds(in: c), ["com.tencent.xinWeChat"])
        let g = URL(fileURLWithPath: "/Users/u/Library/Group Containers/5A4RE8SF68.com.tencent.xinWeChat/a.png")
        XCTAssertEqual(TemporaryImages.candidateBundleIds(in: g), ["com.tencent.xinWeChat"], "team prefix dropped, prefixed name not a bundle id")
        let gg = URL(fileURLWithPath: "/Users/u/Library/Group Containers/group.com.openai.chat/a.png")
        XCTAssertEqual(TemporaryImages.candidateBundleIds(in: gg).first, "com.openai.chat")
        let cache = URL(fileURLWithPath: "/Users/u/Library/Caches/com.openai.chat/x/a.png")
        XCTAssertEqual(TemporaryImages.candidateBundleIds(in: cache), ["com.openai.chat"])
        XCTAssertTrue(TemporaryImages.shouldAttributeToOwner(frontmostBundleId: nil))
        XCTAssertTrue(TemporaryImages.shouldAttributeToOwner(frontmostBundleId: "com.apple.finder"))
        XCTAssertTrue(TemporaryImages.shouldAttributeToOwner(frontmostBundleId: Bundle.main.bundleIdentifier))
        XCTAssertFalse(TemporaryImages.shouldAttributeToOwner(frontmostBundleId: "com.tencent.xinWeChat"))
    }

    func test_icon_detection_and_normalization() {
        // Case: a 256×256 PNG (icon size), a 300×200 PNG, garbage bytes.
        // Expected: icon true / false / false; normalized keeps PNGs as image/png and refuses garbage.
        XCTAssertTrue(TemporaryImages.looksLikeFileIcon(pngData(256, 256)))
        XCTAssertFalse(TemporaryImages.looksLikeFileIcon(pngData(300, 200)))
        XCTAssertFalse(TemporaryImages.looksLikeFileIcon(Data("nope".utf8)))
        XCTAssertEqual(TemporaryImages.normalized(pngData(3, 2))?.mime, "image/png")
        XCTAssertNil(TemporaryImages.normalized(Data("nope".utf8)))
    }

    func test_decide_table() throws {
        // Case: a PDF in /tmp; a real PNG in the temp folder; a PNG in the user's home (not temporary);
        // an unreadable temp image with a pasteboard picture; the same with an icon-sized pasteboard picture;
        // a temp ".png" that holds no image.
        // Expected: keep, cache (image/png), keep, cache from the pasteboard, keep, keep.
        let tmp = FileManager.default.temporaryDirectory.appendingPathComponent("lp-ti-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tmp, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tmp) }
        let png = tmp.appendingPathComponent("chat.png"); try pngData(30, 20).write(to: png)
        let fake = tmp.appendingPathComponent("fake.png"); try Data("text".utf8).write(to: fake)
        let missing = tmp.appendingPathComponent("gone.png")
        XCTAssertEqual(TemporaryImages.decide(for: URL(fileURLWithPath: "/tmp/a.pdf"), pasteboardImage: nil), .keepReference)
        guard case .cache(_, let mime) = TemporaryImages.decide(for: png, pasteboardImage: nil) else { return XCTFail("png") }
        XCTAssertEqual(mime, "image/png")
        let home = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Desktop/never-read.png")
        XCTAssertEqual(TemporaryImages.decide(for: home, pasteboardImage: nil), .keepReference)
        guard case .cache = TemporaryImages.decide(for: missing, pasteboardImage: (pngData(30, 20), "image/png")) else { return XCTFail("pb") }
        XCTAssertEqual(TemporaryImages.decide(for: missing, pasteboardImage: (pngData(128, 128), "image/png")), .keepReference)
        XCTAssertEqual(TemporaryImages.decide(for: fake, pasteboardImage: nil), .keepReference)
    }

    func test_app_support_chat_image_becomes_temporary_copy() throws {
        // Case: an Electron chat app (OpenIM "OpenCorp-ER") copies a picture as a file URL into its
        // ~/Library/Application Support/…/imageCache folder. (1) App Store build: the file can't be read,
        // the pasteboard carries the picture. (2) Direct build: the file is readable (simulated with a real
        // file in an "Application Support" folder under the temp dir). (3) App Store build, nothing else on
        // the pasteboard. (4) a PDF in the same folder.
        // Expected: (1) one image clip (temporary copy), not a name-only file; (2) one image clip from the
        // file's bytes; (3) the name-only file clip as before; (4) a name-only file clip (only images are copied).
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        let unreadable = URL(fileURLWithPath: home + "/Library/Application Support/OpenCorp-ER-lp-test-\(UUID().uuidString)/OpenIMData/1/imageCache/msg_picture_57c0.png")
        let clips1 = ClipboardReader.clips(from: .files([unreadable]), sourceApp: "OpenCorp-ER", fullFileAccess: false,
                                           pasteboardImage: (pngData(40, 30), "image/png"))
        XCTAssertEqual(clips1.count, 1)
        guard case .imageData(_, let mime) = clips1.first?.content else { return XCTFail("expected a temporary copy, got \(String(describing: clips1.first?.content))") }
        XCTAssertEqual(mime, "image/png"); XCTAssertEqual(clips1.first?.sourceApp, "OpenCorp-ER")

        let tmp = FileManager.default.temporaryDirectory.appendingPathComponent("lp-as-\(UUID().uuidString)/Library/Application Support/OpenCorp-ER/imageCache", isDirectory: true)
        try FileManager.default.createDirectory(at: tmp, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tmp.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()) }
        let file = tmp.appendingPathComponent("msg_picture_1.jpg"); try pngData(50, 20).write(to: file)
        guard case .imageData = ClipboardReader.clips(from: .files([file]), sourceApp: "OpenCorp-ER", fullFileAccess: true).first?.content
        else { return XCTFail("readable Application Support image should be copied") }

        guard case .file(_, _, let nameOnly) = ClipboardReader.clips(from: .files([unreadable]), sourceApp: nil, fullFileAccess: false).first?.content
        else { return XCTFail("no picture anywhere: file clip expected") }
        XCTAssertTrue(nameOnly)
        let pdf = unreadable.deletingLastPathComponent().appendingPathComponent("doc.pdf")
        guard case .file = ClipboardReader.clips(from: .files([pdf]), sourceApp: nil, fullFileAccess: false,
                                                 pasteboardImage: (pngData(40, 30), "image/png")).first?.content
        else { return XCTFail("a PDF stays a file clip") }
    }

    func test_clips_cap_twenty_files_and_one_image_clip_per_capture() throws {
        // Case: 25 files copied at once (Direct build); an image capture; a code capture.
        // Expected: the first 20 become file clips with bookmarks; one image clip; one code clip with the source app.
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("lp-many-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let urls = try (0..<25).map { i -> URL in
            let u = dir.appendingPathComponent("doc\(i).txt"); try Data("\(i)".utf8).write(to: u); return u
        }
        let clips = ClipboardReader.clips(from: .files(urls), sourceApp: "Finder", fullFileAccess: true)
        XCTAssertEqual(clips.count, 20)
        guard case .file(let u, let bm, let nameOnly) = clips.last?.content else { return XCTFail() }
        XCTAssertEqual(u.lastPathComponent, "doc19.txt"); XCTAssertNotNil(bm); XCTAssertFalse(nameOnly)
        XCTAssertEqual(ClipboardReader.clips(from: .image(pngData(), mime: "image/png"), sourceApp: nil, fullFileAccess: true).count, 1)
        let code = ClipboardReader.clips(from: .code("git push"), sourceApp: "Terminal", fullFileAccess: false)
        guard case .code(let t) = code.first?.content else { return XCTFail() }
        XCTAssertEqual(t, "git push"); XCTAssertEqual(code.first?.sourceApp, "Terminal")
    }
}

@MainActor
final class QuickPanelPrepareTests: XCTestCase {
    func test_prepare_clears_query_and_bumps_presentation() async {
        // Case: the panel had the query "price" and row 1 highlighted; it opens again.
        // Expected: presentation +1, empty query, index 0; Enter with no results does nothing.
        let q = QuickPanelModel(core: MockCore(deviceName: "Mac", kind: .mac, seed: false))
        XCTAssertEqual(q.handle(.enter), .none)
        q.query = "price"
        q.index = 1
        let p = q.presentation
        q.prepare()
        XCTAssertEqual(q.presentation, p + 1)
        XCTAssertEqual(q.query, "")
        XCTAssertEqual(q.index, 0)
        q.prepare()
        XCTAssertEqual(q.presentation, p + 2)
    }
}
