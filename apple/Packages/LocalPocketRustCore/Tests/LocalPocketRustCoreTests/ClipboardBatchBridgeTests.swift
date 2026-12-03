import XCTest
import LocalPocketKit
import LocalPocketCoreFFI
@testable import LocalPocketRustCore

/// Clipboard batches through `RustCore` (docs/batch-clipboard.md): a real iPhone core sends a mixed batch
/// to a real Mac core, the Mac asks for the files to put on its clipboard and reports its write and the
/// next change.
final class ClipboardBatchBridgeTests: RustCoreTestCase {
    let password = "correct horse battery"

    private func pair() async throws -> (mac: RustCore, phone: RustCore) {
        let mac = try makeCore("Studio Mac")
        let phone = try makeCore("iPhone 17", kind: .iphone)
        try await mac.createGroup(password: password)
        await mac.setNetworkAllowed(true)
        await phone.setNetworkAllowed(true)
        let info = try unwrap(await mac.discoveryInfo())
        let ep = PeerEndpoint(host: "127.0.0.1", port: info.port, name: "Mac", kind: .mac, shortCode: info.txt["c"],
                              groupTag: info.txt["g"], instanceName: info.instanceName)
        try await phone.join(endpoint: ep, password: password, as: .myDevice(code: try await mac.newDeviceCode()))
        await eventually("connected") { try await phone.groupState().members.contains { !$0.isThisDevice && $0.online } }
        return (mac, phone)
    }

    private func file(_ name: String, bytes: Int) throws -> URL {
        let dir = tempDir("batch-src").appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let u = dir.appendingPathComponent(name)
        try Data((0..<bytes).map { UInt8(($0 + bytes) % 251) }).write(to: u)
        return u
    }

    // Case: the iPhone sends 2 photos (both "IMG_0001.HEIC") + 3 documents + 1 video + a note; the Mac asks
    //       for the batch, reports its write (41), its own change (41) and the next copy (42).
    // Expected: 6 files (the note left out) in the order sent, named "IMG_0001.HEIC", "IMG_0001 2.HEIC",
    //           "Lease.pdf", "预算 表.xlsx", "Notes.txt", "Party.mov", all `named`, in one "batch-" folder, with
    //           the sent bytes; still there after both changes (deleted 15 minutes after the copy); a text
    //           clip alone gives no files.
    func testAMixedBatchThroughTheBridge() async throws {
        let (mac, phone) = try await pair()
        let em = EventRecorder(mac)
        let srcs = [try file("IMG_0001.HEIC", bytes: 1000), try file("IMG_0001.HEIC", bytes: 1001),
                    try file("Lease.pdf", bytes: 1002), try file("预算 表.xlsx", bytes: 1003),
                    try file("Notes.txt", bytes: 1004), try file("Party.mov", bytes: 250_000)]
        let kinds: [FavoriteKind] = [.image, .image, .file, .file, .file, .video]
        var items = zip(srcs, kinds).map { SendItem(kind: $1, name: $0.lastPathComponent, fileURL: $0) }
        items.append(SendItem(kind: .text, text: "Dinner at 7"))
        let out = try await phone.sendItems(to: mac.deviceId, items: items, progress: nil)
        XCTAssertEqual(out, .sent(stored: 7, failed: 0))
        let ev = try unwrap(await em.wait("arrival") { if case .sentItemsArrived = $0 { return true }; return false })
        guard case .sentItemsArrived(_, _, let ids) = ev else { return XCTFail() }
        let files = try await mac.filesForClipboard(ids: ids)
        XCTAssertEqual(files.map(\.url.lastPathComponent), ["IMG_0001.HEIC", "IMG_0001 2.HEIC", "Lease.pdf", "预算 表.xlsx", "Notes.txt", "Party.mov"])
        XCTAssertEqual(files.map(\.clipId), Array(ids.prefix(6)))
        XCTAssertTrue(files.allSatisfy(\.named))
        XCTAssertEqual(Set(files.map { $0.url.deletingLastPathComponent() }).count, 1)
        XCTAssertTrue(files[0].url.deletingLastPathComponent().lastPathComponent.hasPrefix("batch-"))
        for (f, s) in zip(files, srcs) { XCTAssertEqual(try Data(contentsOf: f.url), try Data(contentsOf: s)) }
        await mac.clipboardWritten(change: 41)
        await mac.clipboardChanged(change: 41)
        await mac.clipboardChanged(change: 42)
        XCTAssertTrue(files.allSatisfy { FileManager.default.fileExists(atPath: $0.url.path) })
        let textOnly = try await mac.filesForClipboard(ids: [ids[6]])
        XCTAssertEqual(textOnly, [])
    }
}
