import XCTest
@testable import LocalPocketKit

/// MockCore's clipboard history (never synced) and the files-on-this-device calls.
///
/// Seeded Mac history, newest first: link "https://docs.northwind.example/onboarding" · text "Thanks for
/// reaching out! …" · image "Screenshot 10.42.png" · video "Showroom walkthrough.mov" · code "npm run build" ·
/// file "Meeting notes.pdf" (source missing). A seeded iPhone has one text clip.
final class MockCoreHistoryTests: XCTestCase {
    private var tmp: URL!

    override func setUpWithError() throws { tmp = try makeTempDir("lp-mock-hist") }
    override func tearDown() { try? FileManager.default.removeItem(at: tmp) }

    private func mac() -> MockCore { MockCore(deviceName: "MacBook", kind: .mac) }
    private func empty() -> MockCore { MockCore(deviceName: "MacBook", kind: .mac, seed: false) }
    private func text(_ s: String, app: String? = nil) -> NewClip { NewClip(content: .text(s), sourceApp: app) }

    // MARK: Listing and search

    func testSeededHistoryOnTheMac() async throws {
        // Case: list the seeded Mac history.
        // Expected: 6 clips, newest first, with these kinds, texts, sizes and "stored as" lines; only
        // the last one has a missing source; none is pinned, favorited or name-only.
        let clips = try await mac().history(search: "")
        XCTAssertEqual(clips.map(\.kind), [.link, .text, .image, .video, .code, .file])
        XCTAssertEqual(clips.map(\.text), ["https://docs.northwind.example/onboarding",
                                           "Thanks for reaching out! Our team will get back to you within one business day.",
                                           "Screenshot 10.42.png", "Showroom walkthrough.mov", "npm run build", "Meeting notes.pdf"])
        XCTAssertEqual(clips.map(\.sourceApp), ["Safari", "Mail", "Screenshot", "Finder", "Terminal", "Finder"])
        XCTAssertEqual(clips.map(\.byteSize), [41, 79, 1_200_000, 1_300_000_000, 13, nil])
        XCTAssertEqual(clips.map(\.storedAs), ["Text · 41 bytes", "Text · 79 characters",
                                               "Temporary copy · \(sizeText(1_200_000)) · cleared after 7 days",
                                               "Reference only · 0 bytes copied", "Text · 13 characters", "Reference — source missing"])
        XCTAssertEqual(clips.map(\.sourceMissing), [false, false, false, false, false, true])
        XCTAssertTrue(clips.allSatisfy { !$0.pinned && !$0.favorited && !$0.nameOnly })
        XCTAssertEqual(clips.map(\.copiedAt), clips.map(\.copiedAt).sorted(by: >), "newest first")
        XCTAssertEqual(Set(clips.map(\.id)).count, 6)
    }

    func testSeededHistoryOnThePhone() async throws {
        // Case: list the seeded iPhone history.
        // Expected: one text clip of 31 characters with no source app.
        let clips = try await MockCore(deviceName: "iPhone", kind: .iphone).history(search: "")
        XCTAssertEqual(clips.count, 1)
        XCTAssertEqual(clips.first?.text, "Can you send me the price list?")
        XCTAssertEqual(clips.first?.kind, .text)
        XCTAssertNil(clips.first?.sourceApp)
        XCTAssertEqual(clips.first?.storedAs, "Text · 31 characters")
    }

