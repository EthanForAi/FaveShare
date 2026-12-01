import XCTest
import LocalPocketKit
@testable import LocalPocketRustCore

/// `Bookmarks` (file references for history clips) and `NamedFiles` (hard links under the original name).
final class FileAccessTests: RustCoreTestCase {
    private func write(_ name: String, _ text: String, in dir: URL) throws -> URL {
        let u = dir.appendingPathComponent(name)
        try Data(text.utf8).write(to: u)
        return u
    }

    private func same(_ a: URL?, _ b: URL) -> Bool {
        a?.resolvingSymlinksInPath().path == b.resolvingSymlinksInPath().path
    }

    private func inode(_ path: String) -> NSNumber? {
        (try? FileManager.default.attributesOfItem(atPath: path))?[.systemFileNumber] as? NSNumber
    }

    // MARK: Bookmarks

    func testBookmarkOfExistingFileResolvesToIt() throws {
        // Case: bookmark of an existing file, resolved right away.
        // Expected: the same file path.
        let f = try write("Report.pdf", "x", in: tempDir("bm"))
        let bm = try XCTUnwrap(Bookmarks.make(for: f))
        XCTAssertTrue(same(Bookmarks.resolve(bm), f))
    }

    func testBookmarkFollowsARenameAndAMoveToAnotherFolder() throws {
        // Case: the file is renamed, then moved into another folder on the same volume.
        // Expected: each time the bookmark resolves to the file's new path.
        let dir = tempDir("bm")
        let f = try write("Report.pdf", "x", in: dir)
        let bm = try XCTUnwrap(Bookmarks.make(for: f))
        let renamed = dir.appendingPathComponent("Report v2.pdf")
        try FileManager.default.moveItem(at: f, to: renamed)
        XCTAssertTrue(same(Bookmarks.resolve(bm), renamed))
        let other = tempDir("bm-other")
        let moved = other.appendingPathComponent("Report v2.pdf")
        try FileManager.default.moveItem(at: renamed, to: moved)
        XCTAssertTrue(same(Bookmarks.resolve(bm), moved))
    }

    func testBookmarkOfDeletedFileResolvesToNil() throws {
        // Case: the file is deleted after its bookmark was made.
        // Expected: nil (points nowhere).
        let f = try write("Gone.pdf", "x", in: tempDir("bm"))
        let bm = try XCTUnwrap(Bookmarks.make(for: f))
        try FileManager.default.removeItem(at: f)
        XCTAssertNil(Bookmarks.resolve(bm))
    }

    func testBookmarkOfFileInDeletedFolderResolvesToNil() throws {
        // Case: the whole folder holding the file is deleted.
        // Expected: nil.
        let dir = tempDir("bm")
        let sub = dir.appendingPathComponent("sub", isDirectory: true)
        try FileManager.default.createDirectory(at: sub, withIntermediateDirectories: true)
        let f = try write("a.txt", "x", in: sub)
        let bm = try XCTUnwrap(Bookmarks.make(for: f))
        try FileManager.default.removeItem(at: sub)
        XCTAssertNil(Bookmarks.resolve(bm))
    }

    func testBookmarkOfReplacedFileFindsTheNewFileAtTheSamePath() throws {
        // Case: the file is deleted and a new file is written at the same path.
        // Expected: the bookmark resolves to that path (the new file), not nil.
        let dir = tempDir("bm")
        let f = try write("a.txt", "old", in: dir)
        let bm = try XCTUnwrap(Bookmarks.make(for: f))
        try FileManager.default.removeItem(at: f)
        _ = try write("a.txt", "new", in: dir)
        let r = Bookmarks.resolve(bm)
        XCTAssertTrue(same(r, f))
        XCTAssertEqual(try String(contentsOf: try XCTUnwrap(r), encoding: .utf8), "new")
    }

