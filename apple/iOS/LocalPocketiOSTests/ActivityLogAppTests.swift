import XCTest
import LocalPocketKit
@testable import LocalPocketiOS

/// The iPhone app's activity log entries (docs/activity-log.md): key user actions produce a line,
/// and no user content (favorite text, collection names, clipboard text) ever reaches the log.
@MainActor
final class ActivityLogAppTests: XCTestCase {
    private var log: ActivityLog.MemoryBackend!

    override func setUp() async throws {
        try await super.setUp()
        log = ActivityLog.MemoryBackend()
        ActivityLog.backend = log
    }

    override func tearDown() async throws {
        ActivityLog.backend = nil
        try await super.tearDown()
    }

    private func started(_ core: MockCore = MockCore(deviceName: "iPhone", kind: .iphone)) async -> AppModel {
        let model = AppTest.model(core)
        await model.start()
        return model
    }

    func testSyncNowIsLogged() async {
        // Case: the user pulls to refresh / taps Sync now.
        // Expected: an INFO ui line "Tapped Sync now".
        let model = await started()
        await model.syncNow()
        XCTAssertTrue(log.lines.contains("INFO ui Tapped Sync now"), log.text)
    }

    func testInviteLogsTapScreenAndAnswer() async {
        // Case: Add my device for the nearby iPhone 17; the mock answers "joined".
        // Expected: the tap (with the device kind), the Inviting sheet and the answer are logged.
        let core = MockCore(deviceName: "iPhone", kind: .iphone, hasGroup: true)
        core.demoInviteDelay = .milliseconds(40)
        let model = await started(core)
        await model.didBecomeActive()
        let d = try! XCTUnwrap(model.nearby.first { $0.id == "demo-iphone" })
        await model.invite(d, mine: true)
        await AppTest.eventually("answered") { model.outgoing?.outcome != nil }
        XCTAssertTrue(log.lines.contains("INFO ui Tapped Add my device (iphone)"), log.text)
        XCTAssertTrue(log.lines.contains("INFO screen Showed Inviting sheet"), log.text)
        XCTAssertTrue(log.lines.contains { $0.hasPrefix("INFO invite Invitation answered:") }, log.text)
    }

    func testLifecycleAndTabsAreLogged() async {
        // Case: the app comes to the foreground, the user opens the Devices tab, then the app goes to the background.
        // Expected: "life Foreground", "screen Showed tab devices" and "life Background" in that order.
        let model = await started()
        await model.didBecomeActive()
        model.tab = .devices
        model.didEnterBackground()
        let l = log.lines
        let f = l.firstIndex(of: "INFO life Foreground"), t = l.firstIndex(of: "INFO screen Showed tab devices"), b = l.firstIndex(of: "INFO life Background")
        XCTAssertNotNil(f); XCTAssertNotNil(t); XCTAssertNotNil(b)
        if let f, let t, let b { XCTAssertTrue(f < t && t < b, log.text) }
    }

    func testSettingsChangeLogsFieldNotContent() async {
        // Case: the user turns off "Check clipboard when opening".
        // Expected: "Changed settings: checkClipboardOnOpen: true → false".
        let model = await started()
        model.updateSettings { $0.checkClipboardOnOpen = false }
        XCTAssertTrue(log.lines.contains("INFO ui Changed settings: checkClipboardOnOpen: true → false"), log.text)
    }

    func testErrorToastIsLoggedWithItsText() async {
        // Case: an action fails and the app shows the error toast.
        // Expected: a WARN error line with the toast's text.
        let model = await started()
        model.showError(CoreError.networkNotAllowed)
        let text = CoreError.networkNotAllowed.errorDescription ?? ""
        XCTAssertTrue(log.lines.contains("WARN error Showed: \(text)"), log.text)
    }

    func testNoUserContentInLog() async {
        // Case: the user creates a collection named "ZEBRA-COLLECTION-55", saves a favorite with text
        // "PURPLE-ELEPHANT-4242" and pastes "MANGO-CLIP-9911" into History.
        // Expected: the actions are logged (collection tap, paste with kind and size), but none of the three texts appear.
        let core = MockCore(deviceName: "iPhone", kind: .iphone)
        let model = await started(core)
        _ = await model.createCollection(named: "ZEBRA-COLLECTION-55")
        _ = try? await core.createText(title: "PURPLE-TITLE", body: "PURPLE-ELEPHANT-4242", kind: .text, collectionId: nil)
        await model.recordPasted(.text("MANGO-CLIP-9911"))
        await AppTest.settle()
        XCTAssertTrue(log.lines.contains("INFO ui Tapped Create collection"), log.text)
        XCTAssertTrue(log.lines.contains("INFO ui Tapped Paste: text 15 B"), log.text)
        for secret in ["ZEBRA", "PURPLE", "MANGO"] {
            XCTAssertFalse(log.text.contains(secret), "\(secret) leaked:\n\(log.text)")
        }
    }

    func testActivityLogSectionWorksWithoutBackend() {
        // Case: a mock run where the file log never started (no backend).
        // Expected: size 0 and exporting throws instead of crashing.
        ActivityLog.backend = nil
        XCTAssertEqual(ActivityLog.totalBytes, 0)
        XCTAssertThrowsError(try ActivityLog.exportToTemporaryFile(deviceName: CoreProvider.deviceName))
    }
}