    func testHistorySearch() async throws {
        // Case: searches on the seeded Mac history: lower case, upper case, padded, a file name, no match, empty.
        // Expected: per row (query → matching texts in order): substring match ignoring case and
        // surrounding whitespace; an empty or blank search lists all 6.
        let core = mac()
        let table: [(String, [String])] = [
            ("npm", ["npm run build"]), ("NPM", ["npm run build"]), ("  npm  ", ["npm run build"]),
            ("northwind", ["https://docs.northwind.example/onboarding"]),
            (".mov", ["Showroom walkthrough.mov"]),
            ("o", ["https://docs.northwind.example/onboarding", "Thanks for reaching out! Our team will get back to you within one business day.",
                   "Screenshot 10.42.png", "Showroom walkthrough.mov", "Meeting notes.pdf"]),
            ("zzz", []),
        ]
        for (query, expected) in table {
            let got = try await core.history(search: query).map(\.text)
            XCTAssertEqual(got, expected, "\"\(query)\"")
        }
        for blank in ["", "   "] {
            let all = try await core.history(search: blank)
            XCTAssertEqual(all.count, 6, "\"\(blank)\"")
        }
    }

    func testHistorySearchWithCJKAndEmoji() async throws {
        // Case: clips with Chinese text and an emoji; search for a Chinese word, one character and the emoji.
        // Expected: each search finds exactly the clip that contains it.
        let core = empty()
        _ = try await core.recordClip(text("明天下午三点开会"))
        _ = try await core.recordClip(text("Lunch 🍜 at noon"))
        let word = try await core.history(search: "开会").map(\.text)
        XCTAssertEqual(word, ["明天下午三点开会"])
        let one = try await core.history(search: "点").map(\.text)
        XCTAssertEqual(one, ["明天下午三点开会"])
        let emoji = try await core.history(search: "🍜").map(\.text)
        XCTAssertEqual(emoji, ["Lunch 🍜 at noon"])
    }

    // MARK: recordClip

    func testRecordTextLinkAndCode() async throws {
        // Case: record a text, a link and a code clip (the text has CJK and emoji: 7 characters, 14 bytes).
        // Expected: each returns a new id and is listed first; text and code say "Text · N characters"
        // (characters as the user sees them), a link says "Text · N bytes"; byteSize is the UTF-8 size.
        let core = empty()
        let t = try await core.recordClip(NewClip(content: .text("课程 🎉 ok"), sourceApp: "Notes"))
        let l = try await core.recordClip(NewClip(content: .link("https://example.com/é"), sourceApp: "Safari"))
        let c = try await core.recordClip(NewClip(content: .code("let x = 1"), sourceApp: nil))
        let clips = try await core.history(search: "")
        XCTAssertEqual(clips.map(\.id), [c, l, t].compactMap { $0 })
        XCTAssertEqual(clips.map(\.kind), [.code, .link, .text])
        XCTAssertEqual(clips.map(\.text), ["let x = 1", "https://example.com/é", "课程 🎉 ok"])
        XCTAssertEqual(clips.map(\.storedAs), ["Text · 9 characters", "Text · 22 bytes", "Text · 7 characters"])
        XCTAssertEqual(clips.map(\.byteSize), [9, 22, 14])
        XCTAssertEqual(clips.map(\.sourceApp), [nil, "Safari", "Notes"])
        XCTAssertTrue(clips.allSatisfy { !$0.pinned && !$0.sourceMissing && !$0.favorited && !$0.nameOnly })
    }

    func testRecordImageData() async throws {
        // Case: record 2,048 bytes of screenshot data.
        // Expected: an image clip named "Image" with the byte size, stored as a temporary copy of that size.
        let core = empty()
        let id = try await core.recordClip(NewClip(content: .imageData(Data(repeating: 1, count: 2048), mime: "image/png"), sourceApp: "Screenshot"))
        let clipFound = try await core.history(search: "").first
        let clip = try XCTUnwrap(clipFound)
        XCTAssertEqual(clip.id, id)
        XCTAssertEqual(clip.kind, .image)
        XCTAssertEqual(clip.text, "Image")
        XCTAssertEqual(clip.byteSize, 2048)
        XCTAssertEqual(clip.storedAs, "Temporary copy · \(sizeText(2048)) · cleared after 7 days")
        XCTAssertEqual(clip.sourceApp, "Screenshot")
    }