    func testGarbageAndEmptyBookmarkDataResolveToNil() {
        // Case: empty data, random bytes, a truncated real bookmark.
        // Expected: nil each time, no crash.
        XCTAssertNil(Bookmarks.resolve(Data()))
        XCTAssertNil(Bookmarks.resolve(Data((0..<64).map { UInt8(truncatingIfNeeded: $0 &* 37 &+ 11) })))
        let f = try? write("t.txt", "x", in: tempDir("bm"))
        if let f, let bm = Bookmarks.make(for: f) {
            XCTAssertNil(Bookmarks.resolve(bm.prefix(bm.count / 3)))
        } else {
            XCTFail("could not make a bookmark")
        }
    }

    func testBookmarkOfMissingFileIsNil() {
        // Case: make(for:) on a path that does not exist.
        // Expected: nil.
        XCTAssertNil(Bookmarks.make(for: URL(fileURLWithPath: "/nonexistent-\(UUID().uuidString)/a.pdf")))
    }

    func testBookmarkOfAFolderResolvesToTheFolder() throws {
        // Case: a bookmark of a directory (copying a folder in Finder).
        // Expected: it resolves to the folder (exists check is for any item, not only files).
        let dir = tempDir("bm-folder")
        let bm = try XCTUnwrap(Bookmarks.make(for: dir))
        XCTAssertTrue(same(Bookmarks.resolve(bm), dir))
    }

    func testBookmarkOfUnicodeFileName() throws {
        // Case: a file named with CJK, emoji and RTL characters.
        // Expected: it resolves to the same path.
        let f = try write("报价单 🎉 שלום.pdf", "x", in: tempDir("bm"))
        let bm = try XCTUnwrap(Bookmarks.make(for: f))
        XCTAssertTrue(same(Bookmarks.resolve(bm), f))
    }

    // MARK: NamedFiles.sanitize

    func testSanitizeTable() {
        // Case: table of names (nil, separators, leading dots, whitespace, unicode, very long).
        // Expected: the per-row file name.
        let rows: [(String, String?, String)] = [
            ("nil → fallback", nil, "fav1"),
            ("empty → fallback", "", "fav1"),
            ("whitespace only → fallback", "  \n\t ", "fav1"),
            ("dots only → fallback", "...", "fav1"),
            ("plain", "Price list.pdf", "Price list.pdf"),
            ("slash and colon replaced", "a/b:c.txt", "a-b-c.txt"),
            ("leading dots removed", "..hidden.txt", "hidden.txt"),
            ("trimmed before dots are removed", "  .env ", "env"),
            ("unicode kept", "报价单 🎉.pdf", "报价单 🎉.pdf"),
            ("path traversal neutralised", "../../etc/passwd", "-..-etc-passwd"),
        ]
        for (label, name, expected) in rows { XCTAssertEqual(NamedFiles.sanitize(name, fallback: "fav1"), expected, label) }
    }

    func testSanitizeCapsLengthAt200Characters() {
        // Case: a 300-character name without extension.
        // Expected: the first 200 characters.
        let long = String(repeating: "a", count: 300)
        XCTAssertEqual(NamedFiles.sanitize(long, fallback: "x"), String(repeating: "a", count: 200))
    }

    func testSanitizeKeepsTheExtensionOfAVeryLongName() {
        // Case: a 230-character base name + ".pdf" (234 bytes, a valid macOS file name).
        // Expected: shortened to 200 characters that still end in ".pdf", so QuickLook and the share
        // sheet still see a PDF.
        let name = String(repeating: "b", count: 230) + ".pdf"
        let out = NamedFiles.sanitize(name, fallback: "x")
        XCTAssertEqual(out.count, 200)
        XCTAssertEqual((out as NSString).pathExtension, "pdf")
        XCTAssertEqual(out, String(repeating: "b", count: 196) + ".pdf")
    }

