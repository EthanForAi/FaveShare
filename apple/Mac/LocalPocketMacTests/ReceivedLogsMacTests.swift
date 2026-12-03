import XCTest
import AppKit
import LocalPocketKit
@testable import LocalPocketMac

/// Activity logs sent to the Mac (docs/activity-log.md "Logs sent to the Mac"): kept as files in
/// `<data dir>/received-logs/<device>/`, never in History or on the clipboard; everything else
/// sent alongside still follows the Send to … rules.
@MainActor
final class ReceivedLogsMacTests: XCTestCase {
    private var phone: MockCore!
    private var mac: MockCore!
    private var env: AppEnvironment!
    private var log: ActivityLog.MemoryBackend!
    private var pb: NSPasteboard { env.history.pasteboard }
    private let logName = "FaveShare-log-iPhone 17-2026-12-03-1549.txt"
    private let logBody = "FaveShare activity log\nFaveShare 1.2.2 (29)\n\n2026-12-03 15:49:01.000 +08:00 INFO  ui       Tapped Sync now\n"

    override func setUp() async throws {
        phone = MockCore(deviceName: "iPhone 17", kind: .iphone, seed: false)
        mac = MockCore(deviceName: "Studio Mac", kind: .mac, seed: false)
        MockCore.link(phone, mac)
        env = startedEnv(mac)
        try? FileManager.default.removeItem(at: env.receivedLogs.root)
        log = ActivityLog.MemoryBackend()
        ActivityLog.backend = log
        await settle()
    }

    override func tearDown() async throws {
        ActivityLog.backend = nil
        pb.releaseGlobally()
        try? FileManager.default.removeItem(at: env.receivedLogs.root)
        env = nil
    }

    private func tempFile(_ name: String, _ data: Data) -> URL {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("lp-log-\(UUID().uuidString)")
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let u = dir.appendingPathComponent(name)
        try? data.write(to: u)
        return u
    }

    private func logItem(_ name: String? = nil, body: String? = nil) -> SendItem {
        let n = name ?? logName
        return SendItem(kind: .file, name: n, mime: "text/plain", fileURL: tempFile(n, Data((body ?? logBody).utf8)))
    }

    private func send(_ items: [SendItem], from core: MockCore? = nil) async throws {
        let sender = core ?? phone!
        let out = try await sender.sendItems(to: mac.deviceId, items: items, progress: nil)
        XCTAssertEqual(out, .sent(stored: items.count, failed: 0))
    }

    private func files(_ device: String) -> [String] {
        let dir = env.receivedLogs.root.appendingPathComponent(device)
        return ((try? FileManager.default.contentsOfDirectory(atPath: dir.path)) ?? []).sorted()
    }

    // MARK: Names

    func test_log_names() {
        // Case: export names from every app (device names with spaces, CJK, dashes) and look-alikes.
        // Expected: only `FaveShare-log-<device>-YYYY-MM-DD-HHmm.txt` matches.
        for ok in [logName, "FaveShare-log-文勖的iPhone-2026-12-03-0847.txt", "FaveShare-log-Pixel-8-Pro-2026-01-31-2359.txt",
                   "FaveShare-log-device-2026-12-03-1549.txt", "FaveShare-log-Studio Mac-2026-12-03-1549.txt"] {
            XCTAssertTrue(ReceivedLogs.isLogName(ok), ok)
        }
        for no in ["Notes.txt", "FaveShare-log-2026-12-03-1549.txt", "FaveShare-log-iPhone-2026-12-03-1549.log",
                   "FaveShare-log-iPhone-2026-12-03.txt", "FaveShare-log-iPhone-2026-12-03-1549.txt.zip",
                   "My FaveShare-log-iPhone-2026-12-03-1549.txt", "faveshare-log-iPhone-2026-12-03-1549.txt", ""] {
            XCTAssertFalse(ReceivedLogs.isLogName(no), no)
        }
    }

    func test_device_folder_names() {
        // Case: device names with characters unsafe in paths. Expected: replaced with "-", never
        // hidden, never empty.
        XCTAssertEqual(ReceivedLogs.folderName(for: "iPhone 17"), "iPhone 17")
        XCTAssertEqual(ReceivedLogs.folderName(for: "文勖的iPhone"), "文勖的iPhone")
        XCTAssertEqual(ReceivedLogs.folderName(for: "A/B:C"), "A-B-C")
        XCTAssertEqual(ReceivedLogs.folderName(for: "  Pixel\n"), "Pixel")
        XCTAssertEqual(ReceivedLogs.folderName(for: "..hidden"), "hidden")
        XCTAssertEqual(ReceivedLogs.folderName(for: ".."), "device")
        XCTAssertEqual(ReceivedLogs.folderName(for: "   "), "device")
    }

    // MARK: Arrival

    func test_a_log_is_kept_as_a_file_not_in_history_or_on_the_clipboard() async throws {
        // Case: the iPhone sends its activity log, Send to clipboard on (default).
        // Expected: `received-logs/iPhone 17/<name>` with the same bytes; not in History; the
        // pasteboard untouched; toast "Activity log from iPhone 17 saved"; a `log` line naming the file.
        pb.clearContents()
        let before = pb.changeCount
        try await send([logItem()])
        await waitUntil("toast") { self.env.toasts.current?.message == "Activity log from iPhone 17 saved" }
        XCTAssertEqual(files("iPhone 17"), [logName])
        let saved = env.receivedLogs.root.appendingPathComponent("iPhone 17").appendingPathComponent(logName)
        XCTAssertEqual(try String(contentsOf: saved, encoding: .utf8), logBody)
        await waitUntil("history empty") { (try? await self.mac.history(search: ""))?.isEmpty == true }
        await env.history.refresh()
        XCTAssertTrue(env.history.clips.isEmpty)
        XCTAssertEqual(pb.changeCount, before)
        XCTAssertTrue(log.lines.contains("INFO log Received activity log from iPhone 17: received-logs/iPhone 17/\(logName)"), log.text)
        XCTAssertTrue(env.receivedLogs.hasLogs)
    }