    func testRecordFileReferences() async throws {
        // Case: copy three files in Finder: an existing 1,500-byte movie, a file that no longer exists,
        // and a PDF recorded by name only (Mac App Store build, TC44).
        // Expected: the kind follows the extension and the text is the file name; an existing file has
        // its size and "Reference only · 0 bytes copied" (TC01: nothing is copied); a missing one has
        // no size; name-only says "File name only · drag it in to save" and is flagged nameOnly.
        let core = empty()
        let movie = try makeFile(in: tmp, named: "Walkthrough.mov", bytes: 1500)
        _ = try await core.recordClip(NewClip(content: .file(url: movie, bookmark: nil, nameOnly: false), sourceApp: "Finder"))
        _ = try await core.recordClip(NewClip(content: .file(url: tmp.appendingPathComponent("gone.png"), bookmark: nil, nameOnly: false), sourceApp: "Finder"))
        let pdf = try makeFile(in: tmp, named: "Notes.pdf", bytes: 10)
        _ = try await core.recordClip(NewClip(content: .file(url: pdf, bookmark: Data([1, 2]), nameOnly: true), sourceApp: "Finder"))
        let clips = try await core.history(search: "")
        XCTAssertEqual(clips.map(\.text), ["Notes.pdf", "gone.png", "Walkthrough.mov"])
        XCTAssertEqual(clips.map(\.kind), [.file, .image, .video])
        XCTAssertEqual(clips.map(\.byteSize), [10, nil, 1500])
        XCTAssertEqual(clips.map(\.storedAs), ["File name only · drag it in to save", "Reference only · 0 bytes copied", "Reference only · 0 bytes copied"])
        XCTAssertEqual(clips.map(\.nameOnly), [true, false, false])
    }

    func testRepeatOfTheLatestClipOnlyRefreshesItsTime() async throws {
        // Case: copy "hello", then copy "hello" again.
        // Expected: the first call returns an id, the second returns nil; one clip remains and its
        // copy time is not earlier than before.
        let core = empty()
        let first = try await core.recordClip(text("hello"))
        XCTAssertNotNil(first)
        let before = try await core.history(search: "").first?.copiedAt
        let second = try await core.recordClip(text("hello"))
        XCTAssertNil(second)
        let clips = try await core.history(search: "")
        XCTAssertEqual(clips.map(\.id), [first].compactMap { $0 })
        XCTAssertGreaterThanOrEqual(try XCTUnwrap(clips.first?.copiedAt), try XCTUnwrap(before))
    }

    func testOnlyTheLatestClipCountsAsARepeat() async throws {
        // Case: copy A, then B, then A again.
        // Expected: three clips (A is not the latest when it is copied again), newest first: A, B, A.
        let core = empty()
        _ = try await core.recordClip(text("A"))
        _ = try await core.recordClip(text("B"))
        let third = try await core.recordClip(text("A"))
        XCTAssertNotNil(third)
        let texts = try await core.history(search: "").map(\.text)
        XCTAssertEqual(texts, ["A", "B", "A"])
    }

    func testSameWordsAsADifferentKindAreANewClip() async throws {
        // Case: copy "https://example.com" as text, then the same string as a link, then as code.
        // Expected: three clips: the kind is part of what makes a repeat (as in the real core).
        let core = empty()
        let a = try await core.recordClip(NewClip(content: .text("https://example.com"), sourceApp: nil))
        let b = try await core.recordClip(NewClip(content: .link("https://example.com"), sourceApp: nil))
        let c = try await core.recordClip(NewClip(content: .code("https://example.com"), sourceApp: nil))
        XCTAssertNotNil(a); XCTAssertNotNil(b); XCTAssertNotNil(c)
        let kinds = try await core.history(search: "").map(\.kind)
        XCTAssertEqual(kinds, [.code, .link, .text])
    }