    func testSanitizeKeepsNamesWithinTheFileSystemByteLimit() {
        // Case: a 150-character CJK name (450 UTF-8 bytes, e.g. from another platform) + ".txt".
        // Expected: at most 255 UTF-8 bytes (APFS limit) and the extension kept.
        let name = String(repeating: "报", count: 150) + ".txt"
        let out = NamedFiles.sanitize(name, fallback: "x")
        XCTAssertLessThanOrEqual(out.utf8.count, 255)
        XCTAssertEqual((out as NSString).pathExtension, "txt")
        XCTAssertTrue(out.hasPrefix("报报报"))
    }

    func testSanitizeLengthBoundaries() {
        // Case: table of names at and just past the 200-character / 255-byte limits.
        // Expected: the per-row result; names within both limits come back unchanged.
        let a200 = String(repeating: "a", count: 200)
        let e63 = String(repeating: "🎉", count: 63)            // 252 bytes, 63 characters
        let rows: [(String, String, String)] = [
            ("200 ASCII unchanged", a200, a200),
            ("201 ASCII → 200", a200 + "a", a200),
            ("196 + .pdf (200) unchanged", String(repeating: "b", count: 196) + ".pdf", String(repeating: "b", count: 196) + ".pdf"),
            ("197 + .pdf (201) → 196 + .pdf", String(repeating: "b", count: 197) + ".pdf", String(repeating: "b", count: 196) + ".pdf"),
            ("63 emoji + .txt (256 bytes) → 62 emoji + .txt", e63 + ".txt", String(repeating: "🎉", count: 62) + ".txt"),
            ("62 emoji + .txt (252 bytes) unchanged", String(repeating: "🎉", count: 62) + ".txt", String(repeating: "🎉", count: 62) + ".txt"),
            ("85 CJK = 255 bytes unchanged", String(repeating: "报", count: 85), String(repeating: "报", count: 85)),
            ("86 CJK no extension → 85", String(repeating: "报", count: 86), String(repeating: "报", count: 85)),
            ("17-character extension is not kept", String(repeating: "c", count: 210) + "." + String(repeating: "x", count: 17),
             String(repeating: "c", count: 200)),
        ]
        for (label, name, expected) in rows {
            let out = NamedFiles.sanitize(name, fallback: "fav1")
            XCTAssertEqual(out, expected, label)
            XCTAssertLessThanOrEqual(out.utf8.count, 255, label)
            XCTAssertLessThanOrEqual(out.count, 200, label)
        }
    }

    func testSanitizeGivesTheSameNameEveryTime() {
        // Case: sanitize the same over-long CJK name, emoji name and ASCII name twice each.
        // Expected: identical results both times (the link is found again instead of rebuilt).
        for name in [String(repeating: "报", count: 150) + ".txt", String(repeating: "🎉", count: 100) + ".png",
                     String(repeating: "d", count: 400) + ".key"] {
            XCTAssertEqual(NamedFiles.sanitize(name, fallback: "f"), NamedFiles.sanitize(name, fallback: "f"), name)
        }
    }

    func testSanitizeOfOneHugeCharacterStaysWithinTheByteLimit() {
        // Case: "e" followed by 300 combining acute accents (one Character of 601 bytes) + ".txt".
        // Expected: a non-empty name that does not start with "." (not hidden), ends in ".txt", ≤ 255 bytes.
        let name = "e" + String(repeating: "\u{301}", count: 300) + ".txt"
        let out = NamedFiles.sanitize(name, fallback: "f")
        XCTAssertLessThanOrEqual(out.utf8.count, 255)
        XCTAssertEqual(out.unicodeScalars.first, "e")
        XCTAssertTrue(out.hasSuffix(".txt"), out)
        XCTAssertGreaterThan(out.utf8.count, 4)
    }

