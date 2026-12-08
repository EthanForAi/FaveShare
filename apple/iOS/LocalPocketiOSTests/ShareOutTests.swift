import XCTest
import UIKit
import UniformTypeIdentifiers
@testable import LocalPocketiOS

/// What other apps' share extensions get from FaveShare's share sheet (`ShareService.outgoing`).
/// 2026-12-08: WeChat said "Unable to share" for a picture copied on the Mac and shared from History.
/// WeChat itself can't run here; these tests pin down the file that is handed over.
final class ShareOutTests: XCTestCase {
    private var dir: URL!
    private var root: URL { dir.appendingPathComponent("share-out", isDirectory: true) }

    override func setUpWithError() throws {
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("ShareOutTests-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }
    override func tearDownWithError() throws { try FileManager.default.removeItem(at: dir) }

    /// The core's layout: `assets/<hash>` and a hard link `named/clip-<n>/<name>`.
    private func stored(_ name: String, _ bytes: Data, n: Int = 1) throws -> (asset: URL, named: URL) {
        let fm = FileManager.default
        let assets = dir.appendingPathComponent("assets"), folder = dir.appendingPathComponent("named/clip-\(n)")
        try fm.createDirectory(at: assets, withIntermediateDirectories: true)
        try fm.createDirectory(at: folder, withIntermediateDirectories: true)
        let asset = assets.appendingPathComponent("219f7803\(n)"), named = folder.appendingPathComponent(name)
        try bytes.write(to: asset)
        try fm.linkItem(at: asset, to: named)
        return (asset, named)
    }

    private func info(_ url: URL) throws -> (inode: UInt64, names: Int) {
        let a = try FileManager.default.attributesOfItem(atPath: url.path)
        return (try XCTUnwrap(a[.systemFileNumber] as? NSNumber).uint64Value, try XCTUnwrap(a[.referenceCount] as? NSNumber).intValue)
    }

    private func png() -> Data {
        UIGraphicsImageRenderer(size: CGSize(width: 40, height: 20)).pngData { c in UIColor.orange.setFill(); c.fill(CGRect(x: 0, y: 0, width: 40, height: 20)) }
    }

    func testEveryFileKindIsHandedOverAsAFileOfItsOwn() throws {
        // Case: a picture, a WebP, a HEIC, a video, a PDF and a Chinese name with a space and "#", each
        //       stored as a hard link to its asset.
        // Expected: the stored file has two names; the shared one has one, another inode, the same
        //           file name, type and bytes, and lies in the share folder.
        for (n, name) in ["Image.png", "a.webp", "IMG_2041.HEIC", "Clip.mov", "Price list.pdf", "截图 #1 100%.png"].enumerated() {
            let bytes = name == "Image.png" ? png() : Data("bytes of \(name)".utf8)
            let s = try stored(name, bytes, n: n)
            XCTAssertEqual(try info(s.named).names, 2, name)
            let out = try XCTUnwrap(ShareService.outgoing(s.named, root: root) as? URL, name)
            XCTAssertEqual(try info(out).names, 1, name)
            XCTAssertNotEqual(try info(out).inode, try info(s.asset).inode, name)
            XCTAssertEqual(out.lastPathComponent, name)
            XCTAssertEqual(try out.resourceValues(forKeys: [.contentTypeKey]).contentType, UTType(filenameExtension: (name as NSString).pathExtension), name)
            XCTAssertEqual(try Data(contentsOf: out), bytes, name)
            XCTAssertTrue(out.path.hasPrefix(root.path + "/"), name)
        }
    }

    func testTheOpenFileAlwaysHasItsSharedPath() throws {
        // Case: FaveShare reads the asset after the picture was handed over; the receiver opens the
        //       shared file and asks the system for its path.
        // Expected: the shared path, ending in "Image.png", never the asset's.
        let s = try stored("Image.png", png())
        let out = try XCTUnwrap(ShareService.outgoing(s.named, root: root) as? URL)
        for _ in 0..<50 {
            _ = try Data(contentsOf: s.asset)
            let fd = open(out.path, O_RDONLY)
            XCTAssertGreaterThanOrEqual(fd, 0)
            defer { close(fd) }
            _ = try Data(contentsOf: s.asset)
            var buf = [CChar](repeating: 0, count: Int(MAXPATHLEN))
            XCTAssertEqual(fcntl(fd, F_GETPATH, &buf), 0)
            XCTAssertEqual(URL(fileURLWithPath: String(cString: buf)).lastPathComponent, "Image.png")
        }
    }

    func testSeveralPicturesWithTheSameNameStayApart() throws {
        // Case: two received pictures, both named "Image.png", shared together.
        // Expected: two different files, each with its own bytes, in order.
        let a = try stored("Image.png", Data("one".utf8), n: 1), b = try stored("Image.png", Data("two".utf8), n: 2)
        let out = [a.named, b.named].compactMap { ShareService.outgoing($0, root: root) as? URL }
        XCTAssertEqual(try out.map { try String(contentsOf: $0, encoding: .utf8) }, ["one", "two"])
        XCTAssertEqual(Set(out).count, 2)
    }

    func testTheSharedFileSurvivesTheClipExpiring() throws {
        // Case: the clip's asset and named link are deleted while the receiving app is still open.
        // Expected: the shared file still has its bytes.
        let bytes = png(), s = try stored("Image.png", bytes)
        let out = try XCTUnwrap(ShareService.outgoing(s.named, root: root) as? URL)
        try FileManager.default.removeItem(at: s.named)
        try FileManager.default.removeItem(at: s.asset)
        XCTAssertEqual(try Data(contentsOf: out), bytes)
    }

    func testTextAndWebLinksAreUnchanged() {
        // Case: a text and a web link.
        // Expected: the same values; no share folder is made.
        XCTAssertEqual(ShareService.outgoing("Dinner at 7", root: root) as? String, "Dinner at 7")
        XCTAssertEqual(ShareService.outgoing(URL(string: "https://example.com/a.png")!, root: root) as? URL, URL(string: "https://example.com/a.png")!)
        XCTAssertFalse(FileManager.default.fileExists(atPath: root.path))
    }

    func testAFileThatCannotBeCopiedIsSharedAsItIs() throws {
        // Case: a file that is gone.
        // Expected: its own URL, as before, and no empty folder left behind.
        let gone = dir.appendingPathComponent("gone.png")
        XCTAssertEqual(ShareService.outgoing(gone, root: root) as? URL, gone)
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: root.path), [])
    }

    func testOldSharedFilesAreRemovedAfterAnHour() throws {
        // Case: one shared file, cleaned up 59 minutes and then 61 minutes after it was made.
        // Expected: kept, then removed; the stored picture stays. A missing folder is fine.
        ShareService.removeOldOutgoing(root: root)
        let s = try stored("Image.png", png())
        let out = try XCTUnwrap(ShareService.outgoing(s.named, root: root) as? URL)
        ShareService.removeOldOutgoing(root: root, now: Date().addingTimeInterval(59 * 60))
        XCTAssertTrue(FileManager.default.fileExists(atPath: out.path))
        ShareService.removeOldOutgoing(root: root, now: Date().addingTimeInterval(61 * 60))
        XCTAssertFalse(FileManager.default.fileExists(atPath: out.path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: s.named.path))
    }
}