    func testTwoDifferentScreenshotsAreTwoClips() async throws {
        // Case: take a 1,000-byte screenshot, then a 3,000-byte one, then the 3,000-byte one again.
        // Expected: two image clips (3,000 then 1,000 bytes); only the third call is a repeat (nil).
        let core = empty()
        let small = try await core.recordClip(NewClip(content: .imageData(Data(repeating: 1, count: 1000), mime: "image/png"), sourceApp: nil))
        let large = try await core.recordClip(NewClip(content: .imageData(Data(repeating: 2, count: 3000), mime: "image/png"), sourceApp: nil))
        let again = try await core.recordClip(NewClip(content: .imageData(Data(repeating: 2, count: 3000), mime: "image/png"), sourceApp: nil))
        XCTAssertNotNil(small)
        XCTAssertNotNil(large)
        XCTAssertNil(again)
        let sizes = try await core.history(search: "").map(\.byteSize)
        XCTAssertEqual(sizes, [3000, 1000])
    }

    func testNothingIsRecordedWhileHistoryIsOff() async throws {
        // Case: turn history off in Settings, copy something; turn it on again and copy.
        // Expected: off → nil, nothing recorded, no historyChanged event; on → recorded.
        let core = empty()
        var s = await core.settings()
        s.historyEnabled = false
        try await core.updateSettings(s)
        let log = EventLog(core)
        let off = try await core.recordClip(text("secret"))
        XCTAssertNil(off)
        var count = try await core.history(search: "").count
        XCTAssertEqual(count, 0)
        s.historyEnabled = true
        try await core.updateSettings(s)
        let on = try await core.recordClip(text("visible"))
        XCTAssertNotNil(on)
        count = try await core.history(search: "").count
        XCTAssertEqual(count, 1)
        let events = await log.settled(atLeast: 2)
        XCTAssertEqual(events, [.syncStatusChanged, .historyChanged], "settings change, then the one recorded clip")
    }

    // MARK: Pin / remove / clear

    func testPinnedClipsAreListedFirst() async throws {
        // Case: pin the oldest seeded clip ("Meeting notes.pdf") and the code clip; then unpin both.
        // Expected: pinned clips first (newest of them first), then the rest newest first; after
        // unpinning the original order is back.
        let core = mac()
        let original = try await core.history(search: "")
        try await core.setClipPinned(id: original[5].id, pinned: true)
        try await core.setClipPinned(id: original[4].id, pinned: true)
        let pinned = try await core.history(search: "")
        XCTAssertEqual(pinned.map(\.text), ["npm run build", "Meeting notes.pdf", "https://docs.northwind.example/onboarding",
                                            "Thanks for reaching out! Our team will get back to you within one business day.",
                                            "Screenshot 10.42.png", "Showroom walkthrough.mov"])
        XCTAssertEqual(pinned.map(\.pinned), [true, true, false, false, false, false])
        try await core.setClipPinned(id: original[5].id, pinned: false)
        try await core.setClipPinned(id: original[4].id, pinned: false)
        let restored = try await core.history(search: "")
        XCTAssertEqual(restored.map(\.id), original.map(\.id))
    }

    func testPinningAnUnknownClipIsNotFound() async throws {
        // Case: pin a clip id that does not exist.
        // Expected: CoreError.notFound; nothing becomes pinned.
        let core = mac()
        await assertThrows(.notFound) { try await core.setClipPinned(id: "no-such-clip", pinned: true) }
        let pinned = try await core.history(search: "").filter(\.pinned)
        XCTAssertEqual(pinned.count, 0)
    }

    func testRemoveClips() async throws {
        // Case: remove two clips together with an unknown id; then remove nothing.
        // Expected: exactly those two are gone, the unknown id is skipped without an error, 4 remain in order.
        let core = mac()
        let original = try await core.history(search: "")
        try await core.removeClips(ids: [original[0].id, "no-such-clip", original[3].id])
        try await core.removeClips(ids: [])
        let left = try await core.history(search: "").map(\.id)
        XCTAssertEqual(left, [original[1].id, original[2].id, original[4].id, original[5].id])
    }

