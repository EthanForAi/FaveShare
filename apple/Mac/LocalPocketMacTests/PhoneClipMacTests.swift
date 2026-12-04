import XCTest
import AppKit
import LocalPocketKit
@testable import LocalPocketMac

/// Text copied on my phone → this Mac's clipboard (`lp_store::phone_clip`; the core decides,
/// MockCore answers like it): the write on every History change, the toast, own-write marking
/// (no re-capture, so nothing goes back to the phone), taken once, a copy made here wins (also
/// one History did not record, also one not polled yet), and the setting.
@MainActor
final class PhoneClipMacTests: XCTestCase {
    private var mac: MockCore!
    private var env: AppEnvironment!
    private var pb: NSPasteboard { env.history.pasteboard }

    override func setUp() async throws {
        mac = MockCore(deviceName: "Studio Mac", kind: .mac, seed: false)
        env = startedEnv(mac)
        await settle()
    }

    override func tearDown() async throws {
        env.clipboard.stop()
        pb.releaseGlobally()
        env = nil
    }

    private func phoneClip(_ id: String, _ kind: FavoriteKind = .text, _ text: String, ago: TimeInterval = 5,
                           from: String? = "Wen's iPhone") -> HistoryClip {
        clip(id: id, kind: kind, text: text, at: Date().addingTimeInterval(-ago), bytes: Int64(text.utf8.count), storedAs: "", from: from)
    }

    private func put(_ s: String) {
        pb.clearContents()
        pb.setString(s, forType: .string)
    }

    /// Lets a History change reach the app and the clipboard step finish.
    private func historyChanged() async {
        mac.simulateHistoryChanged()
        await settle(200)
    }

    func test_text_lands_on_the_clipboard_marked_as_own_write_with_toast() async {
        // Case: a text copied on "Wen's iPhone" 5 s ago; History changes.
        // Expected: the pasteboard holds exactly "milk and eggs" (no .URL), marked as FaveShare's
        // own write; toast "Text from Wen's iPhone · copied, ready to paste"; taken once.
        put("before")
        mac.phoneClipAnswer = phoneClip("p1", .text, "milk and eggs")
        await historyChanged()
        XCTAssertEqual(pb.string(forType: .string), "milk and eggs")
        XCTAssertNil(pb.string(forType: .URL))
        XCTAssertTrue(pb.types?.contains(ClipboardReader.ownWriteType) ?? false)
        XCTAssertTrue(PasteboardWriter.holdsOwnWrite(pb))
        XCTAssertEqual(env.toasts.current?.message, "Text from Wen's iPhone · copied, ready to paste")
        XCTAssertEqual(mac.takenPhoneClips, ["p1"])
    }

    func test_link_goes_as_string_and_url() async {
        // Case: a link copied on the phone. Expected: .string and .URL both
        // "https://example.com/menu"; toast "Link from Wen's iPhone · copied, ready to paste".
        mac.phoneClipAnswer = phoneClip("p1", .link, "https://example.com/menu")
        await historyChanged()
        XCTAssertEqual(pb.string(forType: .string), "https://example.com/menu")
        XCTAssertEqual(pb.string(forType: .URL), "https://example.com/menu")
        XCTAssertEqual(env.toasts.current?.message, "Link from Wen's iPhone · copied, ready to paste")
    }

    func test_code_goes_as_plain_text() async {
        // Case: code copied on the phone. Expected: "git pull --rebase" as plain text (no .URL),
        // toast "Text from Wen's iPhone · copied, ready to paste".
        mac.phoneClipAnswer = phoneClip("p1", .code, "git pull --rebase")
        await historyChanged()
        XCTAssertEqual(pb.string(forType: .string), "git pull --rebase")
        XCTAssertNil(pb.string(forType: .URL))
        XCTAssertEqual(env.toasts.current?.message, "Text from Wen's iPhone · copied, ready to paste")
    }