    func testURLOfALongCJKNameFromAnotherPlatformIsLinkedUnderAShortenedName() throws {
        // Case: an asset whose favorite is named with 150 CJK characters + ".txt" (454 UTF-8 bytes,
        // valid on NTFS/ext4, too long for APFS); url() twice.
        // Expected: a hard link (same inode) named 83 CJK + ".txt" (253 bytes) — not the raw asset path, which has
        // no name or extension; the second call returns the same URL.
        let data = tempDir("data")
        let asset = try write("0123abcd", "bytes", in: data)
        let named = NamedFiles(dataDirectory: data)
        let name = String(repeating: "报", count: 150) + ".txt"
        let u = named.url(favoriteId: "fav1", assetPath: asset.path, filename: name)
        XCTAssertEqual(u, data.appendingPathComponent("named/fav1/" + String(repeating: "报", count: 83) + ".txt"))
        XCTAssertEqual(inode(u.path), inode(asset.path))
        XCTAssertEqual(named.url(favoriteId: "fav1", assetPath: asset.path, filename: name), u)
    }

    // MARK: NamedFiles.url / clean

    func testURLLinksTheAssetUnderItsName() throws {
        // Case: an asset file stored without a name; url(favoriteId:assetPath:filename:).
        // Expected: <root>/<favoriteId>/<name>, same inode as the asset, same bytes.
        let data = tempDir("data")
        let asset = try write("abcdef", "bytes", in: data)
        let named = NamedFiles(dataDirectory: data)
        let u = named.url(favoriteId: "fav1", assetPath: asset.path, filename: "Report.pdf")
        XCTAssertEqual(u, data.appendingPathComponent("named/fav1/Report.pdf"))
        XCTAssertEqual(inode(u.path), inode(asset.path))
        XCTAssertEqual(try String(contentsOf: u, encoding: .utf8), "bytes")
    }