    func testClearHistoryKeepsPinnedClips() async throws {
        // Case: (TC04) pin one clip, clear the history; the library has 8 favorites.
        // Expected: only the pinned clip is left; the 8 favorites are untouched; clearing again changes nothing.
        let core = mac()
        let original = try await core.history(search: "")
        try await core.setClipPinned(id: original[2].id, pinned: true)
        try await core.clearHistory()
        try await core.clearHistory()
        let left = try await core.history(search: "")
        XCTAssertEqual(left.map(\.id), [original[2].id])
        let favorites = try await core.favorites(FavoriteQuery()).count
        XCTAssertEqual(favorites, 8)
    }

    func testClearHistoryWithNothingPinnedEmptiesIt() async throws {
        // Case: clear the seeded history with no pinned clips.
        // Expected: the history is empty and the sidebar count is 0.
        let core = mac()
        try await core.clearHistory()
        let counts = try await core.counts()
        XCTAssertEqual(counts.history, 0)
    }

    // MARK: Saving a clip as a favorite

    func testStarTextLinkAndCodeClips() async throws {
        // Case: save the seeded link, text and code clips as favorites.
        // Expected: each becomes a favorite of the same kind in Unsorted with the clip text as body and
        // the default title; the clip is marked favorited; no "already saved" hint.
        let core = mac()
        let clips = try await core.history(search: "")
        let table: [(Int, FavoriteKind, String)] = [
            (0, .link, "https://docs.northwind.example/onboardin…"),   // 41 characters: cut at 40
            (1, .text, "Thanks for reaching out! Our team will…"),
            (4, .code, "npm run build"),
        ]
        for (index, kind, title) in table {
            let r = try await core.favoriteFromHistory(clipId: clips[index].id)
            XCTAssertNil(r.alreadyIn, "\(kind)")
            let d = try await core.favorite(id: r.favoriteId)
            XCTAssertEqual(d.summary.kind, kind)
            XCTAssertEqual(d.summary.title, title)
            XCTAssertEqual(d.body, clips[index].text)
            XCTAssertNil(d.summary.collectionId)
        }
        let after = try await core.history(search: "")
        XCTAssertEqual(after.map(\.favorited), [true, true, false, false, true, false])
        let total = try await core.favorites(FavoriteQuery()).count
        XCTAssertEqual(total, 11)
    }

    func testStarAnImageClipMakesALocalFileFavorite() async throws {
        // Case: (TC03) save the seeded screenshot clip.
        // Expected: an image favorite named after the clip with its size, complete on this device, with a file URL.
        let core = mac()
        let clip = try await core.history(search: "")[2]
        let r = try await core.favoriteFromHistory(clipId: clip.id)
        let d = try await core.favorite(id: r.favoriteId)
        XCTAssertEqual(d.summary.kind, .image)
        XCTAssertEqual(d.summary.title, "Screenshot 10.42.png")
        XCTAssertEqual(d.summary.subtitle, "Image · \(sizeText(1_200_000))")
        XCTAssertEqual(d.summary.byteSize, 1_200_000)
        XCTAssertEqual(d.summary.localState, .local)
        XCTAssertEqual(d.filename, "Screenshot 10.42.png")
        XCTAssertEqual(d.fileURL?.lastPathComponent, "Screenshot 10.42.png")
    }

    func testStarAClipWithMissingSourceCreatesNothing() async throws {
        // Case: (TC05) save the seeded clip whose original file is gone.
        // Expected: CoreError.sourceMissing; no favorite is created and the clip is not marked favorited.
        let core = mac()
        let clip = try await core.history(search: "")[5]
        await assertThrows(.sourceMissing) { try await core.favoriteFromHistory(clipId: clip.id) }
        let total = try await core.favorites(FavoriteQuery()).count
        XCTAssertEqual(total, 8)
        let favorited = try await core.history(search: "")[5].favorited
        XCTAssertFalse(favorited)
    }