    func test_unknown_device_name_says_your_other_device() async {
        // Case: the clip carries no device name. Expected: toast "Text from your other device · copied, ready to paste".
        mac.phoneClipAnswer = phoneClip("p1", .text, "x", from: nil)
        await historyChanged()
        XCTAssertEqual(env.toasts.current?.message, "Text from your other device · copied, ready to paste")
    }

    func test_taken_once_never_written_again() async {
        // Case: applied, then the user copies "mine" here, then History changes twice more.
        // Expected: the pasteboard keeps "mine" (change count unchanged), the core was asked
        // each time, and only one clip was ever taken.
        mac.phoneClipAnswer = phoneClip("p1", .text, "from phone")
        await historyChanged()
        XCTAssertEqual(pb.string(forType: .string), "from phone")
        put("mine")
        let count = pb.changeCount
        await historyChanged()
        await historyChanged()
        XCTAssertEqual(pb.string(forType: .string), "mine")
        XCTAssertEqual(pb.changeCount, count)
        XCTAssertEqual(mac.takenPhoneClips, ["p1"])
        XCTAssertEqual(mac.phoneClipAsks.count, 3)
    }

    func test_an_image_is_never_written_even_if_answered() async {
        // Case: the core (wrongly) answers an image. Expected: the pasteboard keeps "before", no toast.
        put("before")
        mac.phoneClipAnswer = phoneClip("p1", .image, "Photo.png")
        await historyChanged()
        XCTAssertEqual(pb.string(forType: .string), "before")
        XCTAssertNil(env.toasts.current)
    }

    func test_same_text_already_there_is_left_alone() async {
        // Case: the pasteboard already holds "same text" (another route put it there).
        // Expected: no write (change count unchanged), no toast; the clip is still taken (never again).
        put("same text")
        let count = pb.changeCount
        mac.phoneClipAnswer = phoneClip("p1", .text, "same text")
        await historyChanged()
        XCTAssertEqual(pb.changeCount, count)
        XCTAssertNil(env.toasts.current)
        XCTAssertEqual(mac.takenPhoneClips, ["p1"])
    }

    func test_setting_off_leaves_the_clipboard_alone_and_on_again_applies() async {
        // Case: "Put what I copy on my phone on this Mac's clipboard" off (Settings model), a phone text.
        // Expected: pasteboard keeps "before", nothing taken; setting back on → the text lands.
        put("before")
        await env.settings.update { $0.desktopClipToClipboard = false }
        let saved = await mac.settings()
        XCTAssertFalse(saved.desktopClipToClipboard)
        mac.phoneClipAnswer = phoneClip("p1", .text, "later")
        await historyChanged()
        XCTAssertEqual(pb.string(forType: .string), "before")
        XCTAssertEqual(mac.takenPhoneClips, [])
        await env.settings.update { $0.desktopClipToClipboard = true }
        await historyChanged()
        XCTAssertEqual(pb.string(forType: .string), "later")
    }

    func test_monitor_start_counts_as_a_change_so_older_phone_copies_never_land() async {
        // Case: the clipboard monitor starts now (what is on the clipboard was copied before);
        // a phone text copied 5 s before that arrives.
        // Expected: the core is asked with the start time (≥ the copy time) and the pasteboard keeps "before".
        put("before")
        env.clipboard.assumeConsent = true
        env.clipboard.interval = 0.03
        env.clipboard.start()
        let started = env.clipboard.lastForeignChangeMs
        XCTAssertGreaterThan(started, 0)
        mac.phoneClipAnswer = phoneClip("p1", .text, "older phone copy", ago: 5)
        await historyChanged()
        XCTAssertEqual(mac.phoneClipAsks.last, started)
        XCTAssertEqual(pb.string(forType: .string), "before")
    }

