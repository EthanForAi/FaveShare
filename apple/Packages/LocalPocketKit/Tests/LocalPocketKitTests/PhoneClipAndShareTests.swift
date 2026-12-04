import XCTest
@testable import LocalPocketKit

/// Phone copy → computer clipboard (`MockCore.takePhoneClipForClipboard`, test-controlled like
/// the core) and the History share plan (`ClipSharePlan`).
final class PhoneClipAndShareTests: XCTestCase {
    private func clip(_ id: String, kind: FavoriteKind = .text, text: String? = nil, at: TimeInterval = 1_000,
                      from: String? = "Wen's iPhone", received: ReceivedFile? = nil, missing: Bool = false,
                      nameOnly: Bool = false) -> HistoryClip {
        HistoryClip(id: id, kind: kind, text: text ?? "text \(id)", sourceApp: nil, copiedAt: Date(timeIntervalSince1970: at),
                    byteSize: 6, storedAs: "", pinned: false, sourceMissing: missing, favorited: false, nameOnly: nameOnly,
                    fromDevice: from, receivedFile: received)
    }

    private let away = ReceivedFile(requested: false, downloaded: false, expiresAt: Date(timeIntervalSince1970: 9_000))
    private let here = ReceivedFile(requested: true, downloaded: true, expiresAt: Date(timeIntervalSince1970: 9_000))

    // MARK: MockCore.takePhoneClipForClipboard

    // Case: no answer set. Expected: nil; the ask and its localChangeMs are recorded.
    func testNoAnswerIsNil() async {
        let core = MockCore(deviceName: "Mac", kind: .mac)
        let c = await core.takePhoneClipForClipboard(localChangeMs: 0)
        XCTAssertNil(c)
        XCTAssertEqual(core.phoneClipAsks, [0])
        XCTAssertEqual(core.takenPhoneClips, [])
    }

    // Case: an answer, taken twice. Expected: the clip once, then nil (taken = remembered).
    func testTakenOnce() async {
        let core = MockCore(deviceName: "Mac", kind: .mac)
        core.phoneClipAnswer = clip("a")
        let first = await core.takePhoneClipForClipboard(localChangeMs: 0)
        let second = await core.takePhoneClipForClipboard(localChangeMs: 0)
        XCTAssertEqual(first, clip("a"))
        XCTAssertNil(second)
        XCTAssertEqual(core.takenPhoneClips, ["a"])
        // Case: a newer clip is set. Expected: taken.
        core.phoneClipAnswer = clip("b", at: 2_000)
        let third = await core.takePhoneClipForClipboard(localChangeMs: 0)
        XCTAssertEqual(third?.id, "b")
    }

    // Case: a local clipboard change at, after and 1 ms before the copy time (1 000 s).
    // Expected: nil, nil, then the clip.
    func testLocalChangeAtOrAfterTheCopyWins() async {
        let core = MockCore(deviceName: "Mac", kind: .mac)
        core.phoneClipAnswer = clip("a", at: 1_000)
        let at = await core.takePhoneClipForClipboard(localChangeMs: 1_000_000)
        let after = await core.takePhoneClipForClipboard(localChangeMs: 1_000_001)
        let before = await core.takePhoneClipForClipboard(localChangeMs: 999_999)
        XCTAssertNil(at)
        XCTAssertNil(after)
        XCTAssertEqual(before?.id, "a")
    }

    // Case: each of the three settings off (clipboard sharing, History, "my other devices'
    // copies on this clipboard"). Expected: nil and nothing taken, like the core.
    func testSettingsOffAnswerNil() async throws {
        for off in 0..<3 {
            let core = MockCore(deviceName: "Mac", kind: .mac)
            core.phoneClipAnswer = clip("a")
            var s = await core.settings()
            switch off {
            case 0: s.clipboardSync = false
            case 1: s.historyEnabled = false
            default: s.desktopClipToClipboard = false
            }
            try await core.updateSettings(s)
            let c = await core.takePhoneClipForClipboard(localChangeMs: 0)
            XCTAssertNil(c, "setting \(off)")
            XCTAssertEqual(core.takenPhoneClips, [], "setting \(off)")
        }
    }

