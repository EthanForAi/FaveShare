import XCTest
import LocalPocketKit
@testable import LocalPocketMac

/// The Mac app's activity log entries (docs/activity-log.md): key user actions produce a line, and
/// no user content reaches the log.
@MainActor
final class ActivityLogMacTests: XCTestCase {
    private var log: ActivityLog.MemoryBackend!
    private let iphone = NearbyDevice(id: "demo-iphone", model: "iPhone 17", kind: .iphone, shortCode: "4821", inOtherGroup: false)

    override func setUp() async throws {
        try await super.setUp()
        log = ActivityLog.MemoryBackend()
        ActivityLog.backend = log
    }

    override func tearDown() async throws {
        ActivityLog.backend = nil
        try await super.tearDown()
    }

    func testInviteIsLogged() async {
        // Case: Add my device for the nearby iPhone 17 from a Mac without a group; it answers "joined".
        // Expected: the action (with kind), the Inviting sheet and "Invitation answered: joined".
        let core = MockCore(deviceName: "Studio Mac", kind: .mac, hasGroup: false)
        core.demoInviteOutcome = .joined
        core.demoInviteDelay = .milliseconds(40)
        let env = startedEnv(core)
        await env.devices.reloadNearby()
        await env.devices.invite(iphone, mine: true)
        _ = await waitUntil("answered") { env.devices.outgoing?.outcome != nil }
        XCTAssertTrue(log.lines.contains("INFO ui Add my device (iphone)"), log.text)
        XCTAssertTrue(log.lines.contains("INFO screen Showed Inviting sheet"), log.text)
        XCTAssertTrue(log.lines.contains("INFO invite Invitation answered: joined"), log.text)
    }

    func testSettingsChangeAndSidebarAreLogged() async {
        // Case: the user pauses sync in Settings and opens History in the sidebar.
        // Expected: "Changed settings: syncPaused: false → true" and "Showed history".
        let env = startedEnv(MockCore(deviceName: "Mac", kind: .mac))
        await env.settings.update { $0.syncPaused = true }
        env.library.sidebar = .history
        XCTAssertTrue(log.lines.contains("INFO ui Changed settings: syncPaused: false → true"), log.text)
        XCTAssertTrue(log.lines.contains("INFO screen Showed history"), log.text)
    }

    func testWarningToastLoggedButSuccessToastNot() async {
        // Case: a success toast naming an item ("“ZEBRA-NOTE” arrived") and a warning toast.
        // Expected: only the warning is logged, with its text; the item's title is never logged.
        let env = startedEnv(MockCore(deviceName: "Mac", kind: .mac))
        env.toasts.show("“ZEBRA-NOTE” arrived from iPhone", style: .success)
        env.toasts.show("Update FaveShare on iPhone to keep syncing.", style: .warning)
        XCTAssertTrue(log.lines.contains("WARN error Showed: Update FaveShare on iPhone to keep syncing."), log.text)
        XCTAssertFalse(log.text.contains("ZEBRA"), log.text)
    }

    func testCollectionNameNeverLogged() async {
        // Case: the sidebar shows a collection whose name is "ZEBRA-COLLECTION".
        // Expected: the screen line names the collection by its short id only.
        let core = MockCore(deviceName: "Mac", kind: .mac)
        let env = startedEnv(core)
        let id = try! await core.createCollection(name: "ZEBRA-COLLECTION", parentId: nil)
        env.library.sidebar = .collection(id)
        XCTAssertTrue(log.lines.contains("INFO screen Showed collection \(ActivityLog.short(id))"), log.text)
        XCTAssertFalse(log.text.contains("ZEBRA"), log.text)
    }

    func testExportFileNameUsesDeviceAndMinute() {
        // Case: the default name in the Save dialog for "Studio Mac" at 2026-12-02 09:07 in UTC.
        // Expected: FaveShare-log-Studio Mac-2026-12-02-0907.txt.
        let d = ISO8601DateFormatter().date(from: "2026-12-02T09:07:30Z")!
        XCTAssertEqual(ActivityLog.exportFileName(deviceName: "Studio Mac", date: d, timeZone: TimeZone(identifier: "UTC")!),
                       "FaveShare-log-Studio Mac-2026-12-02-0907.txt")
    }

    func testMacHeaderNamesEditionAndDevice() {
        // Case: the header the Mac passes to log_start.
        // Expected: the first line names FaveShare and the edition; a "Device:" line has the quoted device name; macOS is named.
        let h = CoreProvider.header()
        XCTAssertTrue(h[0].hasPrefix("FaveShare "), h[0])
        XCTAssertTrue(h[0].contains("Direct download") || h[0].contains("Mac App Store"), h[0])
        XCTAssertTrue(h.contains { $0.hasPrefix("macOS ") }, "\(h)")
        XCTAssertTrue(h.contains { $0.hasPrefix("Device: ") && $0.hasSuffix("\"\(LaunchOptions.deviceName)\"") }, "\(h)")
    }
}