    func testStarANameOnlyClipCreatesNothing() async throws {
        // Case: (TC44) a file clip recorded by name only is saved from History.
        // Expected: CoreError.sourceMissing (there is nothing to copy; the user has to drag the file in);
        // no favorite is created.
        let core = empty()
        let pdf = try makeFile(in: tmp, named: "Contract.pdf", bytes: 10)
        let idFound = try await core.recordClip(NewClip(content: .file(url: pdf, bookmark: nil, nameOnly: true), sourceApp: "Finder"))
        let id = try XCTUnwrap(idFound)
        await assertThrows(.sourceMissing) { try await core.favoriteFromHistory(clipId: id) }
        let total = try await core.favorites(FavoriteQuery()).count
        XCTAssertEqual(total, 0)
    }

    func testStarAnUnknownClipIsNotFound() async {
        // Case: save a clip id that does not exist.
        // Expected: CoreError.notFound.
        let core = mac()
        await assertThrows(.notFound) { try await core.favoriteFromHistory(clipId: "no-such-clip") }
    }

    func testStarringTheSameShortTextTwiceHintsAtTheFirstCopy() async throws {
        // Case: save the code clip "npm run build" twice.
        // Expected: (MockCore's simplification, kept as is) a second favorite is made and the result
        // carries the hint "Unsorted", where the first copy is. The real core returns the first
        // favorite again instead; the apps do not call this twice for a favorited clip.
        let core = mac()
        let clip = try await core.history(search: "")[4]
        let first = try await core.favoriteFromHistory(clipId: clip.id)
        let second = try await core.favoriteFromHistory(clipId: clip.id)
        XCTAssertNil(first.alreadyIn)
        XCTAssertEqual(second.alreadyIn, "Unsorted")
        XCTAssertNotEqual(first.favoriteId, second.favoriteId)
    }

    // MARK: clipContent

    func testClipContentForEveryKindOfClip() async throws {
        // Case: ask for the content of each seeded clip, a name-only clip and an unknown id.
        // Expected: text for link / text / code; a file URL that exists for the image and the video;
        // unavailable for the missing-source and the name-only clip; notFound for an unknown id.
        let core = mac()
        let clips = try await core.history(search: "")
        let link = try await core.clipContent(id: clips[0].id)
        XCTAssertEqual(link, .text("https://docs.northwind.example/onboarding"))
        let text = try await core.clipContent(id: clips[1].id)
        XCTAssertEqual(text, .text("Thanks for reaching out! Our team will get back to you within one business day."))
        let code = try await core.clipContent(id: clips[4].id)
        XCTAssertEqual(code, .text("npm run build"))
        for index in [2, 3] {
            let content = try await core.clipContent(id: clips[index].id)
            guard case .file(let url) = content else { return XCTFail("clip \(index) should be a file, got \(content)") }
            XCTAssertEqual(url.lastPathComponent, clips[index].text)
            XCTAssertTrue(FileManager.default.fileExists(atPath: url.path))
        }
        let missing = try await core.clipContent(id: clips[5].id)
        XCTAssertEqual(missing, .unavailable)
        let pdf = try makeFile(in: tmp, named: "Only name.pdf", bytes: 4)
        let nameOnlyFound = try await core.recordClip(NewClip(content: .file(url: pdf, bookmark: nil, nameOnly: true), sourceApp: nil))
        let nameOnly = try XCTUnwrap(nameOnlyFound)
        let nameOnlyContent = try await core.clipContent(id: nameOnly)
        XCTAssertEqual(nameOnlyContent, .unavailable)
        await assertThrows(.notFound) { try await core.clipContent(id: "no-such-clip") }
    }

    // MARK: Files on this device

