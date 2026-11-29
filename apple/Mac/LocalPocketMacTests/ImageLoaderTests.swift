import XCTest
import AppKit
@testable import LocalPocketMac

/// The Favorites image loader (core thumbnails, image files): what it remembers.
@MainActor
final class ImageLoaderTests: XCTestCase {
    private var dir: URL!
    override func setUp() {
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("lp-imgload-\(UUID().uuidString)", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }
    override func tearDown() { try? FileManager.default.removeItem(at: dir) }

    func test_file_that_appears_later_is_loaded() async throws {
        // Case: a thumbnail path asked for before its file is written (e.g. the core is still writing it), then written.
        // Expected: nil first; the 300×200 image (at most 256 px: 256×171) once the file is there — a missing file is
        // not remembered as "not an image".
        let loader = ImageLoader()
        let url = dir.appendingPathComponent("thumb")
        let first = await loader.image(at: url)
        XCTAssertNil(first)
        try pngData(300, 200).write(to: url)
        let second = await loader.image(at: url)
        XCTAssertEqual(second?.size, NSSize(width: 256, height: 171))
    }

    func test_file_that_is_not_an_image_gives_nothing() async throws {
        // Case: a file with text in it, loaded twice.
        // Expected: nil both times.
        let loader = ImageLoader()
        let url = dir.appendingPathComponent("notes")
        try Data("hello".utf8).write(to: url)
        let a = await loader.image(at: url), b = await loader.image(at: url)
        XCTAssertNil(a); XCTAssertNil(b)
    }

    func test_extensionless_jpeg_thumbnail_is_sniffed() async throws {
        // Case: a core thumbnail: JPEG bytes in a file with no extension, 512×384.
        // Expected: loaded at 256×192.
        let loader = ImageLoader()
        let url = dir.appendingPathComponent("7b7bthumb")
        let rep = NSBitmapImageRep(data: pngData(512, 384))!
        try rep.representation(using: .jpeg, properties: [:])!.write(to: url)
        let img = await loader.image(at: url)
        XCTAssertEqual(img?.size, NSSize(width: 256, height: 192))
    }
}
