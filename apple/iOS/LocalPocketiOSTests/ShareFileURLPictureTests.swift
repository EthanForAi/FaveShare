import XCTest
import UIKit
import UniformTypeIdentifiers
import LocalPocketInbox
import LocalPocketKit

/// Pictures handed to the Share Extension only as a file URL with a name that doesn't say
/// "picture". WeChat does this: on 2026-12-13 a PNG shared from WeChat arrived as
/// public.file-url → ".../64.pic_hd", was classified as a "link" (detail "File"), saved as an
/// unknown file named "64.pic_hd" and never showed as a picture. Its ".pic" files read as
/// Apple's old PICT format by extension, so the bytes must decide.
@MainActor
final class ShareFileURLPictureTests: XCTestCase {
    private var root: URL!

    override func setUp() async throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("lp-fileurl-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    }

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: root)
    }

    private func picture() -> UIImage {
        UIGraphicsImageRenderer(size: CGSize(width: 12, height: 8)).image { ctx in
            UIColor.systemTeal.setFill(); ctx.fill(CGRect(x: 0, y: 0, width: 12, height: 8))
        }
    }

    private func png() -> Data { picture().pngData()! }
    private func jpeg() -> Data { picture().jpegData(compressionQuality: 0.8)! }

    private func file(_ name: String, _ bytes: Data) throws -> URL {
        let url = root.appendingPathComponent("src-\(UUID().uuidString)/\(name)")
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try bytes.write(to: url)
        return url
    }

    /// A provider like WeChat's: only public.file-url.
    private func fileURLProvider(_ url: URL, name: String? = nil) -> NSItemProvider {
        let p = NSItemProvider()
        p.registerItem(forTypeIdentifier: UTType.fileURL.identifier) { completion, _, _ in completion?(url as NSURL, nil) }
        p.suggestedName = name
        return p
    }

    // MARK: Classifying

    func testWeChatPNGNamedPicHdIsAPhoto() async throws {
        // Case: the bug's input: only public.file-url, for a PNG file "64.pic_hd", no suggested name.
        // Expected: kind image (favorite kind image), typeIdentifier public.file-url (read from the
        // URL), title "64.png", detail "Image · original quality" — not a link titled "64.pic_hd".
        let url = try file("64.pic_hd", png())
        let classified = await ShareModel.classify(fileURLProvider(url))
        let item = try XCTUnwrap(classified)
        XCTAssertEqual(item.type, .image)
        XCTAssertEqual(item.favoriteKind, .image)
        XCTAssertEqual(item.typeIdentifier, UTType.fileURL.identifier)
        XCTAssertEqual(item.title, "64.png")
        XCTAssertEqual(item.detail, "Image · original quality")
    }

    func testWeChatJPEGNamedPicIsAPhotoNotPICT() async throws {
        // Case: only a file URL, for a JPEG named "12.pic" (".pic" is Apple's PICT by extension).
        // Expected: kind image, title "12.jpg" (the bytes decide the name).
        let url = try file("12.pic", jpeg())
        let classified = await ShareModel.classify(fileURLProvider(url))
        let item = try XCTUnwrap(classified)
        XCTAssertEqual(item.type, .image)
        XCTAssertEqual(item.title, "12.jpg")
    }

    func testSuggestedNameIsTheTitle() async throws {
        // Case: file URL to a PNG "64.pic_hd", suggested name "Receipt".
        // Expected: kind image, title "Receipt" (as for any other shared picture).
        let url = try file("64.pic_hd", png())
        let classified = await ShareModel.classify(fileURLProvider(url, name: "Receipt"))
        let item = try XCTUnwrap(classified)
        XCTAssertEqual(item.type, .image)
        XCTAssertEqual(item.title, "Receipt")
    }

    func testFileURLToAMovieIsAVideo() async throws {
        // Case: only a file URL, for "clip.mp4" (bytes not a real movie; the extension is known).
        // Expected: kind movie, title "clip.mp4", detail "Video".
        let url = try file("clip.mp4", Data(repeating: 1, count: 64))
        let classified = await ShareModel.classify(fileURLProvider(url))
        let item = try XCTUnwrap(classified)
        XCTAssertEqual(item.type, .movie)
        XCTAssertEqual(item.favoriteKind, .video)
        XCTAssertEqual(item.title, "clip.mp4")
        XCTAssertEqual(item.detail, "Video")
    }

    func testFileURLToAPictureWithItsOwnNameStaysNamed() async throws {
        // Case: only a file URL, for a real JPEG "IMG_0042.JPG".
        // Expected: kind image, title "IMG_0042.JPG" unchanged.
        let url = try file("IMG_0042.JPG", jpeg())
        let classified = await ShareModel.classify(fileURLProvider(url))
        let item = try XCTUnwrap(classified)
        XCTAssertEqual(item.type, .image)
        XCTAssertEqual(item.title, "IMG_0042.JPG")
    }

    func testNotAPictureStaysAFileFromTheURL() async throws {
        // Case: only a file URL, for WeChat's own "wxgf" format named "7.pic_hd"; and for a
        // Numbers file "Budget.numbers" with text inside.
        // Expected: both stay the file-URL item (kind link, detail "File", their own names): no
        // guess, saved as files as before.
        for (name, bytes) in [("7.pic_hd", Data("wxgf\u{1}\u{2}\u{3}not decodable".utf8)), ("Budget.numbers", Data("PK".utf8))] {
            let url = try file(name, bytes)
            let classified = await ShareModel.classify(fileURLProvider(url))
            let item = try XCTUnwrap(classified)
            XCTAssertEqual(item.type, .link, name)
            XCTAssertEqual(item.title, name)
            XCTAssertEqual(item.detail, "File", name)
        }
    }

    func testAPICTNamedFileThatIsNotReadableIsStillAPhotoByName() async throws {
        // Case: only a file URL, for "old.pic" that doesn't exist (bytes can't be read).
        // Expected: kind image (a known picture extension is trusted when the bytes can't be
        // read), title "old.pic" (nothing to rename it by).
        let url = root.appendingPathComponent("gone/old.pic")
        let classified = await ShareModel.classify(fileURLProvider(url))
        let item = try XCTUnwrap(classified)
        XCTAssertEqual(item.type, .image)
        XCTAssertEqual(item.title, "old.pic")
    }

    // MARK: Saving and sending

    func testSavingWritesAPictureWithTheRightName() async throws {
        // Case: Save for the classified WeChat item (PNG "64.pic_hd", file URL only), collection "c1".
        // Expected: one complete inbox item, type image, original filename "64.png", payload bytes
        // identical to the source (copied, not re-encoded); the source file stays.
        let bytes = png()
        let url = try file("64.pic_hd", bytes)
        let classified = await ShareModel.classify(fileURLProvider(url))
        let item = try XCTUnwrap(classified)
        let group = AppGroup(root: root.appendingPathComponent("group"))
        try await ShareModel.copyFile(item, writer: InboxWriter(group: group), collection: "c1")
        let folders = try FileManager.default.contentsOfDirectory(at: group.inboxURL, includingPropertiesForKeys: nil)
        XCTAssertEqual(folders.count, 1)
        let manifest = try InboxManifest.decode(Data(contentsOf: folders[0].appendingPathComponent(InboxManifest.fileName)))
        XCTAssertEqual(manifest.type, .image)
        XCTAssertEqual(manifest.originalFilename, "64.png")
        XCTAssertEqual(manifest.collectionId, "c1")
        XCTAssertEqual(try Data(contentsOf: folders[0].appendingPathComponent(manifest.payloadFile!)), bytes)
        XCTAssertTrue(FileManager.default.fileExists(atPath: url.path))
    }

    func testSavingWithASuggestedNameGetsThePictureExtension() async throws {
        // Case: Save for PNG "64.pic_hd" shared with suggested name "Receipt".
        // Expected: original filename "Receipt.png" (the name the file gets on every device).
        let url = try file("64.pic_hd", png())
        let classified = await ShareModel.classify(fileURLProvider(url, name: "Receipt"))
        let item = try XCTUnwrap(classified)
        let group = AppGroup(root: root.appendingPathComponent("group"))
        try await ShareModel.copyFile(item, writer: InboxWriter(group: group), collection: nil)
        let folder = try XCTUnwrap(FileManager.default.contentsOfDirectory(at: group.inboxURL, includingPropertiesForKeys: nil).first)
        let manifest = try InboxManifest.decode(Data(contentsOf: folder.appendingPathComponent(InboxManifest.fileName)))
        XCTAssertEqual(manifest.originalFilename, "Receipt.png")
    }

    func testSendingToAComputerSendsAPicture() async throws {
        // Case: Send to … for the classified WeChat JPEG "12.pic".
        // Expected: one SendItem of kind image, name "12.jpg", MIME image/jpeg, its temp file
        // holds the same bytes (so the Mac shows a picture, not an unknown file).
        let bytes = jpeg()
        let url = try file("12.pic", bytes)
        let classified = await ShareModel.classify(fileURLProvider(url))
        let item = try XCTUnwrap(classified)
        let tmp = root.appendingPathComponent("send")
        let sent = try await ShareModel.sendItem(item, tempDir: tmp)
        XCTAssertEqual(sent.kind, .image)
        XCTAssertEqual(sent.name, "12.jpg")
        XCTAssertEqual(sent.mime, "image/jpeg")
        XCTAssertEqual(try Data(contentsOf: XCTUnwrap(sent.fileURL)), bytes)
    }

    func testSendingAMissingFileIsSourceMissing() async throws {
        // Case: the file-URL picture "64.pic_hd" is deleted between classifying and sending.
        // Expected: sendItem throws (the row then says it couldn't read the item).
        let url = try file("64.pic_hd", png())
        let classified = await ShareModel.classify(fileURLProvider(url))
        let item = try XCTUnwrap(classified)
        try FileManager.default.removeItem(at: url)
        do {
            _ = try await ShareModel.sendItem(item, tempDir: root.appendingPathComponent("send"))
            XCTFail("expected an error")
        } catch {}
    }

    // MARK: Naming

    func testNamedForContentTable() throws {
        // Case: (name, bytes) pairs.
        // Expected: an unknown or wrong picture extension is replaced by the bytes' one; a right
        // one, a document's, or bytes that aren't a picture leave the name alone.
        let rows: [(String, Data, String)] = [
            ("64.pic_hd", png(), "64.png"),
            ("12.pic", jpeg(), "12.jpg"),
            ("IMG", png(), "IMG.png"),
            ("photo.jpeg", jpeg(), "photo.jpeg"),
            ("PHOTO.JPG", jpeg(), "PHOTO.JPG"),
            ("misnamed.png", jpeg(), "misnamed.jpg"),
            ("report.pdf", png(), "report.pdf"),
            ("notes.pic_hd", Data("hello".utf8), "notes.pic_hd"),
            ("微信图片_20261213.pic_hd", png(), "微信图片_20261213.png"),
        ]
        for (name, bytes, want) in rows {
            let url = try file(name, bytes)
            XCTAssertEqual(ShareModel.namedForContent(name, file: url), want, name)
        }
        // A file that can't be read keeps its name.
        XCTAssertEqual(ShareModel.namedForContent("64.pic_hd", file: root.appendingPathComponent("missing")), "64.pic_hd")
    }

    func testOrdinaryPhotoProvidersAreUnchanged() async throws {
        // Case: a Photos-style provider: public.jpeg file representation of "IMG_0001.JPG" plus a
        // file URL to it, suggested name "IMG_0001".
        // Expected: kind image with typeIdentifier public.jpeg (the image path, not the URL);
        // saved as "IMG_0001.jpeg": the suggested name plus the extension of the system's copy, as before.
        let bytes = jpeg()
        let url = try file("IMG_0001.JPG", bytes)
        let p = NSItemProvider()
        p.registerFileRepresentation(forTypeIdentifier: UTType.jpeg.identifier, fileOptions: [], visibility: .all) { done in
            done(url, false, nil); return nil
        }
        p.registerItem(forTypeIdentifier: UTType.fileURL.identifier) { completion, _, _ in completion?(url as NSURL, nil) }
        p.suggestedName = "IMG_0001"
        let classified = await ShareModel.classify(p)
        let item = try XCTUnwrap(classified)
        XCTAssertEqual(item.type, .image)
        XCTAssertEqual(item.typeIdentifier, UTType.jpeg.identifier)
        let group = AppGroup(root: root.appendingPathComponent("group"))
        try await ShareModel.copyFile(item, writer: InboxWriter(group: group), collection: nil)
        let folder = try XCTUnwrap(FileManager.default.contentsOfDirectory(at: group.inboxURL, includingPropertiesForKeys: nil).first)
        let manifest = try InboxManifest.decode(Data(contentsOf: folder.appendingPathComponent(InboxManifest.fileName)))
        XCTAssertEqual(manifest.originalFilename, "IMG_0001.jpeg")
    }
}