    func testEnsureLocalForItemsThatNeedNoDownload() async throws {
        // Case: ensureLocal for a text favorite, a local file and an unknown id, on Wi-Fi and off Wi-Fi.
        // Expected: text → .none and local file → .local in both network states (nothing has to
        // download, so the network does not matter); unknown id → notFound in both.
        let core = mac()
        for allowed in [true, false] {
            await core.setNetworkAllowed(allowed)
            let text = try await core.ensureLocal(favoriteId: seedId(1))
            XCTAssertEqual(text, AssetLocalState.none, "text, network \(allowed)")
            let file = try await core.ensureLocal(favoriteId: seedId(2))
            XCTAssertEqual(file, .local, "local file, network \(allowed)")
            await assertThrows(.notFound, "network \(allowed)") { try await core.ensureLocal(favoriteId: "no-such-id") }
        }
    }

    func testLargeSeededFileIsOnDemandOnThePhone() async throws {
        // Case: (TC39) the seeded 486 MB video on an iPhone and on an iPad; the 3.1 MB image on the iPhone.
        // Expected: the video is "remote" with no file URL and the line "Downloads when opened"; the
        // image is local; on the Mac the same video is local.
        for kind in [DeviceKind.iphone, .ipad] {
            let phone = MockCore(deviceName: "Phone", kind: kind)
            let d = try await phone.favorite(id: seedId(3))
            XCTAssertEqual(d.summary.localState, .remote, "\(kind)")
            XCTAssertNil(d.fileURL, "\(kind)")
            XCTAssertEqual(d.deliveries.first?.code, .downloadsWhenOpened, "\(kind)")
            XCTAssertEqual(d.deliveries.first?.status, "Downloads when opened", "\(kind)")
            let url = try await phone.fileURL(favoriteId: seedId(3))
            XCTAssertNil(url, "\(kind)")
            let image = try await phone.favorite(id: seedId(4)).summary.localState
            XCTAssertEqual(image, .local, "\(kind)")
        }
        let onMac = try await mac().favorite(id: seedId(3)).summary.localState
        XCTAssertEqual(onMac, .local)
    }

    func testDownloadOnDemandReportsProgressAndFinishes() async throws {
        // Case: (TC39) on the iPhone, ask for the remote 486,000,000-byte video twice in a row.
        // Expected: both calls answer .downloading and only one download runs: libraryChanged, ten
        // progress events (48,600,000 … 486,000,000 of 486,000,000), transferFinished(ok), libraryChanged;
        // afterwards the file is local and has a URL.
        let phone = MockCore(deviceName: "iPhone", kind: .iphone)
        let log = EventLog(phone)
        let first = try await phone.ensureLocal(favoriteId: seedId(3))
        XCTAssertEqual(first, .downloading)
        let during = try await phone.favorite(id: seedId(3)).summary.localState
        XCTAssertEqual(during, .downloading)
        let second = try await phone.ensureLocal(favoriteId: seedId(3))
        XCTAssertEqual(second, .downloading)
        let events = await log.settled(atLeast: 13, timeout: 10)
        var expected: [CoreEvent] = [.libraryChanged]
        for step in 1...10 { expected.append(.transferProgress(favoriteId: seedId(3), done: Int64(48_600_000 * step), total: 486_000_000)) }
        expected += [.transferFinished(favoriteId: seedId(3), ok: true), .libraryChanged]
        XCTAssertEqual(events, expected)
        let after = try await phone.favorite(id: seedId(3))
        XCTAssertEqual(after.summary.localState, .local)
        XCTAssertEqual(after.fileURL?.lastPathComponent, "Product demo.mp4")
        let again = try await phone.ensureLocal(favoriteId: seedId(3))
        XCTAssertEqual(again, .local)
    }

