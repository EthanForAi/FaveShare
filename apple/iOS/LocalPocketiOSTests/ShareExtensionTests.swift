import XCTest
import UniformTypeIdentifiers
import LocalPocketInbox

/// The Share Extension: what each shared item becomes (kind, title, detail) and the limits iOS
/// enforces from its activation rule. The extension's sources are compiled into this test bundle.
@MainActor
final class ShareExtensionTests: XCTestCase {
    private func provider(_ types: [(String, Any)], name: String? = nil) -> NSItemProvider {
        let p = NSItemProvider()
        for (t, value) in types {
            p.registerItem(forTypeIdentifier: t) { completion, _, _ in completion?(value as? NSSecureCoding, nil) }
        }
        p.suggestedName = name
        return p
    }

    func testMovieWinsOverEverythingElse() async throws {
        // Case: a provider with an MP4 movie and a JPEG (a video's poster), suggested name "Beach".
        // Expected: kind movie (favorite kind video), typeIdentifier public.mpeg-4, title "Beach", detail "Video".
        let p = provider([(UTType.mpeg4Movie.identifier, Data()), (UTType.jpeg.identifier, Data())], name: "Beach")
        let classified = await ShareModel.classify(p)
        let item = try XCTUnwrap(classified)
        XCTAssertEqual(item.type, .movie)
        XCTAssertEqual(item.favoriteKind, .video)
        XCTAssertEqual(item.typeIdentifier, UTType.mpeg4Movie.identifier)
        XCTAssertEqual(item.title, "Beach")
        XCTAssertEqual(item.detail, "Video")
    }

    func testImageKeepsOriginalFormat() async throws {
        // Case: a HEIC photo without a suggested name.
        // Expected: kind image, typeIdentifier public.heic (original format, not re-encoded), title "Photo",
        // detail "Image · original quality".
        let classified = await ShareModel.classify(provider([(UTType.heic.identifier, Data())]))
        let item = try XCTUnwrap(classified)
        XCTAssertEqual(item.type, .image)
        XCTAssertEqual(item.favoriteKind, .image)
        XCTAssertEqual(item.typeIdentifier, UTType.heic.identifier)
        XCTAssertEqual(item.title, "Photo")
        XCTAssertEqual(item.detail, "Image · original quality")
    }

    func testWebLinkTitleIsTheHost() async throws {
        // Case: a web URL https://northwind.example/pricing.
        // Expected: kind link, title "northwind.example", detail the full URL.
        let url = URL(string: "https://northwind.example/pricing")!
        let classified = await ShareModel.classify(provider([(UTType.url.identifier, url as NSURL)]))
        let item = try XCTUnwrap(classified)
        XCTAssertEqual(item.type, .link)
        XCTAssertEqual(item.favoriteKind, .link)
        XCTAssertEqual(item.title, "northwind.example")
        XCTAssertEqual(item.detail, "https://northwind.example/pricing")
    }

    func testTextTitleIsTheFirstLineCappedAt60() async throws {
        // Case: plain text whose first line is 80 characters, then a second line.
        // Expected: kind text, title the first 60 characters of line one, detail "Text · 92 characters".
        let first = String(repeating: "a", count: 80)
        let text = first + "\nsecond line"
        let classified = await ShareModel.classify(provider([(UTType.plainText.identifier, text as NSString)]))
        let item = try XCTUnwrap(classified)
        XCTAssertEqual(item.type, .text)
        XCTAssertEqual(item.favoriteKind, .text)
        XCTAssertEqual(item.title, String(repeating: "a", count: 60))
        XCTAssertEqual(item.detail, "Text · 92 characters")
    }

    func testCJKAndEmojiTextCountsCharacters() async throws {
        // Case: text "家庭📷 照片" (6 characters, one emoji).
        // Expected: title is the whole line; detail "Text · 6 characters".
        let classified = await ShareModel.classify(provider([(UTType.plainText.identifier, "家庭📷 照片" as NSString)]))
        let item = try XCTUnwrap(classified)
        XCTAssertEqual(item.title, "家庭📷 照片")
        XCTAssertEqual(item.detail, "Text · 6 characters")
    }