    func testURLAskedForByManyCallersAtOnceNeverHandsOutTheRawAsset() throws {
        // Case: 16 callers ask for the same favorite's named file at the same moment (the detail
        // view loading while Copy asks), for 20 favorites.
        // Expected: every caller gets <root>/<favoriteId>/Photo.png (same inode as the asset), never
        // the asset path, which has no name or extension; the folder holds only Photo.png.
        let data = tempDir("data")
        let named = NamedFiles(dataDirectory: data)
        for i in 0..<20 {
            let asset = try write("hash\(i)", "pixels \(i)", in: data)
            let fav = "fav\(i)"
            let expected = data.appendingPathComponent("named/\(fav)/Photo.png")
            let got = Locked<[URL]>([])
            DispatchQueue.concurrentPerform(iterations: 16) { _ in
                let u = named.url(favoriteId: fav, assetPath: asset.path, filename: "Photo.png")
                got.mutate { $0.append(u) }
            }
            XCTAssertEqual(got.value.filter { $0 != expected }, [], "favorite \(i)")
            XCTAssertEqual(inode(expected.path), inode(asset.path))
            XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: expected.deletingLastPathComponent().path), ["Photo.png"])
        }
    }

    func testURLWithoutFilenameUsesTheFavoriteId() throws {
        // Case: filename nil.
        // Expected: <root>/<favoriteId>/<favoriteId>.
        let data = tempDir("data")
        let asset = try write("abcdef", "bytes", in: data)
        let u = NamedFiles(dataDirectory: data).url(favoriteId: "fav1", assetPath: asset.path, filename: nil)
        XCTAssertEqual(u.lastPathComponent, "fav1")
        XCTAssertEqual(inode(u.path), inode(asset.path))
    }

    func testURLIsReusedWhenTheLinkIsStillCurrent() throws {
        // Case: url() twice for the same asset and name; an extra file put next to the link in between.
        // Expected: the same URL, and the extra file is still there (the folder was not rebuilt).
        let data = tempDir("data")
        let asset = try write("abcdef", "bytes", in: data)
        let named = NamedFiles(dataDirectory: data)
        let u1 = named.url(favoriteId: "fav1", assetPath: asset.path, filename: "a.txt")
        let marker = u1.deletingLastPathComponent().appendingPathComponent("marker")
        try Data().write(to: marker)
        let u2 = named.url(favoriteId: "fav1", assetPath: asset.path, filename: "a.txt")
        XCTAssertEqual(u1, u2)
        XCTAssertTrue(FileManager.default.fileExists(atPath: marker.path))
    }

    func testURLRelinksWhenTheAssetChanged() throws {
        // Case: url() for asset 1, then for a different asset 2 with the same name and favorite.
        // Expected: the link now has asset 2's bytes and inode.
        let data = tempDir("data")
        let a1 = try write("hash1", "one", in: data), a2 = try write("hash2", "two", in: data)
        let named = NamedFiles(dataDirectory: data)
        _ = named.url(favoriteId: "fav1", assetPath: a1.path, filename: "a.txt")
        let u = named.url(favoriteId: "fav1", assetPath: a2.path, filename: "a.txt")
        XCTAssertEqual(try String(contentsOf: u, encoding: .utf8), "two")
        XCTAssertEqual(inode(u.path), inode(a2.path))
    }

    func testURLForRenamedFileReplacesTheOldName() throws {
        // Case: url() with "old.txt", then with "new.txt" for the same favorite.
        // Expected: only new.txt is left in the favorite's folder.
        let data = tempDir("data")
        let a = try write("hash1", "one", in: data)
        let named = NamedFiles(dataDirectory: data)
        _ = named.url(favoriteId: "fav1", assetPath: a.path, filename: "old.txt")
        let u = named.url(favoriteId: "fav1", assetPath: a.path, filename: "new.txt")
        let names = try FileManager.default.contentsOfDirectory(atPath: u.deletingLastPathComponent().path)
        XCTAssertEqual(names, ["new.txt"])
    }

    func testURLFallsBackToTheAssetPathWhenTheLinkCannotBeMade() throws {
        // Case: the asset path does not exist.
        // Expected: the raw asset URL is returned.
        let data = tempDir("data")
        let missing = data.appendingPathComponent("no-such-asset")
        let u = NamedFiles(dataDirectory: data).url(favoriteId: "fav1", assetPath: missing.path, filename: "a.txt")
        XCTAssertEqual(u, missing)
    }

    func testCleanRemovesOnlyOldLinks() throws {
        // Case: two favorites' link folders; one dated two hours ago; clean(olderThan: 3600).
        // Expected: the old folder is removed, the fresh one kept; clean(olderThan: 0) then removes everything.
        let data = tempDir("data")
        let a = try write("hash1", "one", in: data)
        let named = NamedFiles(dataDirectory: data)
        let old = named.url(favoriteId: "old", assetPath: a.path, filename: "a.txt").deletingLastPathComponent()
        let fresh = named.url(favoriteId: "fresh", assetPath: a.path, filename: "a.txt").deletingLastPathComponent()
        try FileManager.default.setAttributes([.modificationDate: Date().addingTimeInterval(-7200)], ofItemAtPath: old.path)
        named.clean(olderThan: 3600)
        XCTAssertFalse(FileManager.default.fileExists(atPath: old.path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: fresh.path))
        named.clean(olderThan: 0)
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: named.root.path), [])
        XCTAssertTrue(FileManager.default.fileExists(atPath: a.path), "the asset itself is never touched")
    }

    func testCleanWithoutRootFolderDoesNothing() {
        // Case: clean() before any link was made (no `named` folder).
        // Expected: no folder is created, nothing thrown.
        let data = tempDir("data")
        let named = NamedFiles(dataDirectory: data)
        named.clean(olderThan: 0)
        XCTAssertFalse(FileManager.default.fileExists(atPath: named.root.path))
    }
}

/// A value shared between threads in a test.
final class Locked<T>: @unchecked Sendable {
    private var v: T
    private let lock = NSLock()
    init(_ v: T) { self.v = v }
    var value: T { lock.lock(); defer { lock.unlock() }; return v }
    func mutate(_ f: (inout T) -> Void) { lock.lock(); f(&v); lock.unlock() }
}
