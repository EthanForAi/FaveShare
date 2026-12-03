import XCTest
import UniformTypeIdentifiers
import LocalPocketKit
import LocalPocketInbox
@testable import LocalPocketiOS

/// Many mixed items from the iPhone share sheet go out as one batch (docs/batch-clipboard.md): one
/// send with every item, kinds and names kept, files streamed to temp copies that are removed after.
@MainActor
final class ShareBatchTests: XCTestCase {
    private let mac = SendTarget(id: "mac1", name: "Studio Mac", kind: .mac, online: true, instance: "lp-mac")

    /// A provider like the Photos/Files ones. The system hands the file over under its type's own extension
    /// (".jpeg", ".heic"), and the card names it "suggested name + that extension", so the fixtures use those.
    private func fileItem(_ name: String, bytes: Int, type: InboxItemType, uti: UTType) throws -> SharedItem {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("lp-batch-src-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let u = dir.appendingPathComponent(name)
        try Data(repeating: UInt8(bytes % 251), count: bytes).write(to: u)
        let p = NSItemProvider()
        p.registerFileRepresentation(forTypeIdentifier: uti.identifier, visibility: .all) { done in done(u, false, nil); return nil }
        p.suggestedName = (name as NSString).deletingPathExtension
        return SharedItem(type: type, provider: p, typeIdentifier: uti.identifier, title: name, detail: "")
    }

    private func model(_ fake: FakeShareSender) -> ShareModel {
        let m = ShareModel(context: nil, sender: fake)
        m.sendingAllowed = { true }
        m.closeDelay = .milliseconds(1)
        return m
    }

    func testSixMixedItemsAndANoteAreOneSend() async throws {
        // Case: 2 photos + 3 documents + 1 video + 1 note on the card; tap the Mac.
        // Expected: exactly one send with 7 items in card order: kinds image, image, file, file, file, video,
        // text; names kept ("预算 表.xlsx" too); every file existed while sending and its temp copy is gone
        // afterwards; the card says sent.
        let items = [
            try fileItem("IMG_0001.heic", bytes: 2000, type: .image, uti: .heic),
            try fileItem("IMG_0002.jpeg", bytes: 3000, type: .image, uti: .jpeg),
            try fileItem("Lease.pdf", bytes: 4000, type: .file, uti: .pdf),
            try fileItem("预算 表.xlsx", bytes: 500, type: .file, uti: UTType(filenameExtension: "xlsx")!),
            try fileItem("Notes.txt", bytes: 50, type: .file, uti: .plainText),
            try fileItem("Party.mov", bytes: 200_000, type: .movie, uti: .quickTimeMovie),
            SharedItem(type: .text, provider: NSItemProvider(object: "Dinner at 7" as NSString), typeIdentifier: UTType.plainText.identifier, title: "Dinner at 7", detail: ""),
        ]
        let fake = FakeShareSender([mac])
        fake.result = .success(.sent(stored: 7, failed: 0))
        let m = model(fake)
        m.items = items
        m.phase = .ready
        await m.send(to: mac)
        XCTAssertEqual(fake.sent.count, 1)
        let got = try XCTUnwrap(fake.sent.first)
        XCTAssertEqual(got.items.map(\.kind), [.image, .image, .file, .file, .file, .video, .text])
        XCTAssertEqual(got.items.prefix(6).map(\.name), ["IMG_0001.heic", "IMG_0002.jpeg", "Lease.pdf", "预算 表.xlsx", "Notes.txt", "Party.mov"])
        XCTAssertEqual(got.items[6].text, "Dinner at 7")
        XCTAssertEqual(got.filesExisted, [true, true, true, true, true, true, true])
        for i in got.items.prefix(6) { XCTAssertFalse(FileManager.default.fileExists(atPath: i.fileURL!.path), "temp copy deleted") }
        XCTAssertEqual(m.phase, .sent(name: "Studio Mac"))
    }

    func testFiftyPhotosAreOneSend() async throws {
        // Case: 50 photos "Photo 1.jpeg" … "Photo 50.jpeg" (the new share-sheet limit).
        // Expected: one send with 50 image items in order.
        let items = try (1...50).map { try fileItem("Photo \($0).jpeg", bytes: 100 + $0, type: .image, uti: .jpeg) }
        let fake = FakeShareSender([mac])
        fake.result = .success(.sent(stored: 50, failed: 0))
        let m = model(fake)
        m.items = items
        m.phase = .ready
        await m.send(to: mac)
        XCTAssertEqual(fake.sent.count, 1)
        XCTAssertEqual(fake.sent[0].items.count, 50)
        XCTAssertEqual(fake.sent[0].items.map(\.name), (1...50).map { "Photo \($0).jpeg" })
        XCTAssertTrue(fake.sent[0].items.allSatisfy { $0.kind == .image })
    }

    func testPartOfABatchFailedSaysHowMany() async throws {
        // Case: 3 files sent, the receiver kept 2 (one failed verification).
        // Expected: "Sent 2 of 3 to Studio Mac. Send the others again." under the row; the card stays.
        let items = try (1...3).map { try fileItem("Doc \($0).pdf", bytes: 10, type: .file, uti: .pdf) }
        let fake = FakeShareSender([mac])
        fake.result = .success(.sent(stored: 2, failed: 1))
        let m = model(fake)
        m.items = items
        m.phase = .ready
        await m.send(to: mac)
        XCTAssertEqual(m.sendRows["mac1"], .failed("Sent 2 of 3 to Studio Mac. Send the others again."))
        XCTAssertEqual(m.phase, .ready)
    }
}