    func test_a_log_with_a_photo_keeps_the_log_and_copies_the_photo() async throws {
        // Case: one send with the log and a photo. Expected: the log in received-logs; History has
        // only the photo; the clipboard has the photo; the log toast is the one left on screen.
        let png = pngData(4, 4)
        try await send([logItem(), SendItem(kind: .image, name: "Beach.png", mime: "image/png", fileURL: tempFile("Beach.png", png))])
        await waitUntil("toast") { self.env.toasts.current?.message == "Activity log from iPhone 17 saved" }
        XCTAssertEqual(files("iPhone 17"), [logName])
        await env.history.refresh()
        XCTAssertEqual(env.history.clips.map(\.text), ["Beach.png"])
        XCTAssertEqual(pb.data(forType: .png), png)
    }

    func test_other_text_files_are_not_logs() async throws {
        // Case: a .txt that is not an export, and a text item whose text is a log name.
        // Expected: both in History, nothing in received-logs, the usual "2 items" toast.
        try await send([SendItem(kind: .file, name: "Notes.txt", mime: "text/plain", fileURL: tempFile("Notes.txt", Data("hi".utf8))),
                        SendItem(kind: .text, text: logName)])
        await waitUntil("toast") { self.env.toasts.current?.message.hasPrefix("2 items from iPhone 17") == true }
        XCTAssertFalse(env.receivedLogs.hasLogs)
        await env.history.refresh()
        XCTAssertEqual(Set(env.history.clips.map(\.text)), ["Notes.txt", logName])
    }

    func test_the_same_name_twice_keeps_both() async throws {
        // Case: two sends of a log with the same name (same minute). Expected: "<name>" and "<stem> 2.txt".
        try await send([logItem(body: "first")])
        await waitUntil("first") { self.files("iPhone 17").count == 1 }
        try await send([logItem(body: "second")])
        await waitUntil("second") { self.files("iPhone 17").count == 2 }
        XCTAssertEqual(files("iPhone 17"), ["FaveShare-log-iPhone 17-2026-12-03-1549 2.txt", logName])
        let second = env.receivedLogs.root.appendingPathComponent("iPhone 17/FaveShare-log-iPhone 17-2026-12-03-1549 2.txt")
        XCTAssertEqual(try String(contentsOf: second, encoding: .utf8), "second")
    }

    func test_each_device_has_its_own_folder() async throws {
        // Case: logs from two of my phones. Expected: one folder per sender name.
        let pixel = MockCore(deviceName: "Pixel 8", kind: .android, seed: false)
        MockCore.link(pixel, mac)
        await settle()
        try await send([logItem("FaveShare-log-Pixel 8-2026-12-03-1600.txt")], from: pixel)
        await waitUntil("pixel") { self.files("Pixel 8").count == 1 }
        try await send([logItem()])
        await waitUntil("iphone") { self.files("iPhone 17").count == 1 }
        XCTAssertEqual(files("Pixel 8"), ["FaveShare-log-Pixel 8-2026-12-03-1600.txt"])
    }

    func test_history_off_refuses_and_keeps_nothing() async throws {
        // Case: History is off on the Mac. Expected: the send is refused (History off) and nothing
        // is written to received-logs.
        var s = await mac.settings()
        s.historyEnabled = false
        try await mac.updateSettings(s)
        let out = try await phone.sendItems(to: mac.deviceId, items: [logItem()], progress: nil)
        XCTAssertEqual(out, .refused(.historyOff, neededBytes: 0))
        await settle(300)
        XCTAssertFalse(env.receivedLogs.hasLogs)
    }

    // MARK: Files

    func test_only_the_newest_logs_are_kept_per_device() throws {
        // Case: keepPerDevice 3, five logs saved. Expected: the three newest remain.
        var logs = ReceivedLogs(dataDirectory: FileManager.default.temporaryDirectory.appendingPathComponent("lp-rl-\(UUID().uuidString)"))
        logs.keepPerDevice = 3
        for i in 1...5 {
            let u = tempFile("x.txt", Data("\(i)".utf8))
            _ = try logs.save(u, named: "FaveShare-log-iPhone-2026-12-03-100\(i).txt", from: "iPhone")
            Thread.sleep(forTimeInterval: 0.02)   // distinct modification dates
        }
        let left = try FileManager.default.contentsOfDirectory(atPath: logs.root.appendingPathComponent("iPhone").path).sorted()
        XCTAssertEqual(left, ["FaveShare-log-iPhone-2026-12-03-1003.txt", "FaveShare-log-iPhone-2026-12-03-1004.txt",
                              "FaveShare-log-iPhone-2026-12-03-1005.txt"])
        try? FileManager.default.removeItem(at: logs.root.deletingLastPathComponent())
    }

    func test_has_logs_is_false_until_one_arrives() {
        // Case: no folder, an empty device folder, a folder with a stray non-.txt file.
        // Expected: false in each case (Settings hides "Logs from my devices").
        XCTAssertFalse(env.receivedLogs.hasLogs)
        let dir = env.receivedLogs.root.appendingPathComponent("iPhone 17")
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        XCTAssertFalse(env.receivedLogs.hasLogs)
        try? Data().write(to: dir.appendingPathComponent(".DS_Store"))
        XCTAssertFalse(env.receivedLogs.hasLogs)
    }
}