    func test_a_copy_here_after_the_phone_copy_wins_even_before_the_monitor_polls() async {
        // Case: monitor running with a slow timer (10 s); a phone text copied now; then, before the
        // timer fires, the user copies "typed here" (after the phone copy) and History changes.
        // Expected: checkNow() sees the change, so the core gets a later localChangeMs and the
        // pasteboard keeps "typed here".
        env.clipboard.assumeConsent = true
        env.clipboard.interval = 10
        env.clipboard.start()
        try? await Task.sleep(for: .milliseconds(30))
        mac.phoneClipAnswer = phoneClip("p1", .text, "phone text", ago: 0)
        try? await Task.sleep(for: .milliseconds(30))
        put("typed here")
        await historyChanged()
        XCTAssertEqual(pb.string(forType: .string), "typed here")
        XCTAssertEqual(mac.takenPhoneClips, [])
        let copiedMs = Int64(mac.phoneClipAnswer!.copiedAt.timeIntervalSince1970 * 1000)
        XCTAssertGreaterThanOrEqual(mac.phoneClipAsks.last ?? 0, copiedMs)
    }

    func test_a_phone_copy_after_the_last_change_here_lands_and_is_not_recaptured() async {
        // Case: monitor running (fast); then a phone text copied after the start arrives.
        // Expected: it lands; the monitor records nothing for it (own write → History gets no
        // new copy, so nothing goes back to the phone); its last foreign change stays the start.
        var recorded: [NewClip] = []
        let monitor = ClipboardMonitor(pasteboard: pb, settings: { CoreSettings() }, record: { recorded.append($0) })
        monitor.assumeConsent = true
        monitor.interval = 0.03
        monitor.start()
        defer { monitor.stop() }
        env.clipboard.assumeConsent = true
        env.clipboard.interval = 0.03
        env.clipboard.start()
        let started = env.clipboard.lastForeignChangeMs
        try? await Task.sleep(for: .milliseconds(20))
        mac.phoneClipAnswer = phoneClip("p1", .text, "fresh phone text", ago: 0)
        await historyChanged()
        XCTAssertEqual(pb.string(forType: .string), "fresh phone text")
        await settle(200)
        XCTAssertTrue(recorded.isEmpty, "\(recorded.count) recorded")
        XCTAssertEqual(env.clipboard.lastForeignChangeMs, started)
    }

    func test_the_monitor_tracks_foreign_changes_only() async {
        // Case: a monitor on its own pasteboard: before start, at start, after FaveShare's own
        // write, after another app's copy.
        // Expected: 0; the start time; unchanged; later than the start.
        let p = privatePasteboard()
        defer { p.releaseGlobally() }
        let m = ClipboardMonitor(pasteboard: p, settings: { CoreSettings() }, record: { _ in })
        m.assumeConsent = true
        m.interval = 10
        XCTAssertEqual(m.lastForeignChangeMs, 0)
        m.checkNow()   // before start: does nothing
        XCTAssertEqual(m.lastForeignChangeMs, 0)
        m.start()
        defer { m.stop() }
        let start = m.lastForeignChangeMs
        XCTAssertGreaterThan(start, 0)
        try? await Task.sleep(for: .milliseconds(5))
        PasteboardWriter.write([.text("ours")], to: p)
        m.checkNow()
        XCTAssertEqual(m.lastForeignChangeMs, start)
        try? await Task.sleep(for: .milliseconds(5))
        p.clearContents(); p.setString("theirs", forType: .string)
        m.checkNow()
        XCTAssertGreaterThan(m.lastForeignChangeMs, start)
    }

    func test_send_to_still_lands_with_the_feature_on() async throws {
        // Case: a text sent from the phone ("Send to …") while no phone copy is pending.
        // Expected: Send to puts it on the clipboard as before (the History change it causes
        // asks for a phone copy and gets none).
        let phone = MockCore(deviceName: "iPhone 17", kind: .iphone, seed: false)
        MockCore.link(phone, mac)
        let out = try await phone.sendItems(to: mac.deviceId, items: [SendItem(kind: .text, text: "sent note")], progress: nil)
        XCTAssertEqual(out, .sent(stored: 1, failed: 0))
        await waitUntil("sent") { self.pb.string(forType: .string) == "sent note" }
        await settle(200)
        XCTAssertEqual(pb.string(forType: .string), "sent note")
        XCTAssertGreaterThan(mac.phoneClipAsks.count, 0)
        XCTAssertEqual(mac.takenPhoneClips, [])
    }
}
