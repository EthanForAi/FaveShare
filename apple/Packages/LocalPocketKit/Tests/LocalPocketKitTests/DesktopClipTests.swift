import XCTest
@testable import LocalPocketKit

/// Computer clip → phone clipboard: the Kit model, the setting and `MockCore`'s test-controlled answer.
final class DesktopClipTests: XCTestCase {
    private func clip(_ id: String = "c1", kind: FavoriteKind = .text, text: String = "hi") -> HistoryClip {
        HistoryClip(id: id, kind: kind, text: text, sourceApp: nil, copiedAt: Date(timeIntervalSince1970: 1_000), byteSize: 2, storedAs: "",
                    pinned: false, sourceMissing: false, favorited: false, fromDevice: "Studio Mac")
    }

    // Case: a new Settings and a new MockCore. Expected: desktopClipToClipboard on; off is kept.
    func testSettingDefaultsOnAndRoundTrips() async throws {
        XCTAssertTrue(Settings().desktopClipToClipboard)
        let core = MockCore(deviceName: "iPhone", kind: .iphone)
        let s0 = await core.settings()
        XCTAssertTrue(s0.desktopClipToClipboard)
        var s = s0; s.desktopClipToClipboard = false
        try await core.updateSettings(s)
        let s1 = await core.settings()
        XCTAssertFalse(s1.desktopClipToClipboard)
        // Expected: the log diff names the field, never a value other than the bool.
        XCTAssertEqual(Settings.logDiff(s0, s1), "desktopClipToClipboard: true → false")
    }

    // Case: nothing set. Expected: nil, and the ask is counted.
    func testNoAnswerIsNil() async {
        let core = MockCore(deviceName: "iPhone", kind: .iphone)
        let d = await core.desktopClipForClipboard()
        XCTAssertNil(d)
        XCTAssertEqual(core.desktopClipAsks, 1)
    }

    // Case: each action set as the answer. Expected: returned exactly (clip and action).
    func testAnswersEachAction() async {
        let core = MockCore(deviceName: "iPhone", kind: .iphone)
        for a: DesktopClipAction in [.text, .ready(URL(fileURLWithPath: "/tmp/a.png")), .downloading, .tooBig] {
            core.desktopClipAnswer = DesktopClip(clip: clip(), action: a)
            let d = await core.desktopClipForClipboard()
            XCTAssertEqual(d, DesktopClip(clip: clip(), action: a))
        }
    }

    // Case: marked applied. Expected: nil for that id from then on; the id is recorded once;
    // a different clip is offered again.
    func testAppliedIsNeverOfferedAgain() async {
        let core = MockCore(deviceName: "iPhone", kind: .iphone)
        core.desktopClipAnswer = DesktopClip(clip: clip("a"), action: .text)
        await core.markDesktopClipApplied(id: "a")
        let d = await core.desktopClipForClipboard()
        XCTAssertNil(d)
        XCTAssertEqual(core.appliedDesktopClips, ["a"])
        core.desktopClipAnswer = DesktopClip(clip: clip("b"), action: .text)
        let d2 = await core.desktopClipForClipboard()
        XCTAssertEqual(d2?.clip.id, "b")
    }

    // Case: each of the three settings off (clipboard sharing, History, the new one).
    // Expected: nil, like the core.
    func testSettingsOffAnswerNil() async throws {
        for off in 0..<3 {
            let core = MockCore(deviceName: "iPhone", kind: .iphone)
            core.desktopClipAnswer = DesktopClip(clip: clip(), action: .text)
            var s = await core.settings()
            switch off {
            case 0: s.clipboardSync = false
            case 1: s.historyEnabled = false
            default: s.desktopClipToClipboard = false
            }
            try await core.updateSettings(s)
            let d = await core.desktopClipForClipboard()
            XCTAssertNil(d, "setting \(off)")
        }
    }
}
