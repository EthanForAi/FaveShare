import XCTest
import ImageIO
import UniformTypeIdentifiers
import LocalPocketKit
import LocalPocketCoreFFI
@testable import LocalPocketRustCore

/// `ThumbnailService`: JPEG sizing, the ImageIO fallback, which favorites get one, and the backfill
/// at start for files saved while thumbnails were off.
final class ThumbnailTests: RustCoreTestCase {
    private func image(_ w: Int, _ h: Int) throws -> CGImage {
        let ctx = try XCTUnwrap(CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: 0,
                                          space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        ctx.setFillColor(CGColor(red: 0.3, green: 0.6, blue: 0.2, alpha: 1))
        ctx.fill(CGRect(x: 0, y: 0, width: w, height: h))
        return try XCTUnwrap(ctx.makeImage())
    }

    private func size(ofJPEG data: Data) -> (String?, Int, Int) {
        guard let src = CGImageSourceCreateWithData(data as CFData, nil) else { return (nil, 0, 0) }
        let props = CGImageSourceCopyPropertiesAtIndex(src, 0, nil) as? [CFString: Any]
        return (CGImageSourceGetType(src) as String?, props?[kCGImagePropertyPixelWidth] as? Int ?? 0, props?[kCGImagePropertyPixelHeight] as? Int ?? 0)
    }

    func testJPEGIsScaledDownToTheLongestSide512() throws {
        // Case: images of 2000×1000, 600×1200, 512×512, 100×50 and 1×1.
        // Expected: JPEGs of 512×256, 256×512, 512×512, 100×50 and 1×1 (never scaled up).
        let rows: [(Int, Int, Int, Int)] = [(2000, 1000, 512, 256), (600, 1200, 256, 512), (512, 512, 512, 512), (100, 50, 100, 50), (1, 1, 1, 1)]
        for (w, h, ew, eh) in rows {
            let data = try XCTUnwrap(ThumbnailService.jpeg(try image(w, h)), "\(w)×\(h)")
            let (type, ow, oh) = size(ofJPEG: data)
            XCTAssertEqual(type, UTType.jpeg.identifier, "\(w)×\(h)")
            XCTAssertEqual([ow, oh], [ew, eh], "\(w)×\(h)")
        }
    }

    func testImageIOFallback() throws {
        // Case: imageIO on a 1600×800 PNG, on a text file and on a missing path.
        // Expected: a 512×256 image; nil; nil.
        let dir = tempDir("io")
        let png = dir.appendingPathComponent("a.png")
        try XCTUnwrap(LocalTests.png(width: 1600, height: 800)).write(to: png)
        let img = try XCTUnwrap(ThumbnailService.imageIO(png))
        XCTAssertEqual([img.width, img.height], [512, 256])
        let txt = dir.appendingPathComponent("a.txt")
        try Data("not an image".utf8).write(to: txt)
        XCTAssertNil(ThumbnailService.imageIO(txt))
        XCTAssertNil(ThumbnailService.imageIO(dir.appendingPathComponent("missing.png")))
    }

    func testGenerateSkipsWhatNeedsNoThumbnail() async throws {
        // Case: generate for an unknown id, a link, a favorite that already has a thumbnail; then an
        // image clip from History is starred.
        // Expected: false, false, false (nothing new); the starred image favorite gets a thumbnail.
        let core = try makeCore("Mac", thumbnails: true)
        let svc = try XCTUnwrap(core.thumbnails)
        let unknown = await svc.generate(favoriteId: String(repeating: "0", count: 32))
        XCTAssertFalse(unknown)
        let link = try await core.createText(title: nil, body: "https://a.example", kind: .link, collectionId: nil)
        let l = await svc.generate(favoriteId: link)
        XCTAssertFalse(l)
        let url = tempDir("img").appendingPathComponent("Banner.png")
        try XCTUnwrap(LocalTests.png(width: 64, height: 32)).write(to: url)
        let r = try await core.importFile(at: url, title: nil, collectionId: nil)
        await core.waitForThumbnails()
        let has = try await core.favorite(id: r.favoriteId).summary.thumbnailURL
        XCTAssertNotNil(has)
        let again = await svc.generate(favoriteId: r.favoriteId)
        XCTAssertFalse(again, "already has one")
        // A copied image starred from History is stored under a name chosen by the core.
        let png = try XCTUnwrap(LocalTests.png(width: 40, height: 20))
        let clip = try unwrap(try await core.recordClip(NewClip(content: .imageData(png, mime: "image/png"), sourceApp: nil)))
        let starred = try await core.favoriteFromHistory(clipId: clip)
        await core.waitForThumbnails()
        let detail = try await core.favorite(id: starred.favoriteId)
        XCTAssertEqual(detail.summary.kind, .image, "\(String(describing: detail.filename)) \(String(describing: detail.mime))")
        XCTAssertNotNil(detail.summary.thumbnailURL, "a starred image gets a thumbnail")
    }

    func testBackfillAtStartMakesMissingThumbnails() async throws {
        // Case: a PNG imported while thumbnails are off; the core restarts on the same data with thumbnails on.
        // Expected: no thumbnail before; after the start-up backfill the favorite has a JPEG thumbnail ≤ 512 px.
        let dir = tempDir("data")
        let secrets = InMemorySecretStore()
        let first = try RustCore.make(dataDirectory: dir, deviceName: "Mac", kind: .mac, secrets: secrets,
                                      options: .init(networkAllowed: false, thumbnails: false, testMode: true))
        let url = tempDir("img").appendingPathComponent("Poster.png")
        try XCTUnwrap(LocalTests.png(width: 900, height: 300)).write(to: url)
        let r = try await first.importFile(at: url, title: nil, collectionId: nil)
        let before = try await first.favorite(id: r.favoriteId).summary.thumbnailURL
        XCTAssertNil(before)
        await first.shutdown()
        let second = try RustCore.make(dataDirectory: dir, deviceName: "Mac", kind: .mac, secrets: secrets,
                                       options: .init(networkAllowed: false, thumbnails: true, testMode: true))
        cores.append(second)
        await second.waitForThumbnails()
        let thumb = try unwrap(try await second.favorite(id: r.favoriteId).summary.thumbnailURL, "backfilled")
        let (type, w, h) = size(ofJPEG: try Data(contentsOf: thumb))
        XCTAssertEqual(type, UTType.jpeg.identifier)
        XCTAssertLessThanOrEqual(max(w, h), 512)
        XCTAssertGreaterThan(min(w, h), 0)
    }

    func testASecondSaveOfTheSameFileShowsAThumbnail() async throws {
        // Case (2026-12-13, a WeChat picture that was already in the library): a PNG saved, then
        // the same bytes saved again under another name.
        // Expected: the second save says it was already saved, and both favorites have a
        // thumbnail (the second shares the first's: same file).
        let core = try makeCore("Mac", thumbnails: true)
        let png = try XCTUnwrap(LocalTests.png(width: 300, height: 200))
        let a = tempDir("a").appendingPathComponent("Poster.png")
        try png.write(to: a)
        let first = try await core.importFile(at: a, title: nil, collectionId: nil)
        await core.waitForThumbnails()
        let b = tempDir("b").appendingPathComponent("82.png")
        try png.write(to: b)
        let second = try await core.importFile(at: b, title: nil, collectionId: nil)
        await core.waitForThumbnails()
        XCTAssertNotNil(second.alreadyIn)
        let t1 = try unwrap(try await core.favorite(id: first.favoriteId).summary.thumbnailURL, "first")
        let t2 = try unwrap(try await core.favorite(id: second.favoriteId).summary.thumbnailURL, "second")
        XCTAssertEqual(t1, t2)
    }

    func testWeChatRepeatAfterARestartHasAThumbnail() async throws {
        // Case: a PNG saved while thumbnails are off (no thumbnail); the core restarted with
        // thumbnails on (the start-up backfill runs); then the same bytes saved again from
        // WeChat as "64.pic_hd".
        // Expected: the repeat is an image named "64.png" with a thumbnail (before, a repeat was
        // a blank "64.pic_hd" file).
        let dir = tempDir("data")
        let secrets = InMemorySecretStore()
        let first = try RustCore.make(dataDirectory: dir, deviceName: "Mac", kind: .mac, secrets: secrets,
                                      options: .init(networkAllowed: false, thumbnails: false, testMode: true))
        let png = try XCTUnwrap(LocalTests.png(width: 300, height: 200))
        let a = tempDir("a").appendingPathComponent("Poster.png")
        try png.write(to: a)
        _ = try await first.importFile(at: a, title: nil, collectionId: nil)
        await first.shutdown()
        let second = try RustCore.make(dataDirectory: dir, deviceName: "Mac", kind: .mac, secrets: secrets,
                                       options: .init(networkAllowed: false, thumbnails: true, testMode: true))
        cores.append(second)
        await second.waitForThumbnails()
        let b = tempDir("b").appendingPathComponent("64.pic_hd")
        try png.write(to: b)
        let r = try await second.importFile(at: b, title: nil, collectionId: nil)
        await second.waitForThumbnails()
        XCTAssertNotNil(r.alreadyIn)
        let d = try await second.favorite(id: r.favoriteId)
        XCTAssertEqual(d.summary.kind, .image)
        XCTAssertEqual(d.filename, "64.png")
        XCTAssertNotNil(d.summary.thumbnailURL)
    }
}