    func testDownloadWaitsForWiFi() async throws {
        // Case: (TC40) the iPhone is off Wi-Fi and the remote video is requested.
        // Expected: CoreError.networkNotAllowed; the video stays remote; nothing starts downloading.
        let phone = MockCore(deviceName: "iPhone", kind: .iphone)
        await phone.setNetworkAllowed(false)
        await assertThrows(.networkNotAllowed) { try await phone.ensureLocal(favoriteId: seedId(3)) }
        let state = try await phone.favorite(id: seedId(3)).summary.localState
        XCTAssertEqual(state, .remote)
    }

    func testFileURLOnlyForCompleteFiles() async throws {
        // Case: fileURL for a local file, a text favorite and an unknown id.
        // Expected: a URL named after the file whose placeholder content mentions the title; nil for text; nil for unknown.
        let core = mac()
        let urlFound = try await core.fileURL(favoriteId: seedId(4))
        let url = try XCTUnwrap(urlFound)
        XCTAssertEqual(url.lastPathComponent, "Winter promo banner.png")
        XCTAssertEqual(try String(contentsOf: url, encoding: .utf8), "FaveShare sample file: Winter promo banner.png")
        let text = try await core.fileURL(favoriteId: seedId(1))
        XCTAssertNil(text)
        let unknown = try await core.fileURL(favoriteId: "no-such-id")
        XCTAssertNil(unknown)
    }

    func testKeepOffline() async throws {
        // Case: turn "Keep offline" on and off for a local file; turn it on for the remote video on an iPhone.
        // Expected: the flag follows; for the remote video turning it on also starts the download (state downloading).
        let core = mac()
        try await core.setKeepOffline(favoriteId: seedId(2), keep: true)
        var keep = try await core.favorite(id: seedId(2)).keepOffline
        XCTAssertTrue(keep)
        try await core.setKeepOffline(favoriteId: seedId(2), keep: false)
        keep = try await core.favorite(id: seedId(2)).keepOffline
        XCTAssertFalse(keep)

        let phone = MockCore(deviceName: "iPhone", kind: .iphone)
        try await phone.setKeepOffline(favoriteId: seedId(3), keep: true)
        let d = try await phone.favorite(id: seedId(3))
        XCTAssertTrue(d.keepOffline)
        XCTAssertEqual(d.summary.localState, .downloading)
    }

    func testKeepOfflineOffWiFiStillWorksForLocalFiles() async throws {
        // Case: off Wi-Fi, turn "Keep offline" on for a file that is already on this device.
        // Expected: no error (nothing needs to download) and the flag is set.
        let core = mac()
        await core.setNetworkAllowed(false)
        try await core.setKeepOffline(favoriteId: seedId(2), keep: true)
        let keep = try await core.favorite(id: seedId(2)).keepOffline
        XCTAssertTrue(keep)
    }

    func testStorageReport() async throws {
        // Case: the storage report of the seeded Mac and iPhone, and after changing the cache limit to 200 MB.
        // Expected: favorites = bytes of the files that are on the device (Mac: 2.4 + 486 + 3.1 MB;
        // iPhone without the remote video: 5.5 MB); history cache 212 MiB of the configured limit
        // (500 MiB, then 200 MiB); trash and partial 0; database 4 MiB.
        let mib: Int64 = 1_048_576
        let core = mac()
        var report = try await core.storageReport()
        XCTAssertEqual(report, StorageReport(favoritesBytes: 491_500_000, historyCacheBytes: 212 * mib, historyCacheLimitBytes: 500 * mib,
                                             trashBytes: 0, partialBytes: 0, databaseBytes: 4 * mib))
        var s = await core.settings()
        s.historyCacheLimitMB = 200
        try await core.updateSettings(s)
        report = try await core.storageReport()
        XCTAssertEqual(report.historyCacheLimitBytes, 200 * mib)
        let phoneReport = try await MockCore(deviceName: "iPhone", kind: .iphone).storageReport()
        XCTAssertEqual(phoneReport.favoritesBytes, 5_500_000)
    }
}