    func testDocumentIsAFileWithItsTypeName() async throws {
        // Case: a PDF named "Price list.pdf".
        // Expected: kind file, typeIdentifier com.adobe.pdf, title "Price list.pdf", detail the type's localized description.
        let classified = await ShareModel.classify(provider([(UTType.pdf.identifier, Data())], name: "Price list.pdf"))
        let item = try XCTUnwrap(classified)
        XCTAssertEqual(item.type, .file)
        XCTAssertEqual(item.favoriteKind, .file)
        XCTAssertEqual(item.typeIdentifier, UTType.pdf.identifier)
        XCTAssertEqual(item.title, "Price list.pdf")
        XCTAssertEqual(item.detail, UTType.pdf.localizedDescription)
    }

    func testOnlyAFileURLIsSavedFromTheURL() async throws {
        // Case: a provider that offers only public.file-url (some file apps), for /tmp/…/Report.numbers.
        // Expected: the file-URL path: kind link (written with writeFile(copying:) from the URL), title "Report.numbers",
        // detail "File" — not a "file" item that would load the URL's bytes as the file.
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("Report.numbers")
        let classified = await ShareModel.classify(provider([(UTType.fileURL.identifier, url as NSURL)]))
        let item = try XCTUnwrap(classified)
        XCTAssertEqual(item.type, .link)
        XCTAssertEqual(item.typeIdentifier, UTType.fileURL.identifier)
        XCTAssertEqual(item.title, "Report.numbers")
        XCTAssertEqual(item.detail, "File")
    }

    func testUnsupportedProviderIsNil() async {
        // Case: a provider with no registered types.
        // Expected: nil (the extension then says it can't save this kind of item).
        let item = await ShareModel.classify(NSItemProvider())
        XCTAssertNil(item)
    }

    func testLoadTextAcceptsDataAndAttributedStrings() async {
        // Case: text offered as UTF-8 Data, as an attributed string, and as a number (unusable).
        // Expected: "héllo", "bold", nil.
        let data = await ShareModel.loadText(provider([(UTType.plainText.identifier, Data("héllo".utf8) as NSData)]), UTType.plainText.identifier)
        XCTAssertEqual(data, "héllo")
        let attr = await ShareModel.loadText(provider([(UTType.plainText.identifier, NSAttributedString(string: "bold"))]), UTType.plainText.identifier)
        XCTAssertEqual(attr, "bold")
        let bad = await ShareModel.loadText(provider([(UTType.plainText.identifier, NSNumber(value: 3))]), UTType.plainText.identifier)
        XCTAssertNil(bad)
    }

    func testLoadURLAcceptsStringsAndData() async {
        // Case: a URL offered as a string and as its data representation.
        // Expected: both give https://a.example/x.
        let s = await ShareModel.loadURL(provider([(UTType.url.identifier, "https://a.example/x" as NSString)]), UTType.url.identifier)
        XCTAssertEqual(s?.absoluteString, "https://a.example/x")
        let d = await ShareModel.loadURL(provider([(UTType.url.identifier, URL(string: "https://a.example/x")!.dataRepresentation as NSData)]),
                                         UTType.url.identifier)
        XCTAssertEqual(d?.absoluteString, "https://a.example/x")
    }

