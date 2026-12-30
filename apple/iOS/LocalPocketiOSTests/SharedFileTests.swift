import XCTest
import UniformTypeIdentifiers
import LocalPocketKit
import LocalPocketInbox

// A file shared to FaveShare stays a file, all the way to the other device's clipboard
// (bug 2026-12-03: a .txt sent from Files to the Mac landed on the Mac's clipboard as its raw text).
// Each case runs the Share Extension's real path (classify → Send to → the items the core gets),
// carries the items to a Mac through the mock core, and checks what the Mac's clipboard rule
// (docs/protocol-send.md, "Receiving device") puts on the clipboard.

/// Records what a send got, with each file's bytes while it still exists, and keeps a copy of
/// each file (the card deletes its temporary copies after the send) for the trip to the Mac.
@MainActor
private final class RecordingSender: ShareSending {
    let target = SendTarget(id: "mac1", name: "Studio Mac", kind: .mac, online: true, instance: "lp-mac")
    let keep: URL
    var items: [SendItem] = []
    var bytes: [Data?] = []
    var kept: [SendItem] = []
    init(keep: URL) { self.keep = keep }
    func targets() -> [SendTarget] { [target] }
    func browse(for target: SendTarget?) async -> (instances: Set<String>, endpoints: [String]) { ([], []) }
    func send(to target: SendTarget, items: [SendItem], progress: @escaping SendProgressHandler) async throws -> SendOutcome {
        self.items = items
        bytes = items.map { $0.fileURL.flatMap { try? Data(contentsOf: $0) } }
        kept = try items.map { i in
            guard let u = i.fileURL else { return i }
            let copy = keep.appendingPathComponent(UUID().uuidString, isDirectory: true).appendingPathComponent(u.lastPathComponent)
            try FileManager.default.createDirectory(at: copy.deletingLastPathComponent(), withIntermediateDirectories: true)
            try FileManager.default.copyItem(at: u, to: copy)
            var k = i; k.fileURL = copy
            return k
        }
        return .sent(stored: items.count, failed: 0)
    }
}

/// What the Mac's clipboard ends up holding, in words a test can compare.
private enum Clipboard: Equatable {
    case text(String)
    case link(String)
    case picture(String)
    case files([String])
    case nothing
}

@MainActor
final class SharedFileTests: XCTestCase {
    private var dir: URL!

