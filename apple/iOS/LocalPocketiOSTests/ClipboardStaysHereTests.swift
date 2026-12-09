import XCTest
import UIKit
import UniformTypeIdentifiers
import LocalPocketKit
@testable import LocalPocketiOS

/// 2026-12-09: a picture file copied on the Mac showed up twice in History, under its name and as
/// "Image". FaveShare put it on the iPhone's clipboard, and Universal Clipboard handed it back to
/// the Mac as a new copy. What FaveShare writes by itself must therefore stay on this iPhone, and
/// what the user copies must still reach their other devices. UIPasteboard can't be asked whether
/// its contents are local, so these tests record the option each write passes to the system.
@MainActor
final class ClipboardStaysHereTests: XCTestCase {
    private var pb: UIPasteboard!
    private var defaults: UserDefaults!
    private var dir: URL!

    override func setUp() async throws {
        pb = UIPasteboard.withUniqueName()
        defaults = UserDefaults(suiteName: "lp-pb-\(UUID().uuidString)")!
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("lp-stay-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        PasteboardSpy.install(on: pb)
    }

    override func tearDown() async throws {
        PasteboardSpy.remove()
        UIPasteboard.remove(withName: pb.name)
        try? FileManager.default.removeItem(at: dir)
    }

    private var png: Data {
        UIGraphicsImageRenderer(size: CGSize(width: 4, height: 4)).image { $0.fill(CGRect(x: 0, y: 0, width: 4, height: 4)) }.pngData()!
    }

    private func file(_ name: String, _ data: Data) throws -> URL {
        let u = dir.appendingPathComponent(name)
        try data.write(to: u)
        return u
    }

    private func clip(_ kind: FavoriteKind, _ text: String) -> HistoryClip {
        HistoryClip(id: "c", kind: kind, text: text, sourceApp: nil, copiedAt: Date(), byteSize: 10,
                    storedAs: "", pinned: false, sourceMissing: false, favorited: false, fromDevice: "Studio Mac", mime: nil)
    }

    func testACopyFromMyComputerStaysOnThisIPhone() throws {
        // Case: a text, a link, a PNG, a video and a PDF copied on the Mac go on the clipboard.
        // Expected: every write is made once and is local to this iPhone.
        let cases: [(FavoriteKind, String, DesktopClipAction)] = [
            (.text, "Gate code 4711", .text),
            (.link, "https://example.com/p", .text),
            (.image, "Prices.png", .ready(try file("Prices.png", png))),
            (.video, "Clip.mov", .ready(try file("Clip.mov", Data([0, 0, 0, 20]) + Data("ftypqt  ".utf8)))),
            (.file, "Tickets.pdf", .ready(try file("Tickets.pdf", Data("%PDF-1.4".utf8)))),
        ]
        for (kind, text, action) in cases {
            PasteboardSpy.localOnly = []
            XCTAssertTrue(DesktopClipClipboard.write(DesktopClip(clip: clip(kind, text), action: action), to: pb, defaults: defaults), text)
            XCTAssertEqual(PasteboardSpy.localOnly, [true], text)
        }
    }

    func testItemsSentHereStayOnThisIPhone() async throws {
        // Case: the Mac sends a text; one picture; one PDF; two PDFs ("Send to …", setting on).
        // Expected: each send is one write, local to this iPhone.
        let a = try file("A.pdf", Data("a".utf8)), b = try file("B.pdf", Data("b".utf8)), shot = try file("Shot.png", png)
        let sends: [(String, [SendItem])] = [
            ("text", [SendItem(kind: .text, text: "hello")]),
            ("picture", [SendItem(kind: .image, name: "Shot.png", mime: "image/png", fileURL: shot)]),
            ("file", [SendItem(kind: .file, name: "A.pdf", fileURL: a)]),
            ("two files", [SendItem(kind: .file, name: "A.pdf", fileURL: a), SendItem(kind: .file, name: "B.pdf", fileURL: b)]),
        ]
        for (label, items) in sends {
            let phone = MockCore(deviceName: "iPhone 17", kind: .iphone, seed: false)
            let mac = MockCore(deviceName: "Studio Mac", kind: .mac, seed: false)
            MockCore.link(phone, mac)
            _ = try await mac.sendItems(to: phone.deviceId, items: items, progress: nil)
            let clips = Array(try await phone.history(search: "").reversed())
            XCTAssertEqual(clips.count, items.count, label)
            PasteboardSpy.localOnly = []
            let wrote = await SentItemsClipboard.apply(clips, core: phone, to: pb, defaults: defaults)
            XCTAssertTrue(wrote, label)
            XCTAssertEqual(PasteboardSpy.localOnly, [true], label)
        }
    }

    func testWhatTheUserCopiesStillReachesTheirOtherDevices() throws {
        // Case: Copy on a picture and on a PDF (History and Favorites call this without options).
        // Expected: neither write is limited to this iPhone.
        XCTAssertTrue(PasteboardFile.write(try file("Prices.png", png), kind: .image, filename: "Prices.png", to: pb))
        XCTAssertTrue(PasteboardFile.write(try file("Tickets.pdf", Data("%PDF-1.4".utf8)), kind: .file, filename: "Tickets.pdf", to: pb))
        XCTAssertEqual(PasteboardSpy.localOnly, [false, false])
    }

    func testALinkIsOneItemWithItsAddressAndItsText() {
        // Case: a link from the Mac. Expected: one pasteboard item, readable as a URL and as text.
        XCTAssertTrue(SentItemsClipboard.writeText("https://example.com/p", link: true, to: pb))
        XCTAssertEqual(pb.numberOfItems, 1)
        XCTAssertEqual(pb.url, URL(string: "https://example.com/p"))
        XCTAssertEqual(pb.string, "https://example.com/p")
    }
}

/// Records the "local only" choice of every write to a pasteboard, and still makes the write.
@MainActor
private enum PasteboardSpy {
    static var localOnly: [Bool] = []
    private static var undo: [() -> Void] = []

    static func install(on pb: UIPasteboard) {
        localOnly = []
        let cls: AnyClass = object_getClass(pb)!
        let items = #selector(UIPasteboard.setItems(_:options:))
        if let m = class_getInstanceMethod(cls, items) {
            typealias Fn = @convention(c) (UIPasteboard, Selector, NSArray, NSDictionary) -> Void
            let original = method_getImplementation(m)
            let call = unsafeBitCast(original, to: Fn.self)
            let block: @convention(block) (UIPasteboard, NSArray, NSDictionary) -> Void = { pb, list, options in
                MainActor.assumeIsolated {
                    localOnly.append((options[UIPasteboard.OptionsKey.localOnly.rawValue] as? Bool) ?? false)
                }
                call(pb, items, list, options)
            }
            method_setImplementation(m, imp_implementationWithBlock(block))
            undo.append { method_setImplementation(m, original) }
        }
        let providers = #selector(UIPasteboard.setItemProviders(_:localOnly:expirationDate:))
        if let m = class_getInstanceMethod(cls, providers) {
            typealias Fn = @convention(c) (UIPasteboard, Selector, NSArray, Bool, NSDate?) -> Void
            let original = method_getImplementation(m)
            let call = unsafeBitCast(original, to: Fn.self)
            let block: @convention(block) (UIPasteboard, NSArray, Bool, NSDate?) -> Void = { pb, list, local, date in
                MainActor.assumeIsolated { localOnly.append(local) }
                call(pb, providers, list, local, date)
            }
            method_setImplementation(m, imp_implementationWithBlock(block))
            undo.append { method_setImplementation(m, original) }
        }
    }

    static func remove() {
        undo.forEach { $0() }
        undo = []
    }
}