    // MARK: ClipSharePlan

    // Case: one text. Expected: that text, no link, no files, nothing skipped.
    func testOneText() {
        XCTAssertEqual(ClipSharePlan.make([clip("a", text: "door code 4471")]),
                       ClipSharePlan(text: "door code 4471"))
    }

    // Case: one link "https://example.com/menu" (with a trailing newline). Expected: the URL.
    func testOneLinkGoesAsURL() {
        let p = ClipSharePlan.make([clip("a", kind: .link, text: "https://example.com/menu\n")])
        XCTAssertEqual(p, ClipSharePlan(link: URL(string: "https://example.com/menu")!))
        XCTAssertFalse(p.isEmpty)
    }

    // Case: one "link" that isn't a URL ("not a url"). Expected: shared as text.
    func testLinkThatIsNotAURLGoesAsText() {
        XCTAssertEqual(ClipSharePlan.make([clip("a", kind: .link, text: "not a url")]),
                       ClipSharePlan(text: "not a url"))
    }

    // Case: one code clip. Expected: its text.
    func testCodeGoesAsText() {
        XCTAssertEqual(ClipSharePlan.make([clip("a", kind: .code, text: "git pull")]), ClipSharePlan(text: "git pull"))
    }

    // Case: text "one", link "https://a.b", code "x()" selected (list order).
    // Expected: one text "one\n\nhttps://a.b\n\nx()" (several links go as text, in order).
    func testSeveralTextsJoinWithABlankLine() {
        let p = ClipSharePlan.make([clip("1", text: "one"), clip("2", kind: .link, text: "https://a.b"), clip("3", kind: .code, text: "x()")])
        XCTAssertEqual(p, ClipSharePlan(text: "one\n\nhttps://a.b\n\nx()"))
    }

    // Case: an image copied here, a downloaded image from the Mac, a file still on the Mac,
    // a file whose original is gone, a name-only file, and a text.
    // Expected: text "t"; files [here, downloaded] in order; skipped [away, missing, nameOnly].
    func testFilesHereAreSharedOthersSkipped() {
        let clips = [
            clip("img", kind: .image, from: nil),
            clip("dl", kind: .image, received: here),
            clip("away", kind: .file, received: away),
            clip("gone", kind: .file, from: nil, missing: true),
            clip("name", kind: .file, from: nil, nameOnly: true),
            clip("t", text: "t"),
        ]
        XCTAssertEqual(ClipSharePlan.make(clips),
                       ClipSharePlan(text: "t", fileClipIds: ["img", "dl"], skipped: ["away", "gone", "name"]))
    }

    // Case: only a file still on another device. Expected: empty (nothing to share), skipped.
    func testOnlyAwayFileIsEmpty() {
        let p = ClipSharePlan.make([clip("away", kind: .video, received: away)])
        XCTAssertTrue(p.isEmpty)
        XCTAssertEqual(p.skipped, ["away"])
    }

    // Case: no clips. Expected: empty.
    func testNothingIsEmpty() {
        XCTAssertTrue(ClipSharePlan.make([]).isEmpty)
    }

    // Case: canShare per kind and state.
    // Expected: text/link/code yes; image/video/file here yes; away/missing/name-only no.
    func testCanSharePerKind() {
        for k in [FavoriteKind.text, .link, .code] { XCTAssertTrue(ClipSharePlan.canShare(clip("a", kind: k)), "\(k)") }
        for k in [FavoriteKind.image, .video, .file] {
            XCTAssertTrue(ClipSharePlan.canShare(clip("a", kind: k, from: nil)), "\(k) here")
            XCTAssertTrue(ClipSharePlan.canShare(clip("a", kind: k, received: here)), "\(k) downloaded")
            XCTAssertFalse(ClipSharePlan.canShare(clip("a", kind: k, received: away)), "\(k) away")
            XCTAssertFalse(ClipSharePlan.canShare(clip("a", kind: k, from: nil, missing: true)), "\(k) missing")
        }
    }
}