    override func setUp() async throws {
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("lp-shared-file-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: dir)
    }

    private func source(_ name: String, _ body: Data) throws -> URL {
        let u = dir.appendingPathComponent("src-\(UUID().uuidString)", isDirectory: true).appendingPathComponent(name)
        try FileManager.default.createDirectory(at: u.deletingLastPathComponent(), withIntermediateDirectories: true)
        try body.write(to: u)
        return u
    }

    /// A file as Files, Mail and most apps share it: the system's provider for the file's URL
    /// (the file's own type, then public.file-url and public.url).
    private func fileProvider(_ name: String, _ body: String) throws -> (NSItemProvider, Data) {
        try fileProvider(name, Data(body.utf8))
    }

    private func fileProvider(_ name: String, _ body: Data) throws -> (NSItemProvider, Data) {
        (try XCTUnwrap(NSItemProvider(contentsOf: try source(name, body))), body)
    }

    private func provider(_ types: [(String, Any)], name: String? = nil) -> NSItemProvider {
        let p = NSItemProvider()
        for (t, value) in types {
            p.registerItem(forTypeIdentifier: t) { completion, _, _ in completion?(value as? NSSecureCoding, nil) }
        }
        p.suggestedName = name
        return p
    }

    /// Classifies every provider as the extension does, sends them all to the Mac in one share,
    /// and returns the card's items, what was sent, and the Mac's clipboard (setting on).
    private func share(_ providers: [NSItemProvider]) async throws -> (shared: [SharedItem], sender: RecordingSender, clipboard: Clipboard) {
        var shared: [SharedItem] = []
        for p in providers {
            let c = await ShareModel.classify(p)
            shared.append(try XCTUnwrap(c, "classified"))
        }
        let sender = RecordingSender(keep: dir.appendingPathComponent("kept", isDirectory: true))
        let m = ShareModel(context: nil, sender: sender)
        m.sendingAllowed = { true }
        m.closeDelay = .milliseconds(1)
        m.items = shared
        m.phase = .ready
        await m.send(to: sender.target)
        XCTAssertEqual(m.phase, .sent(name: "Studio Mac"))
        return (shared, sender, try await clipboard(after: sender.kept))
    }

    /// The items arrive on a Mac (mock core, as the real core makes them) and go through the
    /// Mac's clipboard rule.
    private func clipboard(after items: [SendItem]) async throws -> Clipboard {
        let phone = MockCore(deviceName: "iPhone 17", kind: .iphone, seed: false)
        let mac = MockCore(deviceName: "Studio Mac", kind: .mac, seed: false)
        MockCore.link(phone, mac)
        _ = try await phone.sendItems(to: mac.deviceId, items: items, progress: nil)
        let history = try await mac.history(search: "")
        let arrived = history.filter(\.sent).sorted { $0.copiedAt < $1.copiedAt }
        switch SentClipboardPlan.make(arrived) {
        case .text(let t, let link): return link ? .link(t) : .text(t)
        case .picture(let id): return .picture(arrived.first { $0.id == id }!.text)
        case .files(let ids): return .files(ids.map { id in arrived.first { $0.id == id }!.text })
        case .nothing: return .nothing
        }
    }

    /// `share` for one provider; the sent item's file bytes must equal `body`.
    private func shareOne(_ p: NSItemProvider) async throws -> (SharedItem, SendItem, Data?, Clipboard) {
        let r = try await share([p])
        XCTAssertEqual(r.sender.items.count, 1)
        return (r.shared[0], try XCTUnwrap(r.sender.items.first), r.sender.bytes.first ?? nil, r.clipboard)
    }

    // MARK: Text-type files (the bug)

    func testTxtFromFilesIsSentAsTheFile() async throws {
        // Case: "notes.txt" (two lines of text) shared from Files and sent to the Mac.
        // Expected: the card shows a file "notes.txt" (kind file, type public.plain-text, detail "Plain Text");
        // the Mac gets a file item named "notes.txt", MIME text/plain, the same bytes, no text;
        // the Mac's clipboard holds the file notes.txt — not "Buy milk\nCall Grandma".
        let (p, body) = try fileProvider("notes.txt", "Buy milk\nCall Grandma\n")
        let (item, sent, bytes, clip) = try await shareOne(p)
        XCTAssertEqual(item.type, .file)
        XCTAssertEqual(item.favoriteKind, .file)
        XCTAssertEqual(item.typeIdentifier, UTType.plainText.identifier)
        XCTAssertEqual(item.title, "notes.txt")
        XCTAssertEqual(item.detail, UTType.plainText.localizedDescription)
        XCTAssertEqual(sent.kind, .file)
        XCTAssertEqual(sent.name, "notes.txt")
        XCTAssertEqual(sent.mime, "text/plain")
        XCTAssertNil(sent.text)
        XCTAssertEqual(bytes, body)
        XCTAssertEqual(clip, .files(["notes.txt"]))
    }

    func testTextTypeFilesFromFilesAreSentAsFiles() async throws {
        // Case: each text-type file shared from Files on its own: Markdown, JSON, CSV, Swift, Python,
        // YAML, HTML, a log and an RTF.
        // Expected: every one is a file item with its own name and bytes, MIME from its extension,
        // and the Mac's clipboard holds that one file.
        // MIME: the system's for the extension (Markdown, Swift, Python, YAML and logs vary by OS version; Swift has none).
        let system = { (ext: String) in UTType(filenameExtension: ext)?.preferredMIMEType }
        let cases: [(String, String, String?)] = [
            ("README.md", "# Trip\n- tickets\n", system("md")),
            ("data.json", "{\"a\": 1}\n", "application/json"),
            ("table.csv", "a,b\n1,2\n", "text/csv"),
            ("main.swift", "print(\"hi\")\n", system("swift")),
            ("tool.py", "print('hi')\n", system("py")),
            ("config.yaml", "a: 1\n", system("yaml")),
            ("page.html", "<p>hi</p>\n", "text/html"),
            ("app.log", "12:00 start\n", system("log")),
            ("letter.rtf", "{\\rtf1 hi}", "text/rtf"),
        ]
        for (name, text, mime) in cases {
            let (p, body) = try fileProvider(name, text)
            let (item, sent, bytes, clip) = try await shareOne(p)
            XCTAssertEqual(item.type, .file, name)
            XCTAssertEqual(item.title, name)
            XCTAssertEqual(sent.kind, .file, name)
            XCTAssertEqual(sent.name, name)
            XCTAssertEqual(sent.mime, mime, name)
            XCTAssertNil(sent.text, name)
            XCTAssertEqual(bytes, body, name)
            XCTAssertEqual(clip, .files([name]), name)
        }
    }

    func testDocumentsFromFilesAreSentAsFiles() async throws {
        // Case: a PDF, a Word document and a zip archive shared from Files.
        // Expected: each is a file item (the card's kind file, titled with the name), sent with its
        // name, MIME and bytes; the Mac's clipboard holds that file.
        let cases: [(String, String)] = [
            ("Price list.pdf", "application/pdf"),
            ("Letter.docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
            ("Photos.zip", "application/zip"),
        ]
        for (name, mime) in cases {
            let (p, body) = try fileProvider(name, Data((0..<2048).map { UInt8($0 % 251) }))
            let (item, sent, bytes, clip) = try await shareOne(p)
            XCTAssertEqual(item.type, .file, name)
            XCTAssertEqual(item.favoriteKind, .file, name)
            XCTAssertEqual(item.title, name)
            XCTAssertEqual(sent.kind, .file, name)
            XCTAssertEqual(sent.name, name)
            XCTAssertEqual(sent.mime, mime, name)
            XCTAssertEqual(bytes, body, name)
            XCTAssertEqual(clip, .files([name]), name)
        }
    }

    func testTextFileOfferedOnlyAsItsURLIsSentAsTheFile() async throws {
        // Case: an app offers a .txt only as public.plain-text whose item is the file's URL (no
        // file representation, no public.file-url).
        // Expected: a file item; the send reads the file from its URL: name "Shopping.txt", the
        // same bytes, MIME text/plain; the Mac's clipboard holds the file.
        let u = try source("Shopping.txt", Data("Milk\nEggs\n".utf8))
        let p = provider([(UTType.plainText.identifier, u as NSURL)])
        let (item, sent, bytes, clip) = try await shareOne(p)
        XCTAssertEqual(item.type, .file)
        XCTAssertEqual(sent.kind, .file)
        XCTAssertEqual(sent.name, "Shopping.txt")
        XCTAssertEqual(sent.mime, "text/plain")
        XCTAssertEqual(bytes, Data("Milk\nEggs\n".utf8))
        XCTAssertEqual(clip, .files(["Shopping.txt"]))
    }

    func testTextFileOfferedAsNamedBytesIsSentAsTheFile() async throws {
        // Case: an app (a mail attachment) offers the bytes of "minutes.txt" as public.plain-text data
        // with the suggested name "minutes.txt".
        // Expected: a file item titled "minutes.txt", sent as a file named "minutes.txt" with the
        // same bytes; the Mac's clipboard holds the file.
        let body = Data("Minutes\n1. Budget\n".utf8)
        let p = provider([(UTType.plainText.identifier, body as NSData)], name: "minutes.txt")
        let (item, sent, bytes, clip) = try await shareOne(p)
        XCTAssertEqual(item.type, .file)
        XCTAssertEqual(item.title, "minutes.txt")
        XCTAssertEqual(sent.kind, .file)
        XCTAssertEqual(sent.name, "minutes.txt")
        XCTAssertEqual(bytes, body)
        XCTAssertEqual(clip, .files(["minutes.txt"]))
    }

    func testPDFThatAlsoOffersItsTextIsThePDF() async throws {
        // Case: an app shares a PDF ("Price list.pdf") first and its extracted text second.
        // Expected: the PDF: a file item of type com.adobe.pdf, sent as the PDF's bytes; the Mac's
        // clipboard holds Price list.pdf, not the text.
        let u = try source("Price list.pdf", Data("%PDF-1.4 fake".utf8))
        let p = NSItemProvider()
        p.registerFileRepresentation(forTypeIdentifier: UTType.pdf.identifier, visibility: .all) { done in done(u, false, nil); return nil }
        p.registerItem(forTypeIdentifier: UTType.plainText.identifier) { completion, _, _ in completion?("Apples 3.00" as NSString, nil) }
        p.suggestedName = "Price list"
        let (item, sent, bytes, clip) = try await shareOne(p)
        XCTAssertEqual(item.type, .file)
        XCTAssertEqual(item.typeIdentifier, UTType.pdf.identifier)
        XCTAssertEqual(sent.kind, .file)
        XCTAssertEqual(sent.name, "Price list.pdf")
        XCTAssertEqual(sent.mime, "application/pdf")
        XCTAssertEqual(bytes, Data("%PDF-1.4 fake".utf8))
        XCTAssertEqual(clip, .files(["Price list.pdf"]))
    }

    // MARK: What stays as it was

    func testSelectedTextStaysText() async throws {
        // Case: text selected in an app ("Milk, eggs\nbread") shared as a string.
        // Expected: a text item; sent as .text "Milk, eggs\nbread" (no file); the Mac's clipboard
        // holds that text.
        let (item, sent, bytes, clip) = try await shareOne(NSItemProvider(object: "Milk, eggs\nbread" as NSString))
        XCTAssertEqual(item.type, .text)
        XCTAssertEqual(sent, SendItem(kind: .text, text: "Milk, eggs\nbread"))
        XCTAssertNil(bytes)
        XCTAssertEqual(clip, .text("Milk, eggs\nbread"))
    }

    func testNamedTextShareStaysText() async throws {
        // Case: an app shares a note as a string with the suggested name "Groceries" (no file).
        // Expected: still text: sent as .text "Eggs"; the Mac's clipboard holds "Eggs".
        let (item, sent, _, clip) = try await shareOne(provider([(UTType.plainText.identifier, "Eggs" as NSString)], name: "Groceries"))
        XCTAssertEqual(item.type, .text)
        XCTAssertEqual(sent, SendItem(kind: .text, text: "Eggs"))
        XCTAssertEqual(clip, .text("Eggs"))
    }

    func testRichTextNoteStaysText() async throws {
        // Case: a note shared as rich text first (flat RTFD) and plain text second, no file.
        // Expected: text: sent as .text "Packing list"; the Mac's clipboard holds that text.
        let p = provider([(UTType.flatRTFD.identifier, Data("rtfd".utf8) as NSData), (UTType.plainText.identifier, "Packing list" as NSString)])
        let (item, sent, _, clip) = try await shareOne(p)
        XCTAssertEqual(item.type, .text)
        XCTAssertEqual(sent, SendItem(kind: .text, text: "Packing list"))
        XCTAssertEqual(clip, .text("Packing list"))
    }

    func testSafariLinkStaysALink() async throws {
        // Case: Safari shares https://example.com/recipes.
        // Expected: a link item; sent as .link "https://example.com/recipes"; the Mac's clipboard
        // holds the link.
        let (item, sent, _, clip) = try await shareOne(NSItemProvider(object: URL(string: "https://example.com/recipes")! as NSURL))
        XCTAssertEqual(item.type, .link)
        XCTAssertEqual(sent, SendItem(kind: .link, text: "https://example.com/recipes"))
        XCTAssertEqual(clip, .link("https://example.com/recipes"))
    }

    func testPhotoFromFilesStaysAPicture() async throws {
        // Case: "IMG_0001.jpg" shared from Files.
        // Expected: an image item; sent as .image "IMG_0001.jpg", image/jpeg, same bytes; the Mac's
        // clipboard holds the picture.
        let (p, body) = try fileProvider("IMG_0001.jpg", Data([0xFF, 0xD8, 0xFF, 0xE0, 0, 1, 2, 3]))
        let (item, sent, bytes, clip) = try await shareOne(p)
        XCTAssertEqual(item.type, .image)
        XCTAssertEqual(sent.kind, .image)
        XCTAssertEqual(sent.name, "IMG_0001.jpg")
        XCTAssertEqual(sent.mime, "image/jpeg")
        XCTAssertEqual(bytes, body)
        XCTAssertEqual(clip, .picture("IMG_0001.jpg"))
    }

    func testVideoFromFilesStaysAVideoFile() async throws {
        // Case: "Beach.mov" shared from Files.
        // Expected: a movie item; sent as .video "Beach.mov", video/quicktime, same bytes; the Mac's
        // clipboard holds the file Beach.mov.
        let (p, body) = try fileProvider("Beach.mov", Data(count: 4096))
        let (item, sent, bytes, clip) = try await shareOne(p)
        XCTAssertEqual(item.type, .movie)
        XCTAssertEqual(sent.kind, .video)
        XCTAssertEqual(sent.name, "Beach.mov")
        XCTAssertEqual(sent.mime, "video/quicktime")
        XCTAssertEqual(bytes, body)
        XCTAssertEqual(clip, .files(["Beach.mov"]))
    }

    // MARK: Several items in one share

    func testTextFileTextAndPhotoInOneShare() async throws {
        // Case: one share with "notes.txt" (from Files), a selected text "call Mom", and "IMG_0002.jpg".
        // Expected: sent in order as .file notes.txt, .text "call Mom", .image IMG_0002.jpg; the
        // Mac's clipboard holds the two files (the text is left out; it is in History).
        let (txt, _) = try fileProvider("notes.txt", "a\n")
        let (jpg, _) = try fileProvider("IMG_0002.jpg", Data([0xFF, 0xD8, 0xFF, 0xE0]))
        let r = try await share([txt, NSItemProvider(object: "call Mom" as NSString), jpg])
        XCTAssertEqual(r.shared.map(\.type), [.file, .text, .image])
        XCTAssertEqual(r.sender.items.map(\.kind), [.file, .text, .image])
        XCTAssertEqual(r.sender.items.map(\.name), ["notes.txt", nil, "IMG_0002.jpg"])
        XCTAssertEqual(r.sender.items[1].text, "call Mom")
        XCTAssertEqual(r.clipboard, .files(["notes.txt", "IMG_0002.jpg"]))
    }

    func testTwoTextFilesInOneShare() async throws {
        // Case: "a.txt" and "b.md" shared together from Files.
        // Expected: two file items with their own bytes; the Mac's clipboard holds both files, in order.
        let (a, ab) = try fileProvider("a.txt", "first\n")
        let (b, bb) = try fileProvider("b.md", "# second\n")
        let r = try await share([a, b])
        XCTAssertEqual(r.sender.items.map(\.kind), [.file, .file])
        XCTAssertEqual(r.sender.items.map(\.name), ["a.txt", "b.md"])
        XCTAssertEqual(r.sender.bytes, [ab, bb])
        XCTAssertEqual(r.clipboard, .files(["a.txt", "b.md"]))
    }

    // MARK: Save keeps a file a file too

    func testSavingATxtFromFilesWritesTheFile() async throws {
        // Case: Save (not Send) of "notes.txt" shared from Files, into collection c1.
        // Expected: the inbox gets a file item (manifest type file, original filename "notes.txt",
        // collection c1) with the file's bytes — not a text item with its contents.
        let (p, body) = try fileProvider("notes.txt", "Buy milk\n")
        let classified = await ShareModel.classify(p)
        let item = try XCTUnwrap(classified)
        let group = AppGroup(root: dir.appendingPathComponent("group"))
        try await ShareModel.copyFile(item, writer: InboxWriter(group: group), collection: "c1")
        let folders = try FileManager.default.contentsOfDirectory(at: group.inboxURL, includingPropertiesForKeys: nil)
        XCTAssertEqual(folders.count, 1)
        let manifest = try InboxManifest.decode(Data(contentsOf: folders[0].appendingPathComponent(InboxManifest.fileName)))
        XCTAssertEqual(manifest.type, .file)
        XCTAssertEqual(manifest.originalFilename, "notes.txt")
        XCTAssertEqual(manifest.collectionId, "c1")
        XCTAssertEqual(try Data(contentsOf: folders[0].appendingPathComponent(try XCTUnwrap(manifest.payloadFile))), body)
    }

    func testSavingATextFileOfferedOnlyAsItsURLWritesTheFile() async throws {
        // Case: Save of a .txt offered only as public.plain-text whose item is the file's URL.
        // Expected: the inbox gets the file "Shopping.txt" with its bytes (read from the URL).
        let u = try source("Shopping.txt", Data("Milk\n".utf8))
        let classified = await ShareModel.classify(provider([(UTType.plainText.identifier, u as NSURL)]))
        let item = try XCTUnwrap(classified)
        let group = AppGroup(root: dir.appendingPathComponent("group"))
        try await ShareModel.copyFile(item, writer: InboxWriter(group: group), collection: nil)
        let folders = try FileManager.default.contentsOfDirectory(at: group.inboxURL, includingPropertiesForKeys: nil)
        let manifest = try InboxManifest.decode(Data(contentsOf: folders[0].appendingPathComponent(InboxManifest.fileName)))
        XCTAssertEqual(manifest.type, .file)
        XCTAssertEqual(manifest.originalFilename, "Shopping.txt")
        XCTAssertEqual(try Data(contentsOf: folders[0].appendingPathComponent(try XCTUnwrap(manifest.payloadFile))), Data("Milk\n".utf8))
    }
}
