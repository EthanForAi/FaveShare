import XCTest
import UIKit
import LocalPocketKit
@testable import LocalPocketiOS

/// Android phones and Windows PCs in the iPhone's group: icon, kind name (en and zh-Hans), the
/// "… away" sync pill and the delete confirmation.
final class AndroidWindowsPeerTests: XCTestCase {
    private func dev(_ name: String, _ kind: DeviceKind, this: Bool = false) -> DeviceInfo {
        DeviceInfo(id: "id-\(name)", name: name, kind: kind, isThisDevice: this, online: false, status: "", favoriteCount: nil)
    }
    private lazy var me = dev("iPhone", .iphone, this: true)

    /// The translation of `key` in the app's zh-Hans catalog.
    private func zhHans(_ key: String) -> String? {
        guard let path = Bundle.main.path(forResource: "zh-Hans", ofType: "lproj"), let b = Bundle(path: path) else { return nil }
        let v = b.localizedString(forKey: key, value: "\u{0}", table: nil)
        return v == "\u{0}" ? nil : v
    }

    func testIconsForEveryKind() {
        // Case: the symbol of every DeviceKind.
        // Expected: Android "smartphone", Windows "pc"; each exists as an SF Symbol.
        let kinds: [DeviceKind] = [.mac, .iphone, .ipad, .windows, .android, .other]
        XCTAssertEqual(kinds.map(\.symbol), ["laptopcomputer", "iphone", "ipad", "pc", "smartphone", "desktopcomputer"])
        for k in kinds { XCTAssertNotNil(UIImage(systemName: k.symbol), "\(k)") }
    }

    func testKindNamesInEnglishAndChinese() {
        // Case: kind names, en (test language) and the zh-Hans catalog.
        // Expected: en Mac/iPhone/iPad/PC/Android phone/device; zh-Hans "Android 手机", "PC", "设备".
        let kinds: [DeviceKind] = [.mac, .iphone, .ipad, .windows, .android, .other]
        XCTAssertEqual(kinds.map(\.displayName), ["Mac", "iPhone", "iPad", "PC", "Android phone", "device"])
        XCTAssertEqual(zhHans("Android phone"), "Android 手机")
        XCTAssertEqual(zhHans("PC"), "PC")
        XCTAssertEqual(zhHans("device"), "设备")
    }

    func testAwayPill() {
        // Case: every other device away; the other device is a Mac / PC / Android phone / mixed / none.
        // Expected: "Mac away", "PC away", "Android phone away", "Devices away", "Mac away"; zh-Hans "%@ 不在附近", "设备不在附近".
        XCTAssertEqual(PeerWording.awayLabel([me, dev("MacBook", .mac)]), "Mac away")
        XCTAssertEqual(PeerWording.awayLabel([me, dev("Desk PC", .windows)]), "PC away")
        XCTAssertEqual(PeerWording.awayLabel([me, dev("Pixel 9", .android)]), "Android phone away")
        XCTAssertEqual(PeerWording.awayLabel([me, dev("MacBook", .mac), dev("Pixel 9", .android)]), "Devices away")
        XCTAssertEqual(PeerWording.awayLabel([me]), "Mac away")
        XCTAssertEqual(PeerWording.awayLabel([me, dev("Pixel 9", .android), dev("Pixel 8", .android)]), "Android phone away")
        XCTAssertEqual(zhHans("%@ away"), "%@ 不在附近")
        XCTAssertEqual(zhHans("Devices away"), "设备不在附近")
    }

    func testDeleteConfirmation() {
        // Case: delete confirmation text with a Mac, a PC, an Android phone, mixed kinds, no other device.
        // Expected: the Mac case keeps the old text; with no other device of mine it no longer claims a Mac
        // ("It is in Recently Deleted for 30 days.", journey finding F1); PC/Android name the kind; mixed says
        // "all your devices".
        let old = "It leaves your iPhone and your Mac. You can restore it for 30 days."
        XCTAssertEqual(PeerWording.deleteMessage([me, dev("MacBook", .mac)]), old)
        XCTAssertEqual(PeerWording.deleteMessage([me]), "It is in Recently Deleted for 30 days.")
        XCTAssertEqual(PeerWording.deleteMessage([me, dev("Desk PC", .windows)]), "It leaves your iPhone and your PC. You can restore it for 30 days.")
        XCTAssertEqual(PeerWording.deleteMessage([me, dev("Pixel 9", .android)]), "It leaves your iPhone and your Android phone. You can restore it for 30 days.")
        XCTAssertEqual(PeerWording.deleteMessage([me, dev("Desk PC", .windows), dev("MacBook", .mac)]), "It leaves all your devices. You can restore it for 30 days.")
        XCTAssertEqual(zhHans("It leaves your iPhone and your %@. You can restore it for 30 days."), "它会从你的 iPhone 和 %@ 上移除。30 天内可以恢复。")
        XCTAssertEqual(zhHans("It leaves all your devices. You can restore it for 30 days."), "它会从你的所有设备上移除。30 天内可以恢复。")
    }

    func testSharedKind() {
        // Case: sharedKind with no other device, one kind, two kinds; this device's own kind is ignored.
        // Expected: nil, the kind, nil.
        XCTAssertNil(PeerWording.sharedKind([me]))
        XCTAssertEqual(PeerWording.sharedKind([me, dev("Desk PC", .windows)]), .windows)
        XCTAssertNil(PeerWording.sharedKind([me, dev("Desk PC", .windows), dev("Pixel 9", .android)]))
    }
}
