import XCTest
import LocalPocketKit
@testable import LocalPocketRustCore

/// The activity log's Rust-backed writer (docs/activity-log.md).
final class ActivityLogTests: RustCoreTestCase {
    private var logDir: URL!

    override func setUp() async throws {
        try await super.setUp()
        logDir = tempDir("logs")
    }

    override func tearDown() async throws {
        ActivityLog.backend = nil
        try await super.tearDown()
    }

    private func header() -> [String] {
        ActivityLog.makeHeader(edition: "Test", osName: "macOS", model: "MacBook Pro", deviceName: "Test Mac",
                               locale: Locale(identifier: "en_US"), timeZone: TimeZone(identifier: "Asia/Singapore")!)
    }

    private func files() -> [String] {
        ((try? FileManager.default.contentsOfDirectory(atPath: logDir.path)) ?? []).sorted()
    }

    private func text(_ name: String) throws -> String {
        try String(contentsOf: logDir.appendingPathComponent(name), encoding: .utf8)
    }

    private func export() throws -> String {
        let out = tempDir("export")
        let url = try XCTUnwrap(ActivityLog.backend).export(to: out, fileName: "x.txt", header: ActivityLog.header)
        return try String(contentsOf: url, encoding: .utf8)
    }

    func testHeaderHasVersionOSDeviceLocaleAndTimeZone() {
        // Case: the header built for log_start / log_export.
        // Expected: five lines — app + edition, OS name + version, model and quoted device name, locale, time zone.
        let h = header()
        XCTAssertEqual(h.count, 5)
        XCTAssertTrue(h[0].hasPrefix("FaveShare ") && h[0].hasSuffix(" Test"), h[0])
        XCTAssertTrue(h[1].hasPrefix("macOS "), h[1])
        XCTAssertEqual(h[2], "Device: MacBook Pro \"Test Mac\"")
        XCTAssertEqual(h[3], "Locale: en_US")
        XCTAssertEqual(h[4], "Time zone: Asia/Singapore")
    }

    func testSubscriptionLineIsAddedToHeader() {
        // Case: the subscription state becomes known after start.
        // Expected: the export header ends with "Subscription: <state>".
        ActivityLog.setHeader(["A"])
        ActivityLog.setSubscription("active (trial)")
        XCTAssertEqual(ActivityLog.header, ["A", "Subscription: active (trial)"])
    }

    func testStartCreatesFileWithHeader() throws {
        // Case: start in an empty temp folder as process "app".
        // Expected: one file app-YYYY-MM-DD.log holding the start line and every header line; the backend is installed.
        XCTAssertTrue(RustActivityLog.start(dir: logDir, process: "app", header: header()))
        XCTAssertTrue(ActivityLog.isActive)
        let f = files()
        XCTAssertEqual(f.count, 1)
        XCTAssertTrue(f[0].hasPrefix("app-") && f[0].hasSuffix(".log"), f[0])
        let t = try text(f[0])
        XCTAssertTrue(t.contains("FaveShare started"), t)
        XCTAssertTrue(t.contains("Device: MacBook Pro \"Test Mac\""), t)
        XCTAssertTrue(t.contains("Time zone: Asia/Singapore"), t)
    }

    func testUIEventLandsInFile() throws {
        // Case: a tap is logged with ActivityLog.ui.
        // Expected: a line with level INFO, area "ui" and the message; totalBytes grows above 0.
        RustActivityLog.start(dir: logDir, process: "app", header: [])
        ActivityLog.ui("Tapped Sync now")
        let t = try text(files()[0])
        let line = try XCTUnwrap(t.split(separator: "\n").first { $0.contains("Tapped Sync now") })
        XCTAssertTrue(line.contains("INFO"), String(line))
        XCTAssertTrue(line.contains(" ui "), String(line))
        XCTAssertGreaterThan(ActivityLog.totalBytes, 0)
    }

    func testExportMergesAppAndShareInTimeOrder() throws {
        // Case: the app writes, then the Share Extension (same folder, process "share"), then the app again.
        // Expected: both files exist; the export has the header on top and the three lines in time order.
        RustActivityLog.start(dir: logDir, process: "app", header: header())
        ActivityLog.ui("first from app")
        Thread.sleep(forTimeInterval: 0.01)
        RustActivityLog.start(dir: logDir, process: "share", header: header())
        ActivityLog.ui("second from share")
        Thread.sleep(forTimeInterval: 0.01)
        RustActivityLog.start(dir: logDir, process: "app", header: header())
        ActivityLog.ui("third from app")
        XCTAssertTrue(files().contains { $0.hasPrefix("app-") })
        XCTAssertTrue(files().contains { $0.hasPrefix("share-") })
        let out = try export()
        XCTAssertTrue(out.contains("Device: MacBook Pro \"Test Mac\""))
        let a = try XCTUnwrap(out.range(of: "first from app")).lowerBound
        let b = try XCTUnwrap(out.range(of: "second from share")).lowerBound
        let c = try XCTUnwrap(out.range(of: "third from app")).lowerBound
        XCTAssertLessThan(a, b)
        XCTAssertLessThan(b, c)
    }

    func testClearDeletesFiles() throws {
        // Case: Clear activity log after some entries.
        // Expected: no log text from before remains (size drops to at most a fresh file); new entries still land.
        RustActivityLog.start(dir: logDir, process: "app", header: [])
        ActivityLog.ui("before clear")
        ActivityLog.clear()
        XCTAssertFalse(files().contains { (try? text($0).contains("before clear")) == true })
        ActivityLog.ui("after clear")
        XCTAssertTrue(try export().contains("after clear"))
    }

    func testFavoriteTextNeverLogged() async throws {
        // Case: a favorite with distinctive text and title is created on the real core while logging.
        // Expected: the core logs the operation (area "op"), but neither the text nor the title appear in the export.
        RustActivityLog.start(dir: logDir, process: "app", header: [])
        let core = try makeCore("Log Mac")
        _ = try await core.createText(title: "ZEBRA-TITLE-7731", body: "PURPLE-ELEPHANT-SECRET-4242 https://secret.example/q", kind: .text, collectionId: nil)
        let out = try export()
        XCTAssertTrue(out.contains(" op "), "core operations are logged")
        XCTAssertFalse(out.contains("PURPLE-ELEPHANT"))
        XCTAssertFalse(out.contains("ZEBRA-TITLE"))
        XCTAssertFalse(out.contains("secret.example"))
    }

    func testCallsWithoutBackendDoNothing() {
        // Case: mock builds and previews never start the log.
        // Expected: logging, size, clear and change() are harmless; export reports "not started".
        ActivityLog.backend = nil
        ActivityLog.ui("nothing")
        ActivityLog.change("bonjour", key: "k", "x")
        ActivityLog.clear()
        XCTAssertEqual(ActivityLog.totalBytes, 0)
        XCTAssertThrowsError(try ActivityLog.exportToTemporaryFile(deviceName: "Mac"))
    }

    func testExportFileName() {
        // Case: the default export name for device "Wen's Mac/Pro" at 2026-12-02 16:05 UTC.
        // Expected: FaveShare-log-Wen's Mac-Pro-2026-12-02-1605.txt (slash replaced).
        let d = ISO8601DateFormatter().date(from: "2026-12-02T16:05:00Z")!
        XCTAssertEqual(ActivityLog.exportFileName(deviceName: "Wen's Mac/Pro", date: d, timeZone: TimeZone(identifier: "UTC")!),
                       "FaveShare-log-Wen's Mac-Pro-2026-12-02-1605.txt")
    }
}