    func testCopyFileUsesSuggestedNameWithExtension() async throws {
        // Case: a movie provider backed by a file "IMG_0001.MOV", suggested name "Beach day" (no extension).
        // Expected: the inbox gets a complete item (manifest written) whose original filename is "Beach day.mov" (the extension of the file iOS hands over) and
        // whose payload has the same bytes.
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("lp-share-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: root) }
        let src = root.appendingPathComponent("src/IMG_0001.MOV")
        try FileManager.default.createDirectory(at: src.deletingLastPathComponent(), withIntermediateDirectories: true)
        let bytes = Data((0..<4096).map { UInt8($0 % 251) })
        try bytes.write(to: src)
        let p = NSItemProvider()
        p.registerFileRepresentation(forTypeIdentifier: UTType.quickTimeMovie.identifier, fileOptions: [], visibility: .all) { done in
            done(src, false, nil); return nil
        }
        p.suggestedName = "Beach day"
        let item = SharedItem(type: .movie, provider: p, typeIdentifier: UTType.quickTimeMovie.identifier, title: "Beach day", detail: "Video")
        let group = AppGroup(root: root.appendingPathComponent("group"))
        try await ShareModel.copyFile(item, writer: InboxWriter(group: group), collection: "c1")
        let folders = try FileManager.default.contentsOfDirectory(at: group.inboxURL, includingPropertiesForKeys: nil)
        XCTAssertEqual(folders.count, 1)
        let manifest = try InboxManifest.decode(Data(contentsOf: folders[0].appendingPathComponent(InboxManifest.fileName)))
        XCTAssertEqual(manifest.originalFilename, "Beach day.mov", "the system's copy carries the type's extension")
        XCTAssertEqual(manifest.collectionId, "c1")
        XCTAssertEqual(manifest.type, .movie)
        XCTAssertEqual(try Data(contentsOf: folders[0].appendingPathComponent(manifest.payloadFile!)), bytes)
    }

    func testCopyFileFailsWhenTheProviderHasNoFile() async {
        // Case: a provider that reports an error for the file.
        // Expected: copyFile throws (the item counts as failed; nothing is left in the inbox as complete).
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("lp-share-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: root) }
        let p = NSItemProvider()
        p.registerFileRepresentation(forTypeIdentifier: UTType.pdf.identifier, fileOptions: [], visibility: .all) { done in
            done(nil, false, CocoaError(.fileNoSuchFile)); return nil
        }
        let item = SharedItem(type: .file, provider: p, typeIdentifier: UTType.pdf.identifier, title: "x", detail: "")
        let group = AppGroup(root: root)
        do {
            try await ShareModel.copyFile(item, writer: InboxWriter(group: group), collection: nil)
            XCTFail("expected an error")
        } catch {}
        let folders = (try? FileManager.default.contentsOfDirectory(at: group.inboxURL, includingPropertiesForKeys: nil)) ?? []
        XCTAssertTrue(folders.allSatisfy { !FileManager.default.fileExists(atPath: $0.appendingPathComponent("manifest.json").path) })
    }

    func testActivationRuleLimits() throws {
        // Case: the built ShareExtension.appex Info.plist inside the app.
        // Expected: text allowed; at most 1 web URL, 50 images, 20 movies, 50 files, 50 attachments (one batch,
        // docs/batch-clipboard.md); principal class set.
        let appex = try XCTUnwrap(Bundle.main.builtInPlugInsURL?.appendingPathComponent("ShareExtension.appex"))
        let info = try XCTUnwrap(NSDictionary(contentsOf: appex.appendingPathComponent("Info.plist")) as? [String: Any])
        let ext = try XCTUnwrap(info["NSExtension"] as? [String: Any])
        XCTAssertEqual(ext["NSExtensionPointIdentifier"] as? String, "com.apple.share-services")
        XCTAssertEqual(ext["NSExtensionPrincipalClass"] as? String, "ShareExtension.ShareViewController")
        let rule = try XCTUnwrap((ext["NSExtensionAttributes"] as? [String: Any])?["NSExtensionActivationRule"] as? [String: Any])
        XCTAssertEqual(rule["NSExtensionActivationSupportsText"] as? Bool, true)
        XCTAssertEqual(rule["NSExtensionActivationSupportsWebURLWithMaxCount"] as? Int, 1)
        XCTAssertEqual(rule["NSExtensionActivationSupportsImageWithMaxCount"] as? Int, 50)
        XCTAssertEqual(rule["NSExtensionActivationSupportsMovieWithMaxCount"] as? Int, 20)
        XCTAssertEqual(rule["NSExtensionActivationSupportsFileWithMaxCount"] as? Int, 50)
        XCTAssertEqual(rule["NSExtensionActivationSupportsAttachmentsWithMaxCount"] as? Int, 50)
        XCTAssertEqual(info["CFBundleIdentifier"] as? String, "com.localpocket.ios.share")
    }

    func testModelWithoutContextFailsWithMessage() async {
        // Case: ShareModel with no extension context (nothing shared).
        // Expected: phase failed("FaveShare can't save this kind of item."), no items; save() does nothing.
        let m = ShareModel(context: nil)
        await m.load()
        XCTAssertEqual(m.items.count, 0)
        XCTAssertEqual(m.phase, .failed("FaveShare can't save this kind of item."))
        await m.save()
        XCTAssertEqual(m.phase, .failed("FaveShare can't save this kind of item."))
    }
}
