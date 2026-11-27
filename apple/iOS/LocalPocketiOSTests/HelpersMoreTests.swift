import XCTest
import UIKit
import UniformTypeIdentifiers
import LocalPocketKit
@testable import LocalPocketiOS

/// Formatting, classification, clipboard and file helpers of the iPhone app (no core, no UI).
@MainActor
final class HelpersMoreTests: XCTestCase {
    private var temp: [URL] = []
    override func tearDown() {
        for u in temp { try? FileManager.default.removeItem(at: u) }
        temp = []
    }
    private func tempDir() throws -> URL {
        let d = FileManager.default.temporaryDirectory.appendingPathComponent("lp-helpers-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: d, withIntermediateDirectories: true)
        temp.append(d)
        return d
    }

    // MARK: Fmt

    func testBytesAndRelative() {
        // Case: Fmt.bytes(nil), Fmt.bytes(0), 5 MB; Fmt.relative for now and 30 s ago.
        // Expected: "", "Zero KB", "5 MB"; "Just now" for both (under a minute).
        XCTAssertEqual(Fmt.bytes(nil), "")
        XCTAssertEqual(Fmt.bytes(0), ByteCountFormatter.string(fromByteCount: 0, countStyle: .file))
        XCTAssertEqual(Fmt.bytes(5_000_000), "5 MB")
        XCTAssertEqual(Fmt.relative(Date()), "Just now")
        XCTAssertEqual(Fmt.relative(Date().addingTimeInterval(-30)), "Just now")
        XCTAssertEqual(Fmt.relative(Date().addingTimeInterval(30)), "Just now")
        XCTAssertNotEqual(Fmt.relative(Date().addingTimeInterval(-3600)), "Just now")
    }

    func testMemberLineForEveryStatusCode() {
        // Case: DeviceInfo with each status code (online / pending varying), and nil / thisDevice.
        // Expected: the localized line for each; nil and thisDevice fall back to the core's text.
        func dev(_ code: MemberStatusCode?, online: Bool = true, pending: Int = 0) -> DeviceInfo {
            DeviceInfo(id: "d", name: "Mac", kind: .mac, isThisDevice: false, online: online, status: "core text", favoriteCount: nil,
                       statusCode: code, pendingChanges: pending)
        }
        let rows: [(DeviceInfo, String)] = [
            (dev(.upToDate), "Nearby · up to date"),
            (dev(.upToDate, online: false), "Up to date"),
            (dev(.sending, pending: 3), "Nearby · sending 3 changes"),
            (dev(.sending), "Nearby · sending…"),
            (dev(.waitingForNetwork), "Off Wi-Fi · catches up when it is back"),
            (dev(.paused), "Sync paused"),
            (dev(.offline, online: false), "Not nearby · catches up when it is back"),
            (dev(.updateRequired), "Needs a FaveShare update"),
            (dev(.receiving), "Receiving…"),
            (dev(.connected), "Nearby"),
            (dev(.thisDevice), "core text"),
            (dev(nil), "core text"),
        ]
        for (d, expected) in rows { XCTAssertEqual(Fmt.memberLine(d), expected, "\(String(describing: d.statusCode))") }
    }

    // MARK: Text classification and pasted content

    func testLinkClassificationEdges() {
        // Case: link candidates.
        // Expected: the URL (normalised to https for bare domains) or nil, per row.
        let rows: [(String, String?)] = [
            ("HTTPS://Example.com/a", "HTTPS://Example.com/a"),
            ("http://localhost:8080", "http://localhost:8080"),
            ("example.co.uk", "https://example.co.uk"),
            ("sub.example.com/path?q=1", "https://sub.example.com/path?q=1"),
            ("https://", nil),
            ("mailto:a@example.com", nil),
            ("example", nil),
            ("1.2.3", nil),
            ("example.c", nil),
            ("a.example\nb.example", nil),
            ("", nil),
            ("   ", nil),
        ]
        for (s, expected) in rows { XCTAssertEqual(TextClassifier.link(from: s)?.absoluteString, expected, s) }
    }

    func testCodeHeuristicMarkersAndLength() {
        // Case: each marker; a 399- and 400-character string with a marker; plain prose.
        // Expected: markers → code under 400 characters; at 400 or more → not code; prose → not code.
        for s in ["a && b", "$ ls", "npm i", "git status", "func x()", "a => b", "f();", "if { x }", "</div>"] {
            XCTAssertTrue(TextClassifier.looksLikeCode(s), s)
        }
        XCTAssertTrue(TextClassifier.looksLikeCode(String(repeating: "x", count: 397) + "=>"), "399 characters")
        XCTAssertFalse(TextClassifier.looksLikeCode(String(repeating: "x", count: 398) + "=>"), "400 characters")
        XCTAssertFalse(TextClassifier.looksLikeCode("Thanks, see you at 10."))
    }

    func testPastedContentKeepsOriginalTextAndFileKinds() throws {
        // Case: from(string:) keeps surrounding spaces of plain text; asClip for an image file and a PDF.
        // Expected: .text("  hi  "); a .png file → imageData with mime image/png; a .pdf → .file reference (not name-only).
        XCTAssertEqual(PastedContent.from(string: "  hi  "), .text("  hi  "))
        XCTAssertEqual(PastedContent.from(string: " example.com "), .link(URL(string: "https://example.com")!))
        let dir = try tempDir()
        let png = dir.appendingPathComponent("shot.png")
        let img = UIGraphicsImageRenderer(size: CGSize(width: 4, height: 4)).image { ctx in UIColor.red.setFill(); ctx.fill(CGRect(x: 0, y: 0, width: 4, height: 4)) }
        try XCTUnwrap(img.pngData()).write(to: png)
        if case .imageData(let d, let mime) = PastedContent.file(png).asClip.content {
            XCTAssertEqual(mime, "image/png")
            XCTAssertEqual(d, try Data(contentsOf: png))
        } else { XCTFail("png is recorded as image data") }
        let pdf = dir.appendingPathComponent("doc.pdf")
        try Data("%PDF".utf8).write(to: pdf)
        if case .file(let url, let bookmark, let nameOnly) = PastedContent.file(pdf).asClip.content {
            XCTAssertEqual(url, pdf)
            XCTAssertNil(bookmark)
            XCTAssertFalse(nameOnly)
        } else { XCTFail("pdf is recorded as a file") }
    }

    // MARK: Clipboard reader (private pasteboards only)

    func testClipboardReaderFirstReadAndKinds() {
        // Case: a fresh defaults suite; a pasteboard with only whitespace, then a URL, then code, then nothing new.
        // Expected: whitespace → nil (but the change count is remembered); URL → .link; code → .code; unchanged → nil.
        let pb = UIPasteboard.withUniqueName()
        defer { UIPasteboard.remove(withName: pb.name) }
        let defaults = UserDefaults(suiteName: "lp-cb-\(UUID().uuidString)")!
        pb.string = "   "
        XCTAssertNil(ClipboardReader.readIfChanged(pb, defaults: defaults))
        XCTAssertNil(ClipboardReader.readIfChanged(pb, defaults: defaults))
        pb.url = URL(string: "https://example.com/menu")!
        if case .link(let s) = ClipboardReader.readIfChanged(pb, defaults: defaults)?.content { XCTAssertEqual(s, "https://example.com/menu") } else { XCTFail("url") }
        pb.string = "git pull && make"
        if case .code(let s) = ClipboardReader.readIfChanged(pb, defaults: defaults)?.content { XCTAssertEqual(s, "git pull && make") } else { XCTFail("code") }
        XCTAssertNil(ClipboardReader.readIfChanged(pb, defaults: defaults))
    }

    func testClipboardReaderImageAndEmpty() {
        // Case: an image on the pasteboard; then an emptied pasteboard.
        // Expected: image → imageData with mime image/png; empty → nil.
        let pb = UIPasteboard.withUniqueName()
        defer { UIPasteboard.remove(withName: pb.name) }
        let defaults = UserDefaults(suiteName: "lp-cb-\(UUID().uuidString)")!
        pb.image = UIGraphicsImageRenderer(size: CGSize(width: 2, height: 2)).image { _ in }
        if case .imageData(_, let mime) = ClipboardReader.readIfChanged(pb, defaults: defaults)?.content { XCTAssertEqual(mime, "image/png") } else { XCTFail("image") }
        pb.items = []
        XCTAssertNil(ClipboardReader.readIfChanged(pb, defaults: defaults))
    }

    func testMarkOwnWriteSkipsOurOwnCopy() {
        // Case: the app copies something itself (Copy in History), then marks its own write.
        // Expected: the next read is nil: our own copy is not recorded again.
        let pb = UIPasteboard.withUniqueName()
        defer { UIPasteboard.remove(withName: pb.name) }
        let defaults = UserDefaults(suiteName: "lp-cb-\(UUID().uuidString)")!
        pb.string = "copied by FaveShare"
        ClipboardReader.markOwnWrite(pb, defaults: defaults)
        XCTAssertNil(ClipboardReader.readIfChanged(pb, defaults: defaults))
    }

    // MARK: Password strength

    func testPasswordStrengthBoundaries() {
        // Case: lengths and character classes around the thresholds (10 chars; score 24 / 32; < 5 unique).
        // Expected: the level in each row.
        let rows: [(String, PasswordStrength)] = [
            ("", .tooShort), ("abcdefghi", .tooShort), ("家家家家家家家家家", .tooShort),
            ("abcdefghij", .weak), ("abcdaaaaaa", .weak), ("家家家家家家家家家家", .weak),
            ("abcdefghija", .fair), ("abcdefghi1", .fair), ("Abcdefghij1", .fair),
            ("Abcdefgh1!", .strong), ("Abcdefghi1!", .strong),
        ]
        for (pw, expected) in rows { XCTAssertEqual(PasswordStrength.evaluate(pw), expected, pw) }
        XCTAssertEqual(PasswordStrength.allLevels.map(\.fraction), [0.12, 0.38, 0.7, 1])
    }

    // MARK: Manual address

    func testManualAddressParsing() {
        // Case: addresses typed in "Enter the Mac's address" with the default port field (47600).
        // Expected: the host and port in each row, or nil.
        let sheet = ManualAddressSheet { _ in }
        let rows: [(String, String?, UInt16?)] = [
            ("192.168.1.20", "192.168.1.20", 47600),
            (" 192.168.1.20:47700 ", "192.168.1.20", 47700),
            ("Studio-Mac.local", "Studio-Mac.local", 47600),
            ("[fe80::1]:47601", "fe80::1", 47601),
            ("[::1]", "::1", 47600),
            ("fe80::1", "fe80::1", 47600),
            ("host:0", nil, nil),
            ("host:70000", nil, nil),
            ("host:abc", nil, nil),
            ("", nil, nil),
            ("my mac", nil, nil),
            (":47600", nil, nil),
        ]
        for (raw, host, port) in rows {
            let e = sheet.parse(raw)
            XCTAssertEqual(e?.host, host, raw)
            XCTAssertEqual(e?.port, port, raw)
            if let e { XCTAssertEqual(e.kind, .mac, raw) }
        }
    }

    // MARK: History rows (received clips)

    private func clip(text: String = "Menu.pdf", kind: FavoriteKind = .file, from: String? = nil, app: String? = nil,
                      received: ReceivedFile? = nil, missing: Bool = false) -> HistoryClip {
        HistoryClip(id: "c1", kind: kind, text: text, sourceApp: app, copiedAt: Date(), byteSize: 10, storedAs: "", pinned: false,
                    sourceMissing: missing, favorited: false, fromDevice: from, receivedFile: received)
    }

    func testHistoryRowMetaLines() {
        // Case: a local clip; one from "Studio Mac" via Safari; a received file not downloaded yet; downloaded; missing source.
        // Expected: "Just now"; "Just now · From Studio Mac · Safari"; "… · Download until <time>"; "… · Here until <time>";
        // "Original file is missing".
        let until = Date().addingTimeInterval(1800)
        let t = until.formatted(date: .omitted, time: .shortened)
        let row = { (c: HistoryClip) in HistoryRow(clip: c, onStar: {}, onCopy: {}).meta }
        XCTAssertEqual(row(clip()), "Just now")
        XCTAssertEqual(row(clip(from: "Studio Mac", app: "Safari")), "Just now · From Studio Mac · Safari")
        XCTAssertEqual(row(clip(from: "Studio Mac", received: ReceivedFile(requested: false, downloaded: false, expiresAt: until))),
                       "Just now · From Studio Mac · Download until \(t)")
        XCTAssertEqual(row(clip(from: "Studio Mac", received: ReceivedFile(requested: true, downloaded: true, expiresAt: until))),
                       "Just now · From Studio Mac · Here until \(t)")
        XCTAssertEqual(row(clip(missing: true)), "Original file is missing")
    }

    func testClipFilesNaming() throws {
        // Case: a cached clip file named by hash (no extension): text "Menu" with mime application/pdf; an image clip with
        // no name; a file that already has an extension; a name with a slash.
        // Expected: "Menu.pdf"; "Item.png"; the file itself; "a-b.pdf"; the named file has the same bytes.
        let dir = try tempDir()
        let raw = dir.appendingPathComponent("3f2a9c")
        try Data("pdf".utf8).write(to: raw)
        func c(_ id: String, _ text: String, _ kind: FavoriteKind, _ mime: String?) -> HistoryClip {
            HistoryClip(id: id, kind: kind, text: text, sourceApp: nil, copiedAt: Date(), byteSize: 3, storedAs: "", pinned: false,
                        sourceMissing: false, favorited: false, mime: mime)
        }
        let id = UUID().uuidString
        let pdf = ClipFiles.named(raw, clip: c(id + "a", "Menu", .file, "application/pdf"))
        XCTAssertEqual(pdf.lastPathComponent, "Menu.pdf")
        XCTAssertEqual(try Data(contentsOf: pdf), Data("pdf".utf8))
        XCTAssertEqual(ClipFiles.named(raw, clip: c(id + "b", "  ", .image, nil)).lastPathComponent, "Item.png")
        XCTAssertEqual(ClipFiles.named(raw, clip: c(id + "c", "a/b", .file, "application/pdf")).lastPathComponent, "a-b.pdf")
        XCTAssertEqual(ClipFiles.named(raw, clip: c(id + "d", "Notes", .file, nil)), raw, "no extension known: the file itself")
        let withExt = dir.appendingPathComponent("x.mov")
        try Data().write(to: withExt)
        XCTAssertEqual(ClipFiles.named(withExt, clip: c(id + "e", "Clip", .video, nil)), withExt)
    }

    // MARK: Pasteboard files (videos/images as bytes)

    func testContentTypeFromNameMimeAndBytes() {
        // Case: a hash-named asset with: a filename, a MIME type, QuickTime / MP4 ftyp bytes, PNG bytes, nothing useful.
        // Expected: the type in each row.
        let url = URL(fileURLWithPath: "/tmp/3f2a9c")
        let qt = Data([0, 0, 0, 20]) + Data("ftypqt  ".utf8) + Data(count: 8)
        let mp4 = Data([0, 0, 0, 20]) + Data("ftypisom".utf8) + Data(count: 8)
        let png = UIGraphicsImageRenderer(size: CGSize(width: 1, height: 1)).image { _ in }.pngData()!
        XCTAssertEqual(PasteboardFile.contentType(url: url, filename: "clip.mov", mime: nil, kind: .video, data: mp4), .quickTimeMovie)
        XCTAssertEqual(PasteboardFile.contentType(url: url, filename: "clip.txt", mime: "video/mp4", kind: .video, data: qt), .mpeg4Movie)
        XCTAssertEqual(PasteboardFile.contentType(url: url, filename: nil, mime: nil, kind: .video, data: qt), .quickTimeMovie)
        XCTAssertEqual(PasteboardFile.contentType(url: url, filename: nil, mime: nil, kind: .video, data: mp4), .mpeg4Movie)
        XCTAssertEqual(PasteboardFile.contentType(url: url, filename: nil, mime: nil, kind: .video, data: Data([1, 2])), .mpeg4Movie)
        XCTAssertEqual(PasteboardFile.contentType(url: url, filename: "a.jpg", mime: nil, kind: .image, data: png), .jpeg)
        XCTAssertEqual(PasteboardFile.contentType(url: url, filename: nil, mime: "image/heic", kind: .image, data: png), .heic)
        XCTAssertEqual(PasteboardFile.contentType(url: url, filename: nil, mime: nil, kind: .image, data: png), .png)
        XCTAssertEqual(PasteboardFile.contentType(url: url, filename: nil, mime: nil, kind: .image, data: Data([9])), .png)
        XCTAssertEqual(PasteboardFile.contentType(url: url, filename: "a.mov", mime: nil, kind: .image, data: png), .png,
                       "a movie extension is not taken for an image")
    }

    func testPasteboardWriteVideoOffersBothMovieForms() throws {
        // Case: write a QuickTime video to a private pasteboard.
        // Expected: one item holding the same bytes as com.apple.quicktime-movie and public.mpeg-4.
        let dir = try tempDir()
        let f = dir.appendingPathComponent("v")
        let bytes = Data([0, 0, 0, 20]) + Data("ftypqt  ".utf8) + Data(count: 8)
        try bytes.write(to: f)
        let pb = UIPasteboard.withUniqueName()
        defer { UIPasteboard.remove(withName: pb.name) }
        XCTAssertTrue(PasteboardFile.write(f, kind: .video, filename: "clip.mov", to: pb))
        XCTAssertEqual(pb.numberOfItems, 1)
        XCTAssertEqual(pb.data(forPasteboardType: UTType.quickTimeMovie.identifier), bytes)
        XCTAssertEqual(pb.data(forPasteboardType: UTType.mpeg4Movie.identifier), bytes)
    }

    func testPasteboardWriteEmptyVideoFallsBackToProvider() throws {
        // Case: a zero-byte "video" (nothing to paste as bytes).
        // Expected: written through an item provider (true), one item.
        let dir = try tempDir()
        let f = dir.appendingPathComponent("empty.mov")
        try Data().write(to: f)
        let pb = UIPasteboard.withUniqueName()
        defer { UIPasteboard.remove(withName: pb.name) }
        XCTAssertTrue(PasteboardFile.write(f, kind: .video, to: pb))
        XCTAssertEqual(pb.numberOfItems, 1)
    }

    func testPasteboardWriteMissingFileFails() {
        // Case: a document whose file is gone.
        // Expected: false (History then says the copy is no longer available).
        let pb = UIPasteboard.withUniqueName()
        defer { UIPasteboard.remove(withName: pb.name) }
        XCTAssertFalse(PasteboardFile.write(URL(fileURLWithPath: "/nonexistent/\(UUID().uuidString)"), kind: .file, to: pb))
    }

    func testNamedCopyReplacesSlashesAndKeepsSameName() throws {
        // Case: namedCopy with "Q4/Q1 prices.pdf"; with an empty name; with the file's own name.
        // Expected: "Q4-Q1 prices.pdf" with the same bytes; the original URL for the other two.
        let dir = try tempDir()
        let asset = dir.appendingPathComponent("3f2a9c")
        try Data("x".utf8).write(to: asset)
        let named = try ShareService.namedCopy(of: asset, filename: "Q4/Q1 prices.pdf")
        XCTAssertEqual(named.lastPathComponent, "Q4-Q1 prices.pdf")
        XCTAssertEqual(try Data(contentsOf: named), Data("x".utf8))
        XCTAssertEqual(try ShareService.namedCopy(of: asset, filename: ""), asset)
        XCTAssertEqual(try ShareService.namedCopy(of: asset, filename: "3f2a9c"), asset)
    }
}

private extension PasswordStrength {
    static var allLevels: [PasswordStrength] { [.tooShort, .weak, .fair, .strong] }
}
