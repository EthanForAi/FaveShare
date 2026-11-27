import XCTest
import LocalPocketKit
import LocalPocketInbox
@testable import LocalPocketPlatform

/// The Share Extension side of the hand-over: `InboxWriter`, `InboxManifest`, `CollectionsSnapshot`
/// and `AppGroup` paths. Everything happens in a throw-away directory that stands in for the App Group.
final class InboxWriterManifestTests: XCTestCase {
    private var root: URL!
    private var group: AppGroup!
    private var writer: InboxWriter!

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("lp-inbox-w-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        group = AppGroup(root: root)
        writer = InboxWriter(group: group)
    }

    override func tearDownWithError() throws { try? FileManager.default.removeItem(at: root) }

    private func inboxFolders() -> [URL] {
        (try? FileManager.default.contentsOfDirectory(at: group.inboxURL, includingPropertiesForKeys: nil)) ?? []
    }
    private func contents(_ dir: URL) -> [String] {
        ((try? FileManager.default.contentsOfDirectory(atPath: dir.path)) ?? []).sorted()
    }
    private func manifest(in dir: URL) throws -> InboxManifest {
        try InboxManifest.decode(Data(contentsOf: dir.appendingPathComponent("manifest.json")))
    }
    private func makeSource(_ name: String, data: Data = Data(repeating: 7, count: 64)) throws -> URL {
        let dir = root.appendingPathComponent("src-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let url = dir.appendingPathComponent(name)
        try data.write(to: url)
        return url
    }

    // MARK: AppGroup

    func testAppGroupPathsFromAnInjectedRoot() {
        // Case: an AppGroup built on a given root directory.
        // Expected: the inbox is "<root>/inbox", the collections snapshot "<root>/collections.json",
        // and the group identifier is the one both targets are signed with.
        let g = AppGroup(root: URL(fileURLWithPath: "/tmp/lp-root", isDirectory: true))
        XCTAssertEqual(g.root.path, "/tmp/lp-root")
        XCTAssertEqual(g.inboxURL.path, "/tmp/lp-root/inbox")
        XCTAssertEqual(g.collectionsSnapshotURL.path, "/tmp/lp-root/collections.json")
        XCTAssertEqual(AppGroup.identifier, "group.com.localpocket.shared")
    }

    func testSharedUsesTheContainerWhenProvisioned() {
        // Case: the system returns a container for the group identifier.
        // Expected: that container is the root, and it was asked for with the group identifier.
        let fm = StubFileManager()
        fm.container = URL(fileURLWithPath: "/tmp/lp-container", isDirectory: true)
        let g = AppGroup.shared(fileManager: fm)
        XCTAssertEqual(g.root.path, "/tmp/lp-container")
        XCTAssertEqual(fm.askedIdentifiers, ["group.com.localpocket.shared"])
    }

    func testSharedFallsBackToApplicationSupportThenTemporary() {
        // Case: no container (unsigned build): first with a usable Application Support directory, then without one.
        // Expected: "<Application Support>/LocalPocketShared"; if that cannot be resolved, "<temporary>/LocalPocketShared".
        let fm = StubFileManager()
        fm.container = nil
        fm.applicationSupport = URL(fileURLWithPath: "/tmp/lp-appsupport", isDirectory: true)
        XCTAssertEqual(AppGroup.shared(fileManager: fm).root.path, "/tmp/lp-appsupport/LocalPocketShared")
        fm.applicationSupport = nil
        fm.temporary = URL(fileURLWithPath: "/tmp/lp-temporary", isDirectory: true)
        XCTAssertEqual(AppGroup.shared(fileManager: fm).root.path, "/tmp/lp-temporary/LocalPocketShared")
    }

    // MARK: Text and links

    func testWriteTextStoresTheTextAsGiven() throws {
        // Case: share a text with a title, a collection and a source app.
        // Expected: a new folder named with a UUID that holds only manifest.json: version 1, type
        // text, the text unchanged (not trimmed), title / collection / source app as given, no
        // payload or URL, created "now" (within the test's time window, to the second).
        let before = Date().addingTimeInterval(-1)
        let dir = try writer.writeText("  Thanks,\nsee you Monday  ", title: "Reply", collectionId: "c1", sourceApp: "com.apple.MobileSMS")
        let after = Date().addingTimeInterval(1)
        XCTAssertNotNil(UUID(uuidString: dir.lastPathComponent))
        XCTAssertEqual(dir.deletingLastPathComponent().path, group.inboxURL.path)
        XCTAssertEqual(contents(dir), ["manifest.json"])
        let m = try manifest(in: dir)
        XCTAssertEqual(m.version, 1)
        XCTAssertEqual(m.type, .text)
        XCTAssertEqual(m.text, "  Thanks,\nsee you Monday  ")
        XCTAssertEqual(m.title, "Reply")
        XCTAssertEqual(m.collectionId, "c1")
        XCTAssertEqual(m.sourceApp, "com.apple.MobileSMS")
        XCTAssertNil(m.payloadFile)
        XCTAssertNil(m.originalFilename)
        XCTAssertNil(m.url)
        XCTAssertTrue(m.createdAt >= before && m.createdAt <= after, "\(m.createdAt)")
    }

    func testWriteTextRejectsEveryKindOfBlankText() {
        // Case: an empty text and texts made only of spaces, tabs and line breaks.
        // Expected: WriteError.emptyText each time, and nothing is written (the inbox stays empty).
        for blank in ["", " ", "\n", "\t \n  ", "\u{00A0}"] {
            XCTAssertThrowsError(try writer.writeText(blank, collectionId: nil), "\"\(blank)\"") { error in
                XCTAssertEqual(error as? InboxWriter.WriteError, .emptyText)
            }
        }
        XCTAssertEqual(inboxFolders().count, 0)
    }

    func testWriteTextKeepsHugeAndUnicodeTextIntact() throws {
        // Case: a 2,000,000-character text; a text with CJK, emoji sequences, right-to-left text, quotes and backslashes.
        // Expected: both read back from the manifest exactly as written.
        let huge = String(repeating: "0123456789", count: 200_000)
        let hugeDir = try writer.writeText(huge, collectionId: nil)
        XCTAssertEqual(try manifest(in: hugeDir).text, huge)
        let mixed = "课程介绍 🎉👨‍👩‍👧 مرحبا \"quoted\" \\ back\\slash \u{2028} end"
        let mixedDir = try writer.writeText(mixed, title: "标题", collectionId: nil)
        let m = try manifest(in: mixedDir)
        XCTAssertEqual(m.text, mixed)
        XCTAssertEqual(m.title, "标题")
    }

    func testWriteLinkStoresTheAbsoluteURL() throws {
        // Case: share a web link with query and fragment, with a page title; and a link without a title.
        // Expected: type link, `url` is the absolute string, no text and no payload; the title is kept or nil.
        let url = try XCTUnwrap(URL(string: "https://example.com/path/page?x=1&y=%E8%AF%BE#top"))
        let dir = try writer.writeLink(url, title: "Example page", collectionId: nil, sourceApp: "Safari")
        let m = try manifest(in: dir)
        XCTAssertEqual(m.type, .link)
        XCTAssertEqual(m.url, "https://example.com/path/page?x=1&y=%E8%AF%BE#top")
        XCTAssertEqual(m.title, "Example page")
        XCTAssertEqual(m.sourceApp, "Safari")
        XCTAssertNil(m.text)
        XCTAssertNil(m.payloadFile)
        XCTAssertNil(m.collectionId)
        XCTAssertEqual(contents(dir), ["manifest.json"])
        let bare = try manifest(in: writer.writeLink(try XCTUnwrap(URL(string: "http://localhost:8080")), collectionId: "c9"))
        XCTAssertNil(bare.title)
        XCTAssertEqual(bare.url, "http://localhost:8080")
        XCTAssertEqual(bare.collectionId, "c9")
    }

    // MARK: Files

    func testWriteFileForEachFileType() throws {
        // Case: share an image, a movie and a document.
        // Expected: the manifest type is the given one, the payload sits next to the manifest under
        // the source's name with identical bytes, and the source file is still there.
        let table: [(InboxItemType, String)] = [(.image, "IMG_0001.HEIC"), (.movie, "Clip.MOV"), (.file, "Quote 2026.pdf")]
        for (type, name) in table {
            let data = Data((0..<200).map { UInt8($0 % 251) })
            let src = try makeSource(name, data: data)
            let dir = try writer.writeFile(copying: src, type: type, title: "T", collectionId: "c1", sourceApp: "Files")
            let m = try manifest(in: dir)
            XCTAssertEqual(m.type, type, name)
            XCTAssertEqual(m.payloadFile, name, name)
            XCTAssertEqual(m.originalFilename, name, name)
            XCTAssertEqual(m.title, "T", name)
            XCTAssertEqual(m.collectionId, "c1", name)
            XCTAssertEqual(m.sourceApp, "Files", name)
            XCTAssertNil(m.text, name)
            XCTAssertNil(m.url, name)
            XCTAssertEqual(contents(dir), [name, "manifest.json"].sorted(), name)
            XCTAssertEqual(try Data(contentsOf: dir.appendingPathComponent(name)), data, name)
            XCTAssertTrue(FileManager.default.fileExists(atPath: src.path), name)
        }
    }

    func testWriteFileWithANonFileTypeIsStoredAsFile() throws {
        // Case: writeFile is called with type text or link (a caller mistake).
        // Expected: the manifest says "file", so the ingestor imports the payload instead of looking for text.
        for type in [InboxItemType.text, .link] {
            let dir = try writer.writeFile(copying: try makeSource("data.bin"), type: type, collectionId: nil)
            XCTAssertEqual(try manifest(in: dir).type, .file, "\(type)")
        }
    }

    func testWriteFileUsesTheSuggestedNameWhenGiven() throws {
        // Case: the provider's temporary file is "tmp-83A1.dat" but the suggested name is "Holiday in Rome.jpg".
        // Expected: the payload and `payloadFile` use the suggested name; `originalFilename` records it too.
        let src = try makeSource("tmp-83A1.dat")
        let dir = try writer.writeFile(copying: src, type: .image, originalFilename: "Holiday in Rome.jpg", collectionId: nil)
        let m = try manifest(in: dir)
        XCTAssertEqual(m.payloadFile, "Holiday in Rome.jpg")
        XCTAssertEqual(m.originalFilename, "Holiday in Rome.jpg")
        XCTAssertEqual(contents(dir), ["Holiday in Rome.jpg", "manifest.json"])
    }

    func testWriteFileWithUnsafeNamesStaysInsideItsFolder() throws {
        // Case: suggested names that try to leave the folder or hide: "../../evil.txt", "/etc/passwd", ".hidden.png".
        // Expected: the payload is written inside the item folder under the cleaned name; the
        // original name is recorded as given; nothing appears outside the inbox.
        let table: [(String, String)] = [("../../evil.txt", "-..-evil.txt"), ("/etc/passwd", "-etc-passwd"), (".hidden.png", "hidden.png")]
        for (given, stored) in table {
            let dir = try writer.writeFile(copying: try makeSource("src.bin"), type: .file, originalFilename: given, collectionId: nil)
            let m = try manifest(in: dir)
            XCTAssertEqual(m.payloadFile, stored, given)
            XCTAssertEqual(m.originalFilename, given, given)
            XCTAssertEqual(contents(dir), [stored, "manifest.json"].sorted(), given)
        }
        XCTAssertFalse(FileManager.default.fileExists(atPath: root.appendingPathComponent("evil.txt").path))
        XCTAssertFalse(FileManager.default.fileExists(atPath: group.inboxURL.appendingPathComponent("evil.txt").path))
        XCTAssertEqual(inboxFolders().count, 3)
    }

    func testAFileNamedLikeTheManifestDoesNotOverwriteIt() throws {
        // Case: the shared file itself is called "manifest.json", and one called "MANIFEST.JSON"
        // (the same name on a case-insensitive volume such as the simulator's).
        // Expected: the payload is stored as "shared-<name>", keeps its own bytes, and the manifest is
        // still a valid manifest.
        for name in ["manifest.json", "MANIFEST.JSON"] {
            let data = Data("not a manifest, just a shared file".utf8)
            let dir = try writer.writeFile(copying: try makeSource(name, data: data), type: .file, collectionId: nil)
            let m = try manifest(in: dir)
            XCTAssertEqual(m.type, .file, name)
            XCTAssertEqual(m.payloadFile, "shared-\(name)", name)
            XCTAssertEqual(try Data(contentsOf: dir.appendingPathComponent("shared-\(name)")), data, name)
            XCTAssertEqual(contents(dir).count, 2, name)
        }
    }

    func testWriteFileWithNamesLongerThanTheFileSystemAllows() throws {
        // Case: images whose suggested names are 100 Korean syllables in decomposed form (as files from
        // a Mac often are: 3 UTF-16 units each) and 100 family emoji (8 units each), plus ".png".
        // Both are well under 200 characters but over the file system's 255 units per name.
        // Expected: the share succeeds; the stored name is cut to fit (83 syllables / 31 emoji), keeps
        // ".png", and the original name is still recorded in the manifest.
        let syllable = "한".decomposedStringWithCanonicalMapping
        XCTAssertEqual(syllable.utf16.count, 3)
        let table: [(String, String)] = [
            (String(repeating: syllable, count: 100) + ".png", String(repeating: syllable, count: 83) + ".png"),
            (String(repeating: "👨‍👩‍👧", count: 100) + ".png", String(repeating: "👨‍👩‍👧", count: 31) + ".png"),
        ]
        for (name, expected) in table {
            let dir = try writer.writeFile(copying: try makeSource("tmp.png"), type: .image, originalFilename: name, collectionId: nil)
            let m = try manifest(in: dir)
            let stored = try XCTUnwrap(m.payloadFile)
            XCTAssertEqual(stored.unicodeScalars.map(\.value), expected.unicodeScalars.map(\.value))
            XCTAssertLessThanOrEqual(stored.utf16.count, 255)
            XCTAssertTrue(FileManager.default.fileExists(atPath: dir.appendingPathComponent(stored).path))
            XCTAssertEqual(m.originalFilename, name)
        }
    }

    func testWriteFileWithALongCJKNameKeepsIt() throws {
        // Case: an image whose suggested name is 150 Chinese characters plus ".png" (154 characters, 154 UTF-16 units).
        // Expected: the name is within both limits and is stored unchanged.
        let name = String(repeating: "课", count: 150) + ".png"
        let dir = try writer.writeFile(copying: try makeSource("tmp.png"), type: .image, originalFilename: name, collectionId: nil)
        XCTAssertEqual(try manifest(in: dir).payloadFile, name)
        XCTAssertTrue(FileManager.default.fileExists(atPath: dir.appendingPathComponent(name).path))
    }

    func testSameFileNameSharedSeveralTimesNeverCollides() throws {
        // Case: three different photos, all called "image.jpg", shared one after another.
        // Expected: three folders, each with its own bytes.
        var dirs: [URL] = []
        for i in 0..<3 {
            dirs.append(try writer.writeFile(copying: try makeSource("image.jpg", data: Data(repeating: UInt8(i), count: 10 + i)), type: .image, collectionId: nil))
        }
        XCTAssertEqual(Set(dirs.map(\.lastPathComponent)).count, 3)
        for (i, dir) in dirs.enumerated() {
            XCTAssertEqual(try Data(contentsOf: dir.appendingPathComponent("image.jpg")), Data(repeating: UInt8(i), count: 10 + i))
        }
    }

    func testUnreadableSourceLeavesNothingBehind() throws {
        // Case: the source file exists but cannot be read (no permissions).
        // Expected: writeFile throws and its half-made folder is removed.
        let src = try makeSource("locked.pdf")
        try FileManager.default.setAttributes([.posixPermissions: 0o000], ofItemAtPath: src.path)
        defer { try? FileManager.default.setAttributes([.posixPermissions: 0o644], ofItemAtPath: src.path) }
        try XCTSkipIf(FileManager.default.isReadableFile(atPath: src.path), "running as a user that ignores file permissions")
        XCTAssertThrowsError(try writer.writeFile(copying: src, type: .file, collectionId: nil))
        XCTAssertEqual(inboxFolders().count, 0)
    }

    func testAShareWithTheMaximumNumberOfAttachments() throws {
        // Case: one share with 20 photos, 10 videos and 20 documents (the extension's limits), written one by one.
        // Expected: 50 complete item folders: 20 image, 10 movie and 20 file manifests, each with its payload.
        for i in 0..<20 { try writer.writeFile(copying: try makeSource("IMG_\(i).jpg"), type: .image, collectionId: nil) }
        for i in 0..<10 { try writer.writeFile(copying: try makeSource("MOV_\(i).mov"), type: .movie, collectionId: nil) }
        for i in 0..<20 { try writer.writeFile(copying: try makeSource("DOC_\(i).pdf"), type: .file, collectionId: nil) }
        let folders = inboxFolders()
        XCTAssertEqual(folders.count, 50)
        var byType: [InboxItemType: Int] = [:]
        for dir in folders {
            let m = try manifest(in: dir)
            byType[m.type, default: 0] += 1
            XCTAssertTrue(FileManager.default.fileExists(atPath: dir.appendingPathComponent(try XCTUnwrap(m.payloadFile)).path))
        }
        XCTAssertEqual(byType, [.image: 20, .movie: 10, .file: 20])
    }

    // MARK: File names

    func testSanitizedFilenameTable() {
        // Case: file names with separators, leading dots, surrounding whitespace / control characters,
        // nothing usable, the reserved manifest name, and unicode.
        // Expected: per row, "/" and ":" become "-"; whitespace and control characters at the ends and
        // leading dots are removed (repeatedly, so no leading space is left behind a dot); an empty
        // result becomes "Shared file"; the manifest's name gets a "shared-" prefix; unicode is kept.
        let table: [(String, String)] = [
            ("photo.jpg", "photo.jpg"),
            ("a/b:c.txt", "a-b-c.txt"),
            ("  spaced name.pdf  ", "spaced name.pdf"),
            ("\n\tname\u{0}", "name"),
            (".hidden", "hidden"),
            ("...dots.txt", "dots.txt"),
            (". notes.txt", "notes.txt"),
            (" . . x", "x"),
            ("", "Shared file"), ("   ", "Shared file"), ("...", "Shared file"), (". .", "Shared file"),
            ("/", "-"), (":", "-"),
            ("manifest.json", "shared-manifest.json"), (".manifest.json", "shared-manifest.json"), ("Manifest.JSON", "shared-Manifest.JSON"),
            ("报价单 🎉 final.pdf", "报价单 🎉 final.pdf"),
            ("name with. dots .v2.tar.gz", "name with. dots .v2.tar.gz"),
            ("trailing dot.", "trailing dot."),
        ]
        for (raw, expected) in table { XCTAssertEqual(InboxWriter.sanitizedFilename(raw), expected, "\"\(raw)\"") }
    }

    func testSanitizedFilenameLengthLimits() {
        // Case: names longer than 200 characters or 255 UTF-16 units (the file system's limit per name).
        // Expected: per row (always <= 200 characters and <= 255 UTF-16 units), with an extension →
        // the first 190 characters of the stem + "." + extension;
        // without → the first 190 characters, with no space left at the cut; an "extension" longer than
        // 20 characters is not treated as one; names made of multi-unit characters (emoji sequences,
        // decomposed Hangul) are cut further to fit 255 units; plain CJK (1 unit each) is not.
        let a = { (n: Int) in String(repeating: "a", count: n) }
        let family = "👨‍👩‍👧"   // one character, 8 UTF-16 units
        let syllable = "한".decomposedStringWithCanonicalMapping   // one character, 3 UTF-16 units
        let table: [(label: String, raw: String, expected: String)] = [
            ("200 characters are kept", a(196) + ".mp4", a(196) + ".mp4"),
            ("201 characters with extension", a(197) + ".mp4", a(190) + ".mp4"),
            ("400 characters with extension", a(400) + ".mp4", a(190) + ".mp4"),
            ("300 characters without extension", a(300), a(190)),
            ("cut lands on a space", a(189) + " " + a(50), a(189)),
            ("very long extension", a(100) + "." + String(repeating: "b", count: 150), a(100) + "." + String(repeating: "b", count: 89)),
            ("150 CJK characters are kept", String(repeating: "课", count: 150) + ".png", String(repeating: "课", count: 150) + ".png"),
            ("250 CJK characters", String(repeating: "课", count: 250), String(repeating: "课", count: 190)),
            ("85 decomposed syllables fit exactly", String(repeating: syllable, count: 85), String(repeating: syllable, count: 85)),
            ("86 decomposed syllables", String(repeating: syllable, count: 86), String(repeating: syllable, count: 85)),
            ("100 family emoji", String(repeating: family, count: 100), String(repeating: family, count: 31)),
            ("100 family emoji with extension", String(repeating: family, count: 100) + ".png", String(repeating: family, count: 31) + ".png"),
        ]
        for row in table {
            let got = InboxWriter.sanitizedFilename(row.raw)
            XCTAssertEqual(got.unicodeScalars.map(\.value), row.expected.unicodeScalars.map(\.value), row.label)
            XCTAssertLessThanOrEqual(got.count, 200, row.label)
            XCTAssertLessThanOrEqual(got.utf16.count, 255, row.label)
        }
    }

    func testSanitizingTwiceChangesNothing() {
        // Case: every awkward name from the tables above, sanitized once and then again.
        // Expected: the second pass returns the same name. (The ingestor sanitizes the manifest's
        // `payloadFile` again; if that produced another name it would not find the file.)
        let a = { (n: Int) in String(repeating: "a", count: n) }
        let names = ["photo.jpg", ". notes.txt", " . . x", "...dots.txt", "\n\tname\u{0}", "manifest.json", "Manifest.JSON", "/", "", "...",
                     a(189) + " " + a(50), a(189) + " ." + a(50), a(400) + ".mp4", a(100) + "." + String(repeating: "b", count: 150),
                     String(repeating: "课", count: 150) + ".png", String(repeating: "👨‍👩‍👧", count: 100), a(195) + " .txt",
                     String(repeating: "한".decomposedStringWithCanonicalMapping, count: 120) + ".hwp",
                     "..  .. name .pdf", a(188) + ". " + a(30)]
        for name in names {
            let once = InboxWriter.sanitizedFilename(name)
            XCTAssertEqual(InboxWriter.sanitizedFilename(once), once, "\"\(name.prefix(40))…\" → \"\(once.prefix(40))…\"")
        }
    }

    // MARK: Manifest

    func testManifestConstantsAndTypes() {
        // Case: the manifest's constants and item types.
        // Expected: file name "manifest.json", version 1; five types with these raw values; only
        // image, movie and file carry a payload.
        XCTAssertEqual(InboxManifest.fileName, "manifest.json")
        XCTAssertEqual(InboxManifest.currentVersion, 1)
        XCTAssertEqual(InboxItemType.allCases.map(\.rawValue), ["text", "link", "image", "movie", "file"])
        XCTAssertEqual(InboxItemType.allCases.map(\.hasFile), [false, false, true, true, true])
        XCTAssertEqual(InboxManifest(type: .text).version, 1)
        XCTAssertEqual(InboxIngestor.importedMarker, ".imported")
    }

    func testManifestEncodesToStableJSON() throws {
        // Case: a minimal text manifest and a full file manifest, both created at 2026-11-25 10:00:00 UTC.
        // Expected: exactly this JSON: keys sorted, absent fields left out, the date in ISO 8601.
        let date = Date(timeIntervalSince1970: 1_795_600_800)   // 2026-11-25T10:00:00Z
        let minimal = InboxManifest(type: .text, text: "hi", createdAt: date)
        XCTAssertEqual(String(decoding: try minimal.encoded(), as: UTF8.self),
                       #"{"createdAt":"2026-11-25T10:00:00Z","text":"hi","type":"text","version":1}"#)
        let full = InboxManifest(type: .movie, payloadFile: "a.mov", originalFilename: "A.mov", title: "T", text: nil, url: nil,
                                 collectionId: "c1", sourceApp: "Photos", createdAt: date)
        XCTAssertEqual(String(decoding: try full.encoded(), as: UTF8.self),
                       #"{"collectionId":"c1","createdAt":"2026-11-25T10:00:00Z","originalFilename":"A.mov","payloadFile":"a.mov","sourceApp":"Photos","title":"T","type":"movie","version":1}"#)
    }

    func testManifestRoundTripForEveryType() throws {
        // Case: a manifest of each type with every field set, encoded and decoded.
        // Expected: the decoded manifest equals the original.
        let date = Date(timeIntervalSince1970: 1_795_600_800)
        for type in InboxItemType.allCases {
            let m = InboxManifest(type: type, payloadFile: "p.bin", originalFilename: "原名.bin", title: "标题 🎉", text: "line1\nline2",
                                  url: "https://example.com/?q=1", collectionId: "c0000000000000000000000000000001", sourceApp: "com.example.app", createdAt: date)
            XCTAssertEqual(try InboxManifest.decode(try m.encoded()), m, "\(type)")
        }
    }

    func testManifestDatesHaveSecondPrecision() throws {
        // Case: a manifest created at a time with a fraction of a second (…800.75).
        // Expected: after a round trip the time is the whole second (…800): ISO 8601 without fractions.
        let m = InboxManifest(type: .text, text: "x", createdAt: Date(timeIntervalSince1970: 1_795_600_800.75))
        let back = try InboxManifest.decode(try m.encoded())
        XCTAssertEqual(back.createdAt, Date(timeIntervalSince1970: 1_795_600_800))
    }

    func testManifestToleratesOtherVersionsNullsAndUnknownFields() throws {
        // Case: manifests from an older (0) and a newer (7) writer, with explicit nulls and extra keys.
        // Expected: they decode; the version is kept as written; nulls are nil; extra keys are ignored.
        for version in [0, 1, 7] {
            let json = #"{"version":\#(version),"type":"image","payloadFile":"a.png","title":null,"text":null,"createdAt":"2026-11-25T10:00:00Z","added":[1,2],"nested":{"k":"v"}}"#
            let m = try InboxManifest.decode(Data(json.utf8))
            XCTAssertEqual(m.version, version)
            XCTAssertEqual(m.type, .image)
            XCTAssertEqual(m.payloadFile, "a.png")
            XCTAssertNil(m.title)
            XCTAssertNil(m.text)
            XCTAssertEqual(m.createdAt, Date(timeIntervalSince1970: 1_795_600_800))
        }
    }

    func testManifestRejectsCorruptAndIncompleteJSON() {
        // Case: empty data, cut-off JSON, another JSON shape, a missing required field (version, type,
        // createdAt), an unknown type, a wrongly typed version, and unusable dates.
        // Expected: decode throws a DecodingError for each (the ingestor then drops the item as unreadable).
        let cases: [(String, String)] = [
            ("empty", ""),
            ("cut off", #"{"version":1,"type":"text","text":"hel"#),
            ("an array", "[]"),
            ("a string", #""manifest""#),
            ("no version", #"{"type":"text","text":"x","createdAt":"2026-11-25T10:00:00Z"}"#),
            ("no type", #"{"version":1,"text":"x","createdAt":"2026-11-25T10:00:00Z"}"#),
            ("no createdAt", #"{"version":1,"type":"text","text":"x"}"#),
            ("unknown type", #"{"version":1,"type":"audio","createdAt":"2026-11-25T10:00:00Z"}"#),
            ("type in upper case", #"{"version":1,"type":"TEXT","createdAt":"2026-11-25T10:00:00Z"}"#),
            ("version as text", #"{"version":"1","type":"text","createdAt":"2026-11-25T10:00:00Z"}"#),
            ("date as number", #"{"version":1,"type":"text","createdAt":1795600800}"#),
            ("date without time", #"{"version":1,"type":"text","createdAt":"2026-11-25"}"#),
            ("text as number", #"{"version":1,"type":"text","text":5,"createdAt":"2026-11-25T10:00:00Z"}"#),
        ]
        for (label, json) in cases {
            XCTAssertThrowsError(try InboxManifest.decode(Data(json.utf8)), label) { error in
                XCTAssertTrue(error is DecodingError, "\(label): \(error)")
            }
        }
    }

    // MARK: Collections snapshot

    func testCollectionsSnapshotRoundTripAndOverwrite() throws {
        // Case: save three collections (one with a unicode name), load; save an empty list over it, load.
        // Expected: the loaded snapshot equals what was saved each time; `id` of an entry is its collection id.
        let first = CollectionsSnapshot(collections: [.init(id: "c1", name: "Sales kit", colorIndex: 0), .init(id: "c2", name: "家庭 🏠", colorIndex: 5),
                                                      .init(id: "c3", name: "", colorIndex: -1)])
        try first.save(to: group)
        XCTAssertEqual(CollectionsSnapshot.load(from: group), first)
        XCTAssertEqual(first.collections.map(\.id), ["c1", "c2", "c3"])
        try CollectionsSnapshot(collections: []).save(to: group)
        XCTAssertEqual(CollectionsSnapshot.load(from: group), CollectionsSnapshot(collections: []))
    }

    func testCollectionsSnapshotSaveCreatesTheContainerFolder() throws {
        // Case: save into a group whose root directory does not exist yet (two levels deep).
        // Expected: the directories are created and the snapshot can be loaded.
        let deep = AppGroup(root: root.appendingPathComponent("a/b", isDirectory: true))
        let s = CollectionsSnapshot(collections: [.init(id: "c1", name: "One", colorIndex: 1)])
        try s.save(to: deep)
        XCTAssertTrue(FileManager.default.fileExists(atPath: deep.collectionsSnapshotURL.path))
        XCTAssertEqual(CollectionsSnapshot.load(from: deep), s)
    }

    func testCollectionsSnapshotLoadSurvivesBadFiles() throws {
        // Case: collections.json is missing, empty, cut off, another JSON shape, or has entries with missing fields.
        // Expected: an empty snapshot each time (the picker just shows no collections).
        XCTAssertEqual(CollectionsSnapshot.load(from: group).collections, [])
        for bad in ["", "{", "[]", #"{"collections":"none"}"#, #"{"collections":[{"id":"c1"}]}"#, #"{"other":1}"#] {
            try Data(bad.utf8).write(to: group.collectionsSnapshotURL)
            XCTAssertEqual(CollectionsSnapshot.load(from: group), CollectionsSnapshot(collections: []), "\"\(bad)\"")
        }
        try Data(#"{"collections":[{"id":"c1","name":"One","colorIndex":2,"extra":true}],"v":2}"#.utf8).write(to: group.collectionsSnapshotURL)
        XCTAssertEqual(CollectionsSnapshot.load(from: group).collections, [.init(id: "c1", name: "One", colorIndex: 2)], "extra keys are ignored")
    }

    func testInboxSignalName() {
        // Case: the Darwin notification name shared by the extension and the app.
        // Expected: "com.localpocket.shared.inbox-changed". (Posting it is not tested here: it would
        // reach a FaveShare app running on this Mac.)
        XCTAssertEqual(InboxSignal.name, "com.localpocket.shared.inbox-changed")
    }
}

/// A FileManager whose container and standard directories are set by the test.
final class StubFileManager: FileManager {
    var container: URL?
    var applicationSupport: URL?
    var temporary = URL(fileURLWithPath: "/tmp/lp-stub-temporary", isDirectory: true)
    private(set) var askedIdentifiers: [String] = []

    override func containerURL(forSecurityApplicationGroupIdentifier groupIdentifier: String) -> URL? {
        askedIdentifiers.append(groupIdentifier)
        return container
    }

    override func url(for directory: FileManager.SearchPathDirectory, in domain: FileManager.SearchPathDomainMask,
                      appropriateFor url: URL?, create shouldCreate: Bool) throws -> URL {
        guard directory == .applicationSupportDirectory, let applicationSupport else { throw CocoaError(.fileNoSuchFile) }
        return applicationSupport
    }

    override var temporaryDirectory: URL { temporary }
}
