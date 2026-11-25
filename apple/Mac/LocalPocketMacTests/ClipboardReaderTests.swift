import XCTest
import AppKit
import LocalPocketKit
@testable import LocalPocketMac

/// Clipboard type selection (architecture §9.2). Uses private named pasteboards, which never prompt.
final class ClipboardReaderTests: XCTestCase {
    private var pb: NSPasteboard!

    override func setUp() { pb = NSPasteboard(name: NSPasteboard.Name("lp-test-\(UUID().uuidString)")) }
    override func tearDown() { pb.releaseGlobally() }

    private func tinyPNG() -> Data {
        let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 2, pixelsHigh: 2, bitsPerSample: 8, samplesPerPixel: 4,
                                   hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        return rep.representation(using: .png, properties: [:])!
    }

    func testFileURLsWinOverImageAndString() throws {   // TC01: a copied file is a reference
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("lp-test-\(UUID().uuidString).mov")
        try Data("x".utf8).write(to: url)
        defer { try? FileManager.default.removeItem(at: url) }
        pb.clearContents()
        let item = NSPasteboardItem()
        item.setString(url.absoluteString, forType: .fileURL)
        item.setData(tinyPNG(), forType: .png)
        item.setString(url.lastPathComponent, forType: .string)
        pb.writeObjects([item])
        guard case .files(let urls) = ClipboardReader.read(pb) else { return XCTFail("expected files") }
        XCTAssertEqual(urls.map(\.lastPathComponent), [url.lastPathComponent])
    }

    func testImageWithoutFile() {   // TC03: pathless screenshot
        pb.clearContents()
        pb.setData(tinyPNG(), forType: .png)
        guard case .image(let data, let mime) = ClipboardReader.read(pb) else { return XCTFail("expected image") }
        XCTAssertFalse(data.isEmpty)
        XCTAssertEqual(mime, "image/png")
    }

    func testTiffIsConvertedToPNG() {
        pb.clearContents()
        let tiff = NSImage(data: tinyPNG())!.tiffRepresentation!
        pb.setData(tiff, forType: .tiff)
        guard case .image(_, let mime) = ClipboardReader.read(pb) else { return XCTFail("expected image") }
        XCTAssertEqual(mime, "image/png")
    }

    func testRichTextWithPictureRenderingIsText() {
        pb.clearContents()
        pb.setString("Quarterly numbers", forType: .string)
        pb.setData(Data("{\\rtf1 Quarterly numbers}".utf8), forType: .rtf)
        pb.setData(tinyPNG(), forType: .png)
        XCTAssertEqual(ClipboardReader.read(pb), .text("Quarterly numbers"))
    }

    func testLinkCodeAndText() {
        pb.clearContents(); pb.setString("https://northwind.example/pricing", forType: .string)
        XCTAssertEqual(ClipboardReader.read(pb), .link("https://northwind.example/pricing"))
        pb.clearContents(); pb.setString("git pull && npm ci && npm run build", forType: .string)
        XCTAssertEqual(ClipboardReader.read(pb), .code("git pull && npm ci && npm run build"))
        pb.clearContents(); pb.setString("Thanks for reaching out! Our team will get back to you within one business day.", forType: .string)
        XCTAssertEqual(ClipboardReader.read(pb), .text("Thanks for reaching out! Our team will get back to you within one business day."))
        pb.clearContents(); pb.setString("   \n ", forType: .string)
        XCTAssertNil(ClipboardReader.read(pb))
    }

    func testURLTypeWithoutString() {
        pb.clearContents()
        pb.writeObjects([URL(string: "https://maps.example/showroom")! as NSURL])
        // NSURL writes both public.url and a string; either way it is a link.
        XCTAssertEqual(ClipboardReader.read(pb), .link("https://maps.example/showroom"))
    }

    func testCodeHeuristic() {
        XCTAssertTrue(ClipboardReader.looksLikeCode("npm run build"))
        XCTAssertTrue(ClipboardReader.looksLikeCode("ssh deploy@staging.northwind.example"))
        XCTAssertTrue(ClipboardReader.looksLikeCode("func greet() {\n    print(\"hi\");\n}"))
        XCTAssertFalse(ClipboardReader.looksLikeCode("Your order ships tomorrow morning."))
        XCTAssertFalse(ClipboardReader.looksLikeCode("周三下午两点见，地址稍后发你。"))
        XCTAssertFalse(ClipboardReader.isLink("see https://x.example now"))
        XCTAssertTrue(ClipboardReader.isLink("mailto:hello@northwind.example"))
    }

    func testSkipMarkers() {   // PRD §11.2: password managers, own writes
        XCTAssertEqual(ClipboardReader.skipReason(types: [.string, ClipboardReader.ownWriteType], skipConcealed: true), .ownWrite)
        XCTAssertEqual(ClipboardReader.skipReason(types: [.string, ClipboardReader.concealedType], skipConcealed: true), .concealed)
        XCTAssertNil(ClipboardReader.skipReason(types: [.string, ClipboardReader.concealedType], skipConcealed: false))
        XCTAssertEqual(ClipboardReader.skipReason(types: [.string, ClipboardReader.transientType], skipConcealed: false), .transient)
        XCTAssertEqual(ClipboardReader.skipReason(types: [], skipConcealed: true), .empty)
        XCTAssertNil(ClipboardReader.skipReason(types: [.string], skipConcealed: true))
    }

    @MainActor
    func testOwnWritesAreMarked() {   // no History loop when copying a favorite
        PasteboardWriter.write([.text("hello")], to: pb)
        XCTAssertTrue(pb.types?.contains(ClipboardReader.ownWriteType) ?? false)
        XCTAssertEqual(PasteboardWriter.lastOwnChangeCount, pb.changeCount)
        XCTAssertEqual(ClipboardReader.skipReason(types: pb.types ?? [], skipConcealed: true), .ownWrite)
        XCTAssertEqual(pb.string(forType: .string), "hello")
    }

    @MainActor
    func testCopyFileWritesURLAndImageData() throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("lp-\(UUID().uuidString).png")
        try tinyPNG().write(to: url)
        defer { try? FileManager.default.removeItem(at: url) }
        PasteboardWriter.write([.file(url, kind: .image)], to: pb)
        let urls = pb.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL]
        XCTAssertEqual(urls?.first?.lastPathComponent, url.lastPathComponent)
        XCTAssertNotNil(pb.data(forType: .png))
    }

    func testClipsPerBuildFlavor() throws {   // TC44: App Store build keeps only the name
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("lp-\(UUID().uuidString).pdf")
        try Data("pdf".utf8).write(to: url)
        defer { try? FileManager.default.removeItem(at: url) }
        let appStore = ClipboardReader.clips(from: .files([url]), sourceApp: "Finder", fullFileAccess: false)
        guard case .file(_, let bm, let nameOnly) = appStore.first?.content else { return XCTFail() }
        XCTAssertNil(bm); XCTAssertTrue(nameOnly)
        let direct = ClipboardReader.clips(from: .files([url]), sourceApp: "Finder", fullFileAccess: true)
        guard case .file(_, let bm2, let nameOnly2) = direct.first?.content else { return XCTFail() }
        XCTAssertNotNil(bm2); XCTAssertFalse(nameOnly2)
        XCTAssertEqual(direct.first?.sourceApp, "Finder")
    }
}
