import XCTest
import AppKit
import LocalPocketKit
@testable import LocalPocketMac

/// Android phones and Windows PCs as members of the Mac's group: icon, kind name (en and zh-Hans)
/// and the status lines that name the other device.
@MainActor
final class AndroidWindowsPeerTests: XCTestCase {
    private let me = member("Studio Mac", .mac, this: true)

    private func model(_ phase: SyncPhase, others: [DeviceInfo], online: Int = 0, pending: Int = 0) -> SyncStatusModel {
        let s = SyncStatusModel(core: MockCore(deviceName: "Mac", kind: .mac))
        s.apply(status: SyncStatus(phase: phase, onlinePeers: online, totalPeers: others.count, pendingChanges: pending),
                group: GroupState(hasGroup: true, members: [me] + others, passwordChangeRecommended: false, removedFromGroup: false))
        return s
    }

    /// The translation of `key` in the app's zh-Hans catalog.
    private func zhHans(_ key: String) -> String? {
        guard let path = Bundle.main.path(forResource: "zh-Hans", ofType: "lproj"), let b = Bundle(path: path) else { return nil }
        let v = b.localizedString(forKey: key, value: "\u{0}", table: nil)
        return v == "\u{0}" ? nil : v
    }

    func test_android_and_windows_icons_are_not_apple_hardware() {
        // Case: the symbol of an Android and a Windows member.
        // Expected: "smartphone" and "pc", both real SF Symbols, not "iphone" or "laptopcomputer".
        XCTAssertEqual(DeviceKind.android.symbol, "smartphone")
        XCTAssertEqual(DeviceKind.windows.symbol, "pc")
        for k in [DeviceKind.android, .windows] { XCTAssertNotNil(NSImage(systemSymbolName: k.symbol, accessibilityDescription: nil), "\(k)") }
    }

    func test_kind_names_in_english_and_chinese() {
        // Case: kind names for Android and Windows, en (test language) and the zh-Hans catalog.
        // Expected: en "Android phone" / "PC"; zh-Hans "Android 手机" / "PC".
        XCTAssertEqual(DeviceKind.android.displayName, "Android phone")
        XCTAssertEqual(DeviceKind.windows.displayName, "PC")
        XCTAssertEqual(zhHans("Android phone"), "Android 手机")
        XCTAssertEqual(zhHans("PC"), "PC")
    }

    func test_status_lines_name_an_android_phone() {
        // Case: one Android phone in the group, nearby / away / syncing.
        // Expected: the pill uses its name; the menu title, saved toast and delete text say "your Android phone".
        let pixel = member("Pixel 9", .android)
        let nearby = model(.idle, others: [pixel], online: 1)
        XCTAssertEqual(nearby.peerKindName, "Android phone")
        XCTAssertEqual(nearby.pill.text, "Pixel 9 nearby")
        XCTAssertEqual(nearby.menuTitle, "Up to date with your Android phone")
        XCTAssertEqual(nearby.savedMessage, "Saved. On its way to your Android phone.")
        XCTAssertEqual(nearby.deleteExplanation, "It leaves your Mac and your Android phone. You can restore it from Recently deleted for 30 days.")
        let away = model(.idle, others: [member("Pixel 9", .android, online: false)])
        XCTAssertEqual(away.pill.text, "Pixel 9 away")
        XCTAssertEqual(away.menuTitle, "Your Android phone is away")
        XCTAssertEqual(model(.syncing, others: [pixel], online: 1).menuTitle, "Syncing with your Android phone…")
    }

    func test_status_lines_name_a_windows_pc() {
        // Case: one Windows PC in the group, nearby and away with 2 changes waiting.
        // Expected: "your PC" in every line.
        let pc = member("Desk PC", .windows)
        XCTAssertEqual(model(.idle, others: [pc], online: 1).menuTitle, "Up to date with your PC")
        let waiting = model(.idle, others: [member("Desk PC", .windows, online: false)], pending: 2)
        XCTAssertEqual(waiting.menuTitle, "2 changes waiting for your PC")
        XCTAssertEqual(waiting.savedMessage, "Saved. It will reach your PC on Wi-Fi.")
    }

    func test_mixed_iphone_android_windows_group() {
        // Case: an iPhone, an Android phone and a Windows PC with this Mac.
        // Expected: "other devices" in the kind lines and "3 devices nearby" on the pill; delete is "Delete on all devices".
        let s = model(.idle, others: [member("Wen's iPhone"), member("Pixel 9", .android), member("Desk PC", .windows)], online: 3)
        XCTAssertEqual(s.peerKindName, "other devices")
        XCTAssertEqual(s.pill.text, "3 devices nearby")
        XCTAssertEqual(s.menuTitle, "Up to date with your other devices")
        XCTAssertEqual(s.deleteButtonTitle, "Delete on all devices")
    }

    func test_stop_syncing_text_no_longer_names_iphones() {
        // Case: the changed "Stop syncing this Mac" explanation, en and zh-Hans.
        // Expected: en says "your other devices"; zh-Hans "其他设备" and not "iPhone".
        let en = String(localized: "This Mac stops syncing with your other devices and with your team. Favorites already on it stay. To sync again, join with a code from one of your devices or accept an invitation.")
        XCTAssertTrue(en.contains("your other devices"))
        XCTAssertFalse(en.contains("iPhone"))
        let zh = zhHans("This Mac stops syncing with your other devices and with your team. Favorites already on it stay. To sync again, join with a code from one of your devices or accept an invitation.")
        XCTAssertNotNil(zh)
        XCTAssertTrue(zh?.contains("其他设备") == true)
        XCTAssertFalse(zh?.contains("iPhone") == true)
    }
}
