import XCTest
import LocalPocketKit
@testable import LocalPocketiOS

/// Settings › Send activity log to … (docs/activity-log.md "Logs sent to the Mac"): the merged
/// log goes as one file to one of my computers over FaveShare's own link, with the same words as
/// Send to …, and without the subscription gate.
@MainActor
final class SendActivityLogTests: XCTestCase {
    private var phone: MockCore!
    private var mac: MockCore!
    private var log: ActivityLog.MemoryBackend!

    override func setUp() async throws {
        try await super.setUp()
        phone = MockCore(deviceName: "iPhone 17", kind: .iphone, seed: false)
        mac = MockCore(deviceName: "Studio Mac", kind: .mac, seed: false)
        MockCore.link(phone, mac)
        log = ActivityLog.MemoryBackend()
        ActivityLog.backend = log
        ActivityLog.info("ui", "Tapped Sync now")
    }

    override func tearDown() async throws {
        ActivityLog.backend = nil
        try await super.tearDown()
    }

    private func macTarget() -> SendTarget { SendTarget(id: mac.deviceId, name: "Studio Mac", kind: .mac, online: true) }

    func test_targets_are_my_computers_only() async {
        // Case: the phone is linked to a Mac / to another iPhone / to nothing.
        // Expected: [Studio Mac]; []; [] (phones never get the log: Settings hides the row).
        let model = AppTest.model(phone)
        let targets = await model.activityLogTargets()
        XCTAssertEqual(targets.map(\.name), ["Studio Mac"])
        XCTAssertEqual(targets.map(\.kind), [.mac])

        let other = MockCore(deviceName: "iPhone 15", kind: .iphone, seed: false)
        MockCore.link(phone, other)
        let phoneOnly = await model.activityLogTargets()
        XCTAssertEqual(phoneOnly, [])

        let alone = AppTest.model(MockCore(deviceName: "iPhone", kind: .iphone, seed: false))
        let none = await alone.activityLogTargets()
        XCTAssertEqual(none, [])
    }

    func test_sends_the_merged_log_as_one_text_file() async throws {
        // Case: Send activity log to Studio Mac.
        // Expected: true; the Mac got one `.file` item named FaveShare-log-iPhone 17-<date>.txt,
        // text/plain, holding the log (header + the entry); toast "Sent to Studio Mac"; the
        // temporary export is deleted afterwards; a `ui` line names the target.
        let model = AppTest.model(phone)
        let ok = await model.sendActivityLog(to: macTarget(), deviceName: "iPhone 17")
        XCTAssertTrue(ok)
        XCTAssertEqual(phone.sentLog.count, 1)
        let item = try XCTUnwrap(phone.sentLog.first?.items.first)
        XCTAssertEqual(phone.sentLog.first?.items.count, 1)
        XCTAssertEqual(phone.sentLog.first?.targetId, mac.deviceId)
        XCTAssertEqual(item.kind, .file)
        XCTAssertEqual(item.mime, "text/plain")
        let name = try XCTUnwrap(item.name)
        XCTAssertTrue(name.hasPrefix("FaveShare-log-iPhone 17-") && name.hasSuffix(".txt"), name)
        XCTAssertEqual(item.fileURL?.lastPathComponent, name)
        XCTAssertEqual(model.toast?.message, "Sent to Studio Mac")
        let file = try XCTUnwrap(item.fileURL)
        XCTAssertFalse(FileManager.default.fileExists(atPath: file.path), "temporary export left behind")
        let arrived = try await mac.history(search: "")
        XCTAssertEqual(arrived.map(\.text), [name])
        guard case .file(let url) = try await mac.clipContent(id: arrived[0].id) else { return XCTFail("not a file") }
        let body = try String(contentsOf: url, encoding: .utf8)
        XCTAssertTrue(body.contains("INFO ui Tapped Sync now"), body)
        XCTAssertTrue(log.lines.contains("INFO ui Tapped Send activity log to Studio Mac"), log.text)
    }

    func test_history_off_on_the_mac_says_so() async throws {
        // Case: History is off on the Mac. Expected: false; toast "Turn on History on Studio Mac to
        // send things there." (the Send to … words); nothing arrives.
        var s = await mac.settings()
        s.historyEnabled = false
        try await mac.updateSettings(s)
        let model = AppTest.model(phone)
        let ok = await model.sendActivityLog(to: macTarget(), deviceName: "iPhone 17")
        XCTAssertFalse(ok)
        XCTAssertEqual(model.toast?.message, "Turn on History on Studio Mac to send things there.")
        let arrived = try await mac.history(search: "")
        XCTAssertEqual(arrived, [])
    }

    func test_unreachable_says_couldnt_reach() async {
        // Case: the send throws (Mac off or another network). Expected: false; toast "Couldn't
        // reach Studio Mac. Check that it's on, FaveShare is open there, and you're on the same Wi-Fi."
        phone.sendError = .other("unreachable")
        let model = AppTest.model(phone)
        let ok = await model.sendActivityLog(to: macTarget(), deviceName: "iPhone 17")
        XCTAssertFalse(ok)
        XCTAssertEqual(model.toast?.message,
                       "Couldn't reach Studio Mac. Check that it's on, FaveShare is open there, and you're on the same Wi-Fi.")
    }

    func test_no_log_says_so_and_sends_nothing() async {
        // Case: the activity log isn't running. Expected: false; toast "The activity log is not
        // available."; nothing sent.
        ActivityLog.backend = nil
        let model = AppTest.model(phone)
        let ok = await model.sendActivityLog(to: macTarget(), deviceName: "iPhone 17")
        XCTAssertFalse(ok)
        XCTAssertEqual(model.toast?.message, "The activity log is not available.")
        XCTAssertTrue(phone.sentLog.isEmpty)
    }

    func test_not_gated_by_the_subscription() async {
        // Case: no subscription (forced inactive), which blocks adding favorites. Expected: the log
        // still goes (it is for fixing problems) and no paywall opens.
        let model = AppTest.model(phone, launch: AppTest.launch { $0.subscription = "inactive" })
        XCTAssertFalse(model.requirePaid())
        model.showPaywall = false
        let ok = await model.sendActivityLog(to: macTarget(), deviceName: "iPhone 17")
        XCTAssertTrue(ok)
        XCTAssertFalse(model.showPaywall)
        XCTAssertEqual(phone.sentLog.count, 1)
    }
}
