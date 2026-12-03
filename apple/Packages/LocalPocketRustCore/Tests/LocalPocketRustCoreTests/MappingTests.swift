import XCTest
import LocalPocketKit
import LocalPocketCoreFFI
@testable import LocalPocketRustCore

/// `Map` (FFI records ↔ LocalPocketKit models) without a running core: every enum variant in both
/// directions, every optional present/absent, and the wording that mirrors MockCore.
final class MappingTests: XCTestCase {
    // MARK: Fixtures

    static func summary(id: String = "f1", kind: FfiFavoriteKind = .text, title: String = "T", excerpt: String? = nil,
                        filename: String? = nil, mime: String? = nil, info: String? = nil, collectionId: String? = nil,
                        pinned: Bool = false, byteSize: UInt64? = nil, thumbnailPath: String? = nil,
                        localState: FfiLocalState = .none, delivery: FfiDeliveryState = .onlyHere,
                        createdMs: Int64 = 1_000, updatedMs: Int64 = 2_000) -> FfiFavoriteSummary {
        FfiFavoriteSummary(id: id, kind: kind, title: title, excerpt: excerpt, filename: filename, mime: mime, info: info,
                           collectionId: collectionId, pinned: pinned, byteSize: byteSize, assetHash: nil,
                           hasThumbnail: thumbnailPath != nil, thumbnailPath: thumbnailPath, localState: localState,
                           delivery: delivery, hasConflict: false, originDeviceId: "d0", originIsThisDevice: true,
                           createdMs: createdMs, updatedMs: updatedMs)
    }

    static func side(_ name: String, _ ms: Int64, _ text: String) -> FfiConflictSide {
        FfiConflictSide(deviceId: "id-\(name)", deviceName: name, editedMs: ms, text: text, assetHash: nil)
    }

    static func member(this: Bool = false, online: Bool = true, removed: Bool = false, status: FfiDeviceStatus,
                       pending: UInt64 = 0, kind: FfiDeviceKind = .mac) -> FfiMember {
        FfiMember(deviceId: this ? "me" : "other", name: this ? "Mine" : "Theirs", kind: kind, isThisDevice: this, online: online,
                  removed: removed, status: status, lastSeenMs: 0, pendingChanges: pending, personId: "p", personName: nil)
    }

    static func clip(kind: FfiFavoriteKind = .text, text: String = "hello", storedAs: FfiStoredAs = .text(bytes: 5),
                     sourceMissing: Bool = false, favoritedAs: String? = nil, byteSize: UInt64? = 5, pinned: Bool = false,
                     sourceApp: String? = nil, mime: String? = nil, fromDeviceName: String? = nil,
                     receivedFile: FfiReceivedFile? = nil, sent: Bool = false, favoriteTeam: Bool = false) -> FfiHistoryClip {
        FfiHistoryClip(id: "c1", kind: kind, text: text, sourceApp: sourceApp, copiedMs: 1_500, byteSize: byteSize, storedAs: storedAs,
                       pinned: pinned, sourceMissing: sourceMissing, favoritedAs: favoritedAs, favoriteTeam: favoriteTeam, mime: mime,
                       fromDeviceName: fromDeviceName, receivedFile: receivedFile, sent: sent)
    }

    // MARK: Basics

    func testDateConvertsMillisecondsSince1970() {
        // Case: 0 ms, 1 500 ms, a negative value.
        // Expected: exact seconds since 1970 (ms / 1000).
        XCTAssertEqual(Map.date(0), Date(timeIntervalSince1970: 0))
        XCTAssertEqual(Map.date(1_500), Date(timeIntervalSince1970: 1.5))
        XCTAssertEqual(Map.date(-2_000), Date(timeIntervalSince1970: -2))
    }

    func testBytesUsesFileCountStyleAndClampsHugeValues() {
        // Case: 0, 300 000 and UInt64.max bytes.
        // Expected: ByteCountFormatter `.file` wording; UInt64.max is clamped to Int64.max, no trap.
        XCTAssertEqual(Map.bytes(0), ByteCountFormatter.string(fromByteCount: 0, countStyle: .file))
        XCTAssertEqual(Map.bytes(300_000), ByteCountFormatter.string(fromByteCount: 300_000, countStyle: .file))
        XCTAssertEqual(Map.bytes(UInt64.max), ByteCountFormatter.string(fromByteCount: Int64.max, countStyle: .file))
    }

    func testOneLineJoinsTrimmedNonEmptyLines() {
        // Case: table of inputs with blank lines, CRLF, indentation, CJK, emoji, only whitespace.
        // Expected: the per-row string.
        let rows: [(String, String, String)] = [
            ("plain", "abc", "abc"),
            ("two lines", "a\nb", "a b"),
            ("blank lines and indentation", "  a  \n\n\n   b\t", "a b"),
            ("CRLF", "one\r\ntwo", "one two"),
            ("empty", "", ""),
            ("only whitespace and newlines", " \n \n\t", ""),
            ("CJK and emoji", "你好\n世界 🎉", "你好 世界 🎉"),
            ("inner spaces kept", "a   b\nc", "a   b c"),
        ]
        for (label, input, expected) in rows { XCTAssertEqual(Map.oneLine(input), expected, label) }
    }

    func testFavoriteKindMapsBothWaysForEveryCase() {
        // Case: every FavoriteKind through ffiKind and back, every FfiFavoriteKind through kind.
        // Expected: identity round trip, each case to the same-named case.
        let pairs: [(FavoriteKind, FfiFavoriteKind)] = [(.text, .text), (.link, .link), (.image, .image), (.video, .video), (.file, .file), (.code, .code)]
        XCTAssertEqual(pairs.count, FavoriteKind.allCases.count)
        for (k, f) in pairs {
            XCTAssertEqual(Map.ffiKind(k), f, "\(k)")
            XCTAssertEqual(Map.kind(f), k, "\(k)")
        }
    }

    func testKindFilterMapsEveryCase() {
        // Case: every KindFilter.
        // Expected: the same-named FfiKindFilter.
        let pairs: [(KindFilter, FfiKindFilter)] = [(.all, .all), (.text, .text), (.links, .links), (.images, .images), (.files, .files)]
        XCTAssertEqual(pairs.count, KindFilter.allCases.count)
        for (k, f) in pairs { XCTAssertEqual(Map.kindFilter(k), f, "\(k)") }
    }

    func testDeviceKindMapsBothWaysForEveryCase() {
        // Case: every DeviceKind / FfiDeviceKind.
        // Expected: same-named case both ways.
        let pairs: [(DeviceKind, FfiDeviceKind)] = [(.mac, .mac), (.iphone, .iphone), (.ipad, .ipad), (.windows, .windows), (.android, .android), (.other, .other)]
        for (k, f) in pairs {
            XCTAssertEqual(Map.ffiDeviceKind(k), f, "\(k)")
            XCTAssertEqual(Map.deviceKind(f), k, "\(k)")
        }
    }

    func testLocalStateMapsEveryCaseIgnoringDownloadProgress() {
        // Case: every FfiLocalState, `.downloading` with 0 and with 123 bytes.
        // Expected: same-named AssetLocalState; the byte count is dropped.
        XCTAssertEqual(Map.localState(.none), AssetLocalState.none)
        XCTAssertEqual(Map.localState(.local), .local)
        XCTAssertEqual(Map.localState(.remote), .remote)
        XCTAssertEqual(Map.localState(.downloading(have: 0)), .downloading)
        XCTAssertEqual(Map.localState(.downloading(have: 123)), .downloading)
    }

    func testDeliveryStateMapsEveryCase() {
        // Case: every FfiDeliveryState.
        // Expected: same-named DeliveryState.
        let pairs: [(FfiDeliveryState, DeliveryState)] = [(.onlyHere, .onlyHere), (.synced, .synced), (.sending, .sending), (.waiting, .waiting), (.conflict, .conflict)]
        for (f, d) in pairs { XCTAssertEqual(Map.delivery(f), d, "\(f)") }
    }

    // MARK: Subtitles and summaries

    func testSubtitleOfTextualKindsIsTheOneLineExcerpt() {
        // Case: text, link and code with a multi-line excerpt, and with no excerpt.
        // Expected: the excerpt on one line; "" without an excerpt (never type or size words).
        for k in [FfiFavoriteKind.text, .link, .code] {
            XCTAssertEqual(Map.subtitle(Self.summary(kind: k, excerpt: "a\n b ", byteSize: 99)), "a b", "\(k)")
            XCTAssertEqual(Map.subtitle(Self.summary(kind: k, excerpt: nil)), "", "\(k) nil excerpt")
        }
    }

    func testSubtitleOfFilesCombinesTypeInfoAndSize() {
        // Case: table of file-like summaries with/without extension, info, size.
        // Expected: the per-row subtitle ("<TYPE> · <info> · <size>", missing parts skipped).
        let mb = Map.bytes(2_400_000)
        let rows: [(String, FfiFavoriteSummary, String)] = [
            ("pdf, info and size", Self.summary(kind: .file, filename: "Price list.pdf", info: "6 pages", byteSize: 2_400_000), "PDF · 6 pages · \(mb)"),
            ("pdf, size only", Self.summary(kind: .file, filename: "a.pdf", byteSize: 2_400_000), "PDF · \(mb)"),
            ("lowercase ext is uppercased", Self.summary(kind: .file, filename: "notes.Key"), "KEY"),
            ("no extension → File", Self.summary(kind: .file, filename: "Makefile", byteSize: 2_400_000), "File · \(mb)"),
            ("no filename → File", Self.summary(kind: .file, filename: nil), "File"),
            ("empty info skipped", Self.summary(kind: .file, filename: "a.zip", info: "", byteSize: 2_400_000), "ZIP · \(mb)"),
            ("image uses the word Image", Self.summary(kind: .image, filename: "Banner.png", info: "2400×1200", byteSize: 2_400_000), "Image · 2400×1200 · \(mb)"),
            ("video uses the word Video", Self.summary(kind: .video, filename: "demo.mov", info: "2:14"), "Video · 2:14"),
            ("zero bytes", Self.summary(kind: .file, filename: "empty.txt", byteSize: 0), "TXT · \(Map.bytes(0))"),
        ]
        for (label, s, expected) in rows { XCTAssertEqual(Map.subtitle(s), expected, label) }
    }

    func testSummaryCopiesEveryField() {
        // Case: a summary with every optional present (collection, size, thumbnail), pinned, synced, local.
        // Expected: every field carried over exactly, size as Int64, thumbnail as a file URL, updatedAt from ms.
        let s = Map.summary(Self.summary(id: "abc", kind: .image, title: "Banner", filename: "b.png", collectionId: "c9", pinned: true,
                                         byteSize: 42, thumbnailPath: "/tmp/thumb", localState: .local, delivery: .synced, updatedMs: 5_000))
        XCTAssertEqual(s, FavoriteSummary(id: "abc", kind: .image, title: "Banner", subtitle: "Image · \(Map.bytes(42))", collectionId: "c9",
                                          pinned: true, delivery: .synced, localState: .local, byteSize: 42,
                                          thumbnailURL: URL(fileURLWithPath: "/tmp/thumb"), updatedAt: Date(timeIntervalSince1970: 5)))
    }

    func testSummaryWithEveryOptionalAbsent() {
        // Case: no collection, size or thumbnail.
        // Expected: nil collectionId, byteSize and thumbnailURL.
        let s = Map.summary(Self.summary())
        XCTAssertNil(s.collectionId)
        XCTAssertNil(s.byteSize)
        XCTAssertNil(s.thumbnailURL)
        XCTAssertFalse(s.pinned)
    }

    func testSummaryClampsByteSizeAboveInt64Max() {
        // Case: byteSize = UInt64.max.
        // Expected: Int64.max (clamped, no trap).
        XCTAssertEqual(Map.summary(Self.summary(kind: .file, byteSize: UInt64.max)).byteSize, Int64.max)
    }

    // MARK: Delivery lines

    func testDeliveryLineForEveryStatusWithoutConflict() {
        // Case: every FfiDeviceStatus on another device, no conflict.
        // Expected: the per-row (code, wording, ok).
        let rows: [(FfiDeviceStatus, DeliveryCode, String, Bool)] = [
            (.savedHere, .savedHere, "Saved here", true),
            (.downloadsWhenOpened, .downloadsWhenOpened, "Downloads when opened", true),
            (.downloading(have: 50, total: 200), .downloading, "Downloading… 25%", false),
            (.upToDate, .upToDate, "Up to date", true),
            (.sending, .sending, "Sending…", false),
            (.waitingForNetwork, .waitingForWiFi, "Waiting for Wi-Fi", false),
            (.paused, .paused, "Sync paused", false),
            (.offline, .offline, "Offline · catches up when it is back", false),
            (.updateRequired, .updateRequired, "Needs a FaveShare update", false),
        ]
        for (status, code, text, ok) in rows {
            let (c, t, o) = Map.deliveryLine(status, isThisDevice: false, conflict: false)
            XCTAssertEqual(c, code, "\(status)")
            XCTAssertEqual(t, text, "\(status)")
            XCTAssertEqual(o, ok, "\(status)")
        }
    }

    func testDownloadingPercentBoundaries() {
        // Case: total 0, 0 of N, N of N, 1 of 3 (rounds down), have > total.
        // Expected: 0 %, 0 %, 100 %, 33 %, and a have>total of 2× shows 200 % (characterization:
        // the core never reports have > total).
        let rows: [(UInt64, UInt64, String)] = [(10, 0, "Downloading… 0%"), (0, 10, "Downloading… 0%"), (10, 10, "Downloading… 100%"),
                                                (1, 3, "Downloading… 33%"), (20, 10, "Downloading… 200%")]
        for (have, total, text) in rows {
            let (code, t, ok) = Map.deliveryLine(.downloading(have: have, total: total), isThisDevice: true, conflict: false)
            XCTAssertEqual(code, .downloading)
            XCTAssertEqual(t, text, "\(have)/\(total)")
            XCTAssertFalse(ok)
        }
    }

    func testConflictMakesOtherDevicesDifferentVersionButNotThisDevice() {
        // Case: a conflict; this device "savedHere", another device "upToDate".
        // Expected: this device stays (.savedHere, "Saved here", ok); the other is (.differentVersion, "Has a different version", not ok).
        let mine = Map.deliveryLine(.savedHere, isThisDevice: true, conflict: true)
        XCTAssertEqual(mine.0, .savedHere)
        XCTAssertEqual(mine.1, "Saved here")
        XCTAssertTrue(mine.2)
        for status in [FfiDeviceStatus.upToDate, .sending, .offline, .savedHere] {
            let other = Map.deliveryLine(status, isThisDevice: false, conflict: true)
            XCTAssertEqual(other.0, .differentVersion, "\(status)")
            XCTAssertEqual(other.1, "Has a different version", "\(status)")
            XCTAssertFalse(other.2, "\(status)")
        }
    }

    // MARK: Conflicts and details

    func testConflictPicksBodyThenTitleThenAssetThenUnknown() {
        // Case: lists of conflicts in different orders and with unknown field names.
        // Expected: the per-row field chosen; nil for no conflicts.
        func c(_ f: String) -> FfiConflict { FfiConflict(field: f, a: Self.side("A", 1_000, "a-\(f)"), b: Self.side("B", 2_000, "b-\(f)")) }
        XCTAssertNil(Map.conflict([]))
        let rows: [([String], String)] = [
            (["asset", "title", "body"], "body"),
            (["asset", "title"], "title"),
            (["asset"], "asset"),
            (["notes", "asset"], "asset"),
            (["zzz"], "zzz"),
            (["title", "body"], "body"),
        ]
        for (fields, expected) in rows {
            XCTAssertEqual(Map.conflict(fields.map(c))?.field, expected, "\(fields)")
        }
    }

    func testConflictSidesCarryNameTimeAndText() {
        // Case: one body conflict between "Studio Mac" (1 s) and "iPhone" (2.5 s).
        // Expected: ConflictInfo with exactly those names, dates and texts.
        let info = Map.conflict([FfiConflict(field: "body", a: Self.side("Studio Mac", 1_000, "one"), b: Self.side("iPhone", 2_500, "two"))])
        XCTAssertEqual(info, ConflictInfo(field: "body", a: ConflictVersion(deviceName: "Studio Mac", editedAt: Date(timeIntervalSince1970: 1), text: "one"),
                                          b: ConflictVersion(deviceName: "iPhone", editedAt: Date(timeIntervalSince1970: 2.5), text: "two")))
    }

    func testDetailCopiesEveryFieldAndBuildsLines() {
        // Case: a file detail with tags, notes, team, addedBy, two delivery lines and no conflict.
        // Expected: every field carried over; lines (savedHere, ok) and (sending, not ok); the given fileURL used.
        let s = Self.summary(id: "f9", kind: .file, title: "Doc", filename: "doc.pdf", mime: "application/pdf", info: "2 pages",
                             byteSize: 10, localState: .local, createdMs: 3_000)
        let d = FfiFavoriteDetail(summary: s, body: nil, notes: "n", tags: ["a", "b"], filePath: "/x/asset", keepOffline: true,
                                  originName: "Studio Mac", team: true, addedBy: "Lin", deletedMs: nil,
                                  deliveryLines: [FfiDeviceLine(deviceId: "me", name: "Studio Mac", kind: .mac, isThisDevice: true, status: .savedHere),
                                                  FfiDeviceLine(deviceId: "p", name: "iPhone", kind: .iphone, isThisDevice: false, status: .sending)],
                                  conflicts: [])
        let url = URL(fileURLWithPath: "/named/doc.pdf")
        let out = Map.detail(d, fileURL: url)
        XCTAssertEqual(out.summary, Map.summary(s))
        XCTAssertNil(out.body)
        XCTAssertEqual(out.notes, "n")
        XCTAssertEqual(out.tags, ["a", "b"])
        XCTAssertEqual(out.filename, "doc.pdf")
        XCTAssertEqual(out.mime, "application/pdf")
        XCTAssertEqual(out.info, "2 pages")
        XCTAssertEqual(out.fileURL, url)
        XCTAssertTrue(out.keepOffline)
        XCTAssertEqual(out.createdAt, Date(timeIntervalSince1970: 3))
        XCTAssertEqual(out.originDeviceName, "Studio Mac")
        XCTAssertTrue(out.team)
        XCTAssertEqual(out.addedBy, "Lin")
        XCTAssertNil(out.conflict)
        XCTAssertEqual(out.deliveries, [
            DeviceDelivery(deviceId: "me", deviceName: "Studio Mac", deviceKind: .mac, isThisDevice: true, status: "Saved here", ok: true, code: .savedHere),
            DeviceDelivery(deviceId: "p", deviceName: "iPhone", deviceKind: .iphone, isThisDevice: false, status: "Sending…", ok: false, code: .sending),
        ])
    }

    func testDetailWithConflictRewritesOtherLines() {
        // Case: a text detail with a title conflict; other device "upToDate"; no file, no addedBy.
        // Expected: conflict field "title"; other line .differentVersion; fileURL/addedBy nil; team false.
        let d = FfiFavoriteDetail(summary: Self.summary(), body: "b", notes: "", tags: [], filePath: nil, keepOffline: false,
                                  originName: "A", team: false, addedBy: nil, deletedMs: 9,
                                  deliveryLines: [FfiDeviceLine(deviceId: "me", name: "A", kind: .mac, isThisDevice: true, status: .savedHere),
                                                  FfiDeviceLine(deviceId: "o", name: "B", kind: .mac, isThisDevice: false, status: .upToDate)],
                                  conflicts: [FfiConflict(field: "title", a: Self.side("A", 1, "x"), b: Self.side("B", 2, "y"))])
        let out = Map.detail(d, fileURL: nil)
        XCTAssertEqual(out.body, "b")
        XCTAssertEqual(out.conflict?.field, "title")
        XCTAssertEqual(out.deliveries.map(\.code), [.savedHere, .differentVersion])
        XCTAssertEqual(out.deliveries.map(\.ok), [true, false])
        XCTAssertNil(out.fileURL)
        XCTAssertNil(out.addedBy)
        XCTAssertFalse(out.team)
    }

    func testSaveResultHintNamesCollectionOrUnsorted() {
        // Case: no hint; hint in collection "Work"; hint in no collection.
        // Expected: nil; "Work"; "Unsorted".
        XCTAssertEqual(Map.save(FfiSaveResult(favoriteId: "f", alreadyIn: nil)), SaveResult(favoriteId: "f", alreadyIn: nil))
        XCTAssertEqual(Map.save(FfiSaveResult(favoriteId: "f", alreadyIn: FfiDedupeHint(favoriteId: "g", collectionId: "c", collectionName: "Work"))),
                       SaveResult(favoriteId: "f", alreadyIn: "Work"))
        XCTAssertEqual(Map.save(FfiSaveResult(favoriteId: "f", alreadyIn: FfiDedupeHint(favoriteId: "g", collectionId: nil, collectionName: nil))),
                       SaveResult(favoriteId: "f", alreadyIn: "Unsorted"))
    }

    func testTrashItemAndCollection() {
        // Case: one trash item (video, 4 s, 12 days left) and one team collection (color 3, 7 items, parent "p").
        // Expected: exact TrashItem and CollectionInfo values.
        XCTAssertEqual(Map.trash(FfiTrashItem(id: "t", kind: .video, title: "Demo", deletedMs: 4_000, daysLeft: 12, byteSize: 5)),
                       TrashItem(id: "t", kind: .video, title: "Demo", deletedAt: Date(timeIntervalSince1970: 4), daysLeft: 12))
        XCTAssertEqual(Map.collection(FfiCollection(id: "c", name: "Work", parentId: "p", color: 3, count: 7, team: true)),
                       CollectionInfo(id: "c", name: "Work", parentId: "p", colorIndex: 3, count: 7, team: true))
        XCTAssertEqual(Map.collection(FfiCollection(id: "c", name: "Home", parentId: nil, color: 255, count: UInt64.max, team: false)),
                       CollectionInfo(id: "c", name: "Home", parentId: nil, colorIndex: 255, count: Int.max, team: false))
    }

    // MARK: History

    func testStoredAsForEveryVariant() {
        // Case: every FfiStoredAs (text as text/code/link, reference present/missing, name only, cached copy, expired).
        // Expected: the per-row wording (characters for text/code, bytes for links).
        let rows: [(String, FfiHistoryClip, String)] = [
            ("text counts characters", Self.clip(kind: .text, text: "héllo 🎉", storedAs: .text(bytes: 11)), "Text · 7 characters"),
            ("code counts characters", Self.clip(kind: .code, text: "ls", storedAs: .text(bytes: 2)), "Text · 2 characters"),
            ("link counts bytes", Self.clip(kind: .link, text: "https://x", storedAs: .text(bytes: 41)), "Text · 41 bytes"),
            ("reference", Self.clip(kind: .file, text: "a.pdf", storedAs: .reference), "Reference only · 0 bytes copied"),
            ("reference missing", Self.clip(kind: .file, text: "a.pdf", storedAs: .reference, sourceMissing: true), "Reference — source missing"),
            ("name only", Self.clip(kind: .file, text: "a.key", storedAs: .nameOnly), "File name only · drag it in to save"),
            ("cached copy", Self.clip(kind: .image, text: "", storedAs: .cachedCopy(bytes: 1_200_000)), "Temporary copy · \(Map.bytes(1_200_000)) · cleared after 7 days"),
            ("expired", Self.clip(kind: .image, text: "", storedAs: .expired), "Temporary copy expired"),
        ]
        for (label, c, expected) in rows { XCTAssertEqual(Map.storedAs(c), expected, label) }
    }

    func testClipMapsFieldsAndPlaceholderText() {
        // Case: a pinned, favorited text clip from Mail; a pathless image (empty text); a name-only file;
        // an empty-text file; an empty text clip.
        // Expected: exact HistoryClip values; empty image → "Image", empty file → "File", empty text stays "".
        let t = Map.clip(Self.clip(kind: .text, text: "hello", storedAs: .text(bytes: 5), favoritedAs: "f1", pinned: true, sourceApp: "com.apple.mail"))
        XCTAssertEqual(t, HistoryClip(id: "c1", kind: .text, text: "hello", sourceApp: "com.apple.mail", copiedAt: Date(timeIntervalSince1970: 1.5),
                                      byteSize: 5, storedAs: "Text · 5 characters", pinned: true, sourceMissing: false, favorited: true, nameOnly: false))
        XCTAssertEqual(Map.clip(Self.clip(kind: .image, text: "", storedAs: .cachedCopy(bytes: 3))).text, "Image")
        XCTAssertEqual(Map.clip(Self.clip(kind: .file, text: "", storedAs: .reference)).text, "File")
        XCTAssertEqual(Map.clip(Self.clip(kind: .video, text: "", storedAs: .reference)).text, "File")
        XCTAssertEqual(Map.clip(Self.clip(kind: .text, text: "", storedAs: .text(bytes: 0))).text, "")
        let n = Map.clip(Self.clip(kind: .file, text: "Plan.key", storedAs: .nameOnly, byteSize: nil))
        XCTAssertTrue(n.nameOnly)
        XCTAssertNil(n.byteSize)
        XCTAssertFalse(n.favorited)
        XCTAssertFalse(Map.clip(Self.clip(kind: .file, text: "a", storedAs: .reference)).nameOnly)
        // Case: a clip whose live favorite is in a Team collection; one in an Only me collection.
        // Expected: favoriteTeam true / false, favorited true for both.
        let team = Map.clip(Self.clip(favoritedAs: "f2", favoriteTeam: true))
        XCTAssertEqual([team.favorited, team.favoriteTeam], [true, true])
        let mine = Map.clip(Self.clip(favoritedAs: "f3"))
        XCTAssertEqual([mine.favorited, mine.favoriteTeam], [true, false])
    }

    func testNewClipMapsEveryContentKind() throws {
        // Case: text, link, code, image data, a file with a bookmark, a name-only file (with a bookmark given), a missing file.
        // Expected: the per-row FfiClipInput; files carry their on-disk size; name-only drops the bookmark and size.
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("lp-map-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let file = dir.appendingPathComponent("a.pdf")
        try Data(count: 1234).write(to: file)
        let bm = Data([1, 2, 3])
        let rows: [(String, NewClip.Content, FfiClipInput)] = [
            ("text", .text("hi"), .text(text: "hi")),
            ("link", .link("https://x"), .link(text: "https://x")),
            ("code", .code("ls -l"), .code(text: "ls -l")),
            ("image", .imageData(Data([9, 9]), mime: "image/png"), .image(bytes: Data([9, 9]), mime: "image/png")),
            ("file with bookmark", .file(url: file, bookmark: bm, nameOnly: false), .file(path: file.path, bookmark: bm, nameOnly: false, byteSize: 1234)),
            ("file without bookmark", .file(url: file, bookmark: nil, nameOnly: false), .file(path: file.path, bookmark: nil, nameOnly: false, byteSize: 1234)),
            ("name only drops bookmark and size", .file(url: file, bookmark: bm, nameOnly: true), .file(path: file.path, bookmark: nil, nameOnly: true, byteSize: nil)),
            ("missing file has no size", .file(url: dir.appendingPathComponent("gone.pdf"), bookmark: nil, nameOnly: false),
             .file(path: dir.appendingPathComponent("gone.pdf").path, bookmark: nil, nameOnly: false, byteSize: nil)),
        ]
        for (label, content, expected) in rows {
            XCTAssertEqual(Map.newClip(NewClip(content: content, sourceApp: "app")), FfiNewClip(content: expected, sourceApp: "app"), label)
        }
        XCTAssertEqual(Map.newClip(NewClip(content: .text("x"), sourceApp: nil)).sourceApp, nil)
    }

    // MARK: Members and sync

    func testMemberStatusCodeForEveryStatus() {
        // Case: every FfiDeviceStatus for another device, online and offline; this device.
        // Expected: the per-row MemberStatusCode; this device is always .thisDevice.
        let rows: [(FfiDeviceStatus, Bool, MemberStatusCode)] = [
            (.upToDate, true, .upToDate), (.upToDate, false, .upToDate),
            (.sending, true, .sending), (.waitingForNetwork, true, .waitingForNetwork), (.paused, true, .paused),
            (.offline, false, .offline), (.updateRequired, true, .updateRequired), (.downloading(have: 1, total: 2), true, .receiving),
            (.savedHere, true, .connected), (.savedHere, false, .offline),
            (.downloadsWhenOpened, true, .connected), (.downloadsWhenOpened, false, .offline),
        ]
        for (status, online, code) in rows {
            XCTAssertEqual(Map.memberStatusCode(Self.member(online: online, status: status)), code, "\(status) online=\(online)")
        }
        XCTAssertEqual(Map.memberStatusCode(Self.member(this: true, online: false, status: .upToDate)), .thisDevice)
    }

    func testMemberStatusWording() {
        // Case: table of member lines (status, online, pending).
        // Expected: the per-row English wording.
        let rows: [(String, FfiMember, String)] = [
            ("this device", Self.member(this: true, status: .savedHere), "This device"),
            ("other savedHere online", Self.member(online: true, status: .savedHere), "Nearby"),
            ("other savedHere offline", Self.member(online: false, status: .savedHere), "Not nearby"),
            ("other downloadsWhenOpened offline", Self.member(online: false, status: .downloadsWhenOpened), "Not nearby"),
            ("up to date nearby", Self.member(online: true, status: .upToDate), "Nearby · up to date"),
            ("up to date away", Self.member(online: false, status: .upToDate), "Up to date"),
            ("sending 3", Self.member(status: .sending, pending: 3), "Nearby · sending 3 changes"),
            ("sending 0", Self.member(status: .sending, pending: 0), "Nearby · sending…"),
            ("waiting for network", Self.member(status: .waitingForNetwork), "Off Wi-Fi · catches up when it is back"),
            ("paused", Self.member(status: .paused), "Sync paused"),
            ("offline", Self.member(online: false, status: .offline), "Not nearby · catches up when it is back"),
            ("update required", Self.member(status: .updateRequired), "Needs a FaveShare update"),
            ("receiving", Self.member(status: .downloading(have: 1, total: 4)), "Receiving…"),
        ]
        for (label, m, text) in rows { XCTAssertEqual(Map.memberStatus(m), text, label) }
    }

    func testSyncPhaseForEveryPhaseAndDeviceKind() {
        // Case: every FfiSyncPhase on a Mac and on an iPhone, with counts.
        // Expected: the per-row SyncPhase (waitingForNetwork: .offline on a Mac, .waitingForWiFi elsewhere) and counts copied.
        let rows: [(FfiSyncPhase, SyncPhase, SyncPhase)] = [
            (.noGroup, .noGroup, .noGroup), (.removedFromGroup, .noGroup, .noGroup), (.paused, .paused, .paused),
            (.waitingForNetwork, .offline, .waitingForWiFi), (.offline, .offline, .offline), (.syncing, .syncing, .syncing),
            (.upToDate, .idle, .idle),
        ]
        for (phase, mac, phone) in rows {
            let s = FfiSyncStatus(phase: phase, onlinePeers: 1, totalPeers: 2, pendingChanges: 3, transfersInFlight: 4)
            XCTAssertEqual(Map.syncStatus(s, kind: .mac), SyncStatus(phase: mac, onlinePeers: 1, totalPeers: 2, pendingChanges: 3), "\(phase) mac")
            XCTAssertEqual(Map.syncStatus(s, kind: .iphone).phase, phone, "\(phase) iphone")
            XCTAssertEqual(Map.syncStatus(s, kind: .ipad).phase, phone, "\(phase) ipad")
        }
        XCTAssertEqual(Map.syncStatus(FfiSyncStatus(phase: .syncing, onlinePeers: 0, totalPeers: 0, pendingChanges: UInt64.max, transfersInFlight: 0), kind: .mac).pendingChanges, Int.max)
    }

    func testDiscoveryAndPeer() {
        // Case: discovery info with TXT; peers with every optional present (incl. the 1.1 shared-group tag) and absent.
        // Expected: fields copied exactly; sharedTag nil when the peer is in no Shared group.
        XCTAssertEqual(Map.discovery(FfiDiscoveryInfo(serviceType: "_localpocket._tcp", instanceName: "lp-1", port: 7, txt: ["v": "1"])),
                       DiscoveryInfo(serviceType: "_localpocket._tcp", instanceName: "lp-1", port: 7, txt: ["v": "1"]))
        XCTAssertEqual(Map.peer(PeerEndpoint(host: "h.local", port: 9, name: "Mac", kind: .mac, shortCode: "1234", groupTag: "g", instanceName: "lp-2",
                                             sharedTag: "s")),
                       FfiPeer(host: "h.local", port: 9, shortCode: "1234", groupTag: "g", sharedTag: "s", instanceName: "lp-2", kind: "mac",
                               model: "Mac", invites: false, joinRequests: false))
        XCTAssertEqual(Map.peer(PeerEndpoint(host: "::1", port: 0, name: "", kind: .other, shortCode: nil, groupTag: nil)),
                       FfiPeer(host: "::1", port: 0, shortCode: nil, groupTag: nil, sharedTag: nil, instanceName: nil, kind: "other", model: "",
                               invites: false, joinRequests: false))
        // 1.2: TXT `j=1` (in a group, takes "Ask to join" requests) is carried to the core.
        XCTAssertEqual(Map.peer(PeerEndpoint(host: "h", port: 2, name: "Mac", kind: .mac, shortCode: nil, groupTag: "g", instanceName: "lp-3",
                                             acceptsInvites: true, acceptsJoinRequests: true)).joinRequests, true)
    }

    // MARK: Settings and storage

    func testSettingsRoundTripBothWays() {
        // Case: non-default settings to FFI and back; "always" auto-download (-1).
        // Expected: identical Settings after the round trip, FFI fields exactly mirrored.
        let s = Settings(historyEnabled: false, historyRetentionDays: 90, historyCacheLimitMB: 2048, skipConcealed: false,
                         excludedApps: ["a", "b"], phoneAutoDownloadMB: -1, checkClipboardOnOpen: false, syncPaused: true,
                         clipboardSync: false, clipFileMinutes: 60, sentToClipboard: false, desktopClipToClipboard: false)
        let f = Map.ffiSettings(s)
        XCTAssertEqual(f, FfiSettings(historyEnabled: false, historyRetentionDays: 90, historyCacheLimitMb: 2048, skipConcealed: false,
                                      excludedApps: ["a", "b"], phoneAutoDownloadMb: -1, checkClipboardOnOpen: false, syncPaused: true,
                                      clipboardSync: false, clipFileMinutes: 60, sentToClipboard: false,
                                      desktopClipToClipboard: false))
        XCTAssertEqual(Map.settings(f), s)
    }

    func testDesktopClipToClipboardMapsEachValue() {
        // Case: desktopClipToClipboard true and false, everything else default.
        // Expected: the FFI field mirrors it exactly and comes back unchanged.
        for v in [true, false] {
            let s = Settings(desktopClipToClipboard: v)
            XCTAssertEqual(Map.ffiSettings(s).desktopClipToClipboard, v)
            XCTAssertEqual(Map.settings(Map.ffiSettings(s)).desktopClipToClipboard, v)
            XCTAssertEqual(Map.settings(Map.ffiSettings(s)), s)
        }
        // Expected: on by default.
        XCTAssertTrue(Settings().desktopClipToClipboard)
    }

    // MARK: Computer clip → phone clipboard

    func testDesktopClipActionsMapEachCase() {
        // Case: each FFI action. Expected: the same Kit action; Ready's path becomes a file URL.
        XCTAssertEqual(Map.desktopClipAction(.text), .text)
        XCTAssertEqual(Map.desktopClipAction(.downloading), .downloading)
        XCTAssertEqual(Map.desktopClipAction(.tooBig), .tooBig)
        XCTAssertEqual(Map.desktopClipAction(.ready(path: "/tmp/x/Photo.png")), .ready(URL(fileURLWithPath: "/tmp/x/Photo.png")))
        if case .ready(let u) = Map.desktopClipAction(.ready(path: "/a b/Clip 1.mov")) {
            XCTAssertTrue(u.isFileURL)
            XCTAssertEqual(u.path, "/a b/Clip 1.mov")
            XCTAssertEqual(u.lastPathComponent, "Clip 1.mov")
        } else { XCTFail("not ready") }
    }

    func testDesktopClipCarriesTheClipAndItsDevice() {
        // Case: an image clip from "Studio Mac", ready at a path.
        // Expected: the HistoryClip maps like any clip (id, kind, name, from device, mime) and the action is ready.
        let f = FfiDesktopClip(clip: Self.clip(kind: .image, text: "Shot.png", storedAs: .text(bytes: 9), byteSize: 12_345,
                                               mime: "image/png", fromDeviceName: "Studio Mac"),
                               action: .ready(path: "/p/Shot.png"))
        let d = Map.desktopClip(f)
        XCTAssertEqual(d.clip, Map.clip(f.clip))
        XCTAssertEqual(d.clip.id, "c1")
        XCTAssertEqual(d.clip.kind, .image)
        XCTAssertEqual(d.clip.text, "Shot.png")
        XCTAssertEqual(d.clip.fromDevice, "Studio Mac")
        XCTAssertEqual(d.clip.byteSize, 12_345)
        XCTAssertEqual(d.clip.mime, "image/png")
        XCTAssertEqual(d.action, .ready(URL(fileURLWithPath: "/p/Shot.png")))
        // Case: a text clip. Expected: action .text, the text kept.
        let t = Map.desktopClip(FfiDesktopClip(clip: Self.clip(fromDeviceName: "PC"), action: .text))
        XCTAssertEqual(t.action, .text)
        XCTAssertEqual(t.clip.text, "hello")
        XCTAssertEqual(t.clip.fromDevice, "PC")
    }

    func testSettingsNegativeValuesClampToZero() {
        // Case: negative retention and cache limit (the UI never offers them).
        // Expected: both 0 on the FFI side (characterization: 0 retention means "forever" in the core).
        let f = Map.ffiSettings(Settings(historyRetentionDays: -5, historyCacheLimitMB: -1))
        XCTAssertEqual(f.historyRetentionDays, 0)
        XCTAssertEqual(f.historyCacheLimitMb, 0)
    }

    func testStorageReportClampsEachField() {
        // Case: small values, then UInt64.max in every field.
        // Expected: exact Int64 values; Int64.max when above.
        XCTAssertEqual(Map.storage(FfiStorageReport(favoritesBytes: 1, historyCacheBytes: 2, historyCacheLimitBytes: 3, trashBytes: 4, partialBytes: 5, databaseBytes: 6)),
                       StorageReport(favoritesBytes: 1, historyCacheBytes: 2, historyCacheLimitBytes: 3, trashBytes: 4, partialBytes: 5, databaseBytes: 6))
        let m = UInt64.max
        XCTAssertEqual(Map.storage(FfiStorageReport(favoritesBytes: m, historyCacheBytes: m, historyCacheLimitBytes: m, trashBytes: m, partialBytes: m, databaseBytes: m)),
                       StorageReport(favoritesBytes: .max, historyCacheBytes: .max, historyCacheLimitBytes: .max, trashBytes: .max, partialBytes: .max, databaseBytes: .max))
    }

    // MARK: Events

    func testEventsForEveryFfiEvent() {
        // Case: every FfiEvent variant (file and thumbnail transfers, every pause reason).
        // Expected: the per-row list of CoreEvents, in that order.
        let rows: [(String, FfiEvent, [CoreEvent])] = [
            ("library", .libraryChanged, [.libraryChanged]),
            ("history", .historyChanged, [.historyChanged]),
            ("members", .membersChanged, [.membersChanged]),
            ("item arrived", .itemArrived(id: "f", title: "Note", from: "dev", fromName: "Studio Mac"), [.itemArrived(id: "f", title: "Note", fromDevice: "Studio Mac")]),
            ("delivery", .deliveryChanged(peer: "p"), [.libraryChanged, .syncStatusChanged]),
            ("peer online", .peerStatus(peer: "p", online: true), [.syncStatusChanged, .membersChanged]),
            ("peer offline", .peerStatus(peer: "p", online: false), [.syncStatusChanged, .membersChanged]),
            ("file progress", .transferProgress(hash: "h", favoriteId: "f", isThumbnail: false, done: 5, total: 10, incoming: true),
             [.transferProgress(favoriteId: "f", done: 5, total: 10)]),
            ("file progress without favorite", .transferProgress(hash: "h", favoriteId: nil, isThumbnail: false, done: 0, total: 0, incoming: false),
             [.transferProgress(favoriteId: nil, done: 0, total: 0)]),
            ("file progress clamps", .transferProgress(hash: "h", favoriteId: "f", isThumbnail: false, done: .max, total: .max, incoming: true),
             [.transferProgress(favoriteId: "f", done: .max, total: .max)]),
            ("thumbnail progress is silent", .transferProgress(hash: "h", favoriteId: "f", isThumbnail: true, done: 1, total: 2, incoming: true), []),
            ("file finished ok", .transferFinished(hash: "h", favoriteId: "f", isThumbnail: false, ok: true, incoming: true),
             [.transferFinished(favoriteId: "f", ok: true), .libraryChanged, .syncStatusChanged]),
            ("file finished failed", .transferFinished(hash: "h", favoriteId: nil, isThumbnail: false, ok: false, incoming: true),
             [.transferFinished(favoriteId: nil, ok: false), .libraryChanged, .syncStatusChanged]),
            ("thumbnail finished", .transferFinished(hash: "h", favoriteId: "f", isThumbnail: true, ok: true, incoming: true), [.libraryChanged]),
            ("paused no space", .transferPaused(hash: "h", favoriteId: "f", reason: .noSpace, needed: 2048),
             [.transferPaused(favoriteId: "f", reason: .noSpace(neededBytes: 2048)), .libraryChanged, .syncStatusChanged]),
            ("paused network", .transferPaused(hash: "h", favoriteId: "f", reason: .networkNotAllowed, needed: 0),
             [.transferPaused(favoriteId: "f", reason: .networkNotAllowed), .libraryChanged, .syncStatusChanged]),
            ("paused disconnected", .transferPaused(hash: "h", favoriteId: nil, reason: .disconnected, needed: 0),
             [.transferPaused(favoriteId: nil, reason: .disconnected), .libraryChanged, .syncStatusChanged]),
            ("version mismatch", .versionMismatch(peer: "p", peerName: "Old Mac", peerMax: 0), [.versionMismatch(deviceName: "Old Mac"), .syncStatusChanged]),
            ("removed", .removedFromGroup, [.removedFromGroup, .membersChanged, .syncStatusChanged]),
            ("join attempt failed", .joinAttemptFailed(attempts: 2), [.membersChanged]),
            ("nearby changed", .nearbyChanged, [.nearbyChanged]),
            ("invite closed", .inviteClosed(id: 3), [.inviteClosed(id: 3)]),
            // A device entered by hand is in another group: the address is passed on as given,
            // and nothing else is reloaded (nothing changed here).
            ("peer in other group", .peerInOtherGroup(address: "172.168.21.41:52346"),
             [.peerInOtherGroup(address: "172.168.21.41:52346")]),
            ("peer in other group v6", .peerInOtherGroup(address: "[fe80::1]:7"), [.peerInOtherGroup(address: "[fe80::1]:7")]),
        ]
        for (label, e, expected) in rows { XCTAssertEqual(Map.events(e), expected, label) }
    }

    // MARK: Build 5: clipboard from my other devices, peers, nearby invites

    func testClipFromAnotherDeviceCarriesSenderReceivedFileAndMime() {
        // Case: an image clip from "Wen's iPhone" with a received file (requested, not downloaded,
        // expiring at 90 s); a text clip from it without a file; a local clip with neither.
        // Expected: fromDevice "Wen's iPhone"; receivedFile (true, false, 90 s); mime "image/jpeg";
        // the text clip has fromDevice and no receivedFile; the local one nil/nil.
        let img = Map.clip(Self.clip(kind: .image, text: "IMG_1.jpg", storedAs: .cachedCopy(bytes: 10), mime: "image/jpeg",
                                     fromDeviceName: "Wen's iPhone",
                                     receivedFile: FfiReceivedFile(requested: true, downloaded: false, expiresMs: 90_000)))
        XCTAssertEqual(img.fromDevice, "Wen's iPhone")
        XCTAssertEqual(img.receivedFile, ReceivedFile(requested: true, downloaded: false, expiresAt: Date(timeIntervalSince1970: 90)))
        XCTAssertEqual(img.mime, "image/jpeg")
        XCTAssertEqual(img.text, "IMG_1.jpg")
        let txt = Map.clip(Self.clip(kind: .text, text: "hi", fromDeviceName: "Wen's iPhone"))
        XCTAssertEqual(txt.fromDevice, "Wen's iPhone")
        XCTAssertNil(txt.receivedFile)
        let local = Map.clip(Self.clip())
        XCTAssertNil(local.fromDevice)
        XCTAssertNil(local.receivedFile)
        XCTAssertNil(local.mime)
    }

    func testReceivedFileStatesMapExactly() {
        // Case: every (requested, downloaded) pair, expiry 0 ms and a large value.
        // Expected: the same booleans and the expiry as a Date.
        for (req, done, ms) in [(false, false, Int64(0)), (true, false, 1_000), (true, true, 1_800_000_000_000), (false, true, 5)] {
            let c = Map.clip(Self.clip(kind: .file, text: "a.pdf", storedAs: .reference, fromDeviceName: "Mac",
                                       receivedFile: FfiReceivedFile(requested: req, downloaded: done, expiresMs: ms)))
            XCTAssertEqual(c.receivedFile, ReceivedFile(requested: req, downloaded: done, expiresAt: Map.date(ms)), "\(req) \(done) \(ms)")
        }
    }

    func testPeerCarriesKindModelAndInvitesForEveryKind() {
        // Case: one endpoint per DeviceKind, accepting invites, named "Model".
        // Expected: kind = the TXT word ("mac", "iphone", "ipad", "windows", "android", "other"), model = the
        // name, invites true.
        let rows: [(DeviceKind, String)] = [(.mac, "mac"), (.iphone, "iphone"), (.ipad, "ipad"), (.windows, "windows"),
                                            (.android, "android"), (.other, "other")]
        for (k, word) in rows {
            let p = Map.peer(PeerEndpoint(host: "h", port: 1, name: "Model", kind: k, shortCode: "0001", groupTag: nil,
                                          instanceName: "lp-x", acceptsInvites: true))
            XCTAssertEqual(p, FfiPeer(host: "h", port: 1, shortCode: "0001", groupTag: nil, sharedTag: nil, instanceName: "lp-x", kind: word, model: "Model",
                                      invites: true, joinRequests: false), word)
        }
    }

    func testNearbyDeviceMapsEveryField() {
        // Case: nearby devices of each kind, with and without a short code, in another group or not.
        // Expected: the same id, model, kind, shortCode, inOtherGroup and canAskToJoin.
        let kinds: [(FfiDeviceKind, DeviceKind)] = [(.mac, .mac), (.iphone, .iphone), (.ipad, .ipad), (.windows, .windows), (.android, .android), (.other, .other)]
        for (i, (f, k)) in kinds.enumerated() {
            let code: String? = i.isMultiple(of: 2) ? "12\(i)4" : nil
            let other = i.isMultiple(of: 3)
            let ask = !i.isMultiple(of: 2)
            XCTAssertEqual(Map.nearby(FfiNearbyDevice(id: "lp-\(i)", model: "iPhone 17 🍎", kind: f, shortCode: code, inOtherGroup: other,
                                                      canAskToJoin: ask)),
                           NearbyDevice(id: "lp-\(i)", model: "iPhone 17 🍎", kind: k, shortCode: code, inOtherGroup: other, canAskToJoin: ask), "\(f)")
        }
    }

    func testJoinRequestEventsAndIncomingRequestMap() {
        // Case: an incoming request (CJK name, iPhone, number 7) as a value and as an event; a closed
        // request; answers with each outcome.
        // Expected: exact IncomingJoinRequest (numberText "07"); .joinRequestReceived alone;
        // .joinRequestClosed plus membersChanged and syncStatusChanged (after an Accept the asker is in
        // the group); a joined answer adds membersChanged, syncStatusChanged, libraryChanged and
        // nearbyChanged, the others only the answer.
        let r = Map.incomingJoin(FfiIncomingJoinRequest(id: 3, fromName: "安娜", fromKind: .iphone, number: 7))
        XCTAssertEqual(r, IncomingJoinRequest(id: 3, fromName: "安娜", fromKind: .iphone, number: 7))
        XCTAssertEqual(r.numberText, "07")
        XCTAssertEqual(Map.events(.joinRequestReceived(request: FfiIncomingJoinRequest(id: 3, fromName: "安娜", fromKind: .iphone, number: 7))),
                       [.joinRequestReceived(r)])
        XCTAssertEqual(Map.events(.joinRequestClosed(id: 3)), [.joinRequestClosed(id: 3), .membersChanged, .syncStatusChanged])
        XCTAssertEqual(Map.events(.joinRequestAnswered(id: 4, outcome: .joined)),
                       [.joinRequestAnswered(id: 4, outcome: .joined), .membersChanged, .syncStatusChanged, .libraryChanged, .nearbyChanged])
        for (f, o) in [(FfiInviteOutcome.declined, InviteOutcome.declined), (.busy, .busy), (.alreadyMember, .alreadyMember),
                       (.noAnswer, .noAnswer), (.failed, .failed)] {
            XCTAssertEqual(Map.events(.joinRequestAnswered(id: 5, outcome: f)), [.joinRequestAnswered(id: 5, outcome: o)], "\(f)")
        }
    }

    func testIncomingInviteMapsMineAndOptionalPersonName() {
        // Case: an "Add my device" invite from a CJK-named Mac with a person name and two people, number 7;
        // a family invite from an iPhone with no person name, nobody named, number 0; number 99.
        // Expected: exact IncomingInvite values; numberText "07", "00", "99".
        let a = Map.incoming(FfiIncomingInvite(id: 1, fromName: "王芳的 Mac", fromKind: .mac, personName: "王芳", people: ["王芳", "Lin"],
                                               number: 7, mine: true))
        XCTAssertEqual(a, IncomingInvite(id: 1, fromName: "王芳的 Mac", fromKind: .mac, personName: "王芳", people: ["王芳", "Lin"], number: 7, mine: true))
        XCTAssertEqual(a.numberText, "07")
        let b = Map.incoming(FfiIncomingInvite(id: .max, fromName: "iPhone", fromKind: .iphone, personName: nil, people: [], number: 0, mine: false))
        XCTAssertEqual(b, IncomingInvite(id: .max, fromName: "iPhone", fromKind: .iphone, personName: nil, people: [], number: 0, mine: false))
        XCTAssertEqual(b.numberText, "00")
        XCTAssertEqual(Map.incoming(FfiIncomingInvite(id: 2, fromName: "x", fromKind: .other, personName: nil, people: [], number: 99, mine: false)).numberText, "99")
    }

    func testInviteOutcomeMapsEveryCase() {
        // Case: every FfiInviteOutcome.
        // Expected: the same-named InviteOutcome.
        let rows: [(FfiInviteOutcome, InviteOutcome)] = [(.joined, .joined), (.declined, .declined), (.busy, .busy),
                                                         (.alreadyMember, .alreadyMember), (.noAnswer, .noAnswer), (.failed, .failed)]
        for (f, o) in rows { XCTAssertEqual(Map.outcome(f), o, "\(f)") }
    }

    func testInviteEventsForEveryOutcome() {
        // Case: nearbyChanged, inviteReceived, inviteClosed, and inviteAnswered with every outcome.
        // Expected: joined also refreshes members, sync status and the nearby list; every other outcome is
        // only the answer.
        let inv = FfiIncomingInvite(id: 5, fromName: "Mac", fromKind: .mac, personName: nil, people: [], number: 12, mine: true)
        XCTAssertEqual(Map.events(.nearbyChanged), [.nearbyChanged])
        XCTAssertEqual(Map.events(.inviteReceived(invite: inv)), [.inviteReceived(Map.incoming(inv))])
        XCTAssertEqual(Map.events(.inviteClosed(id: 5)), [.inviteClosed(id: 5)])
        XCTAssertEqual(Map.events(.inviteAnswered(id: 9, outcome: .joined, name: "Anna's iPhone")),
                       [.inviteAnswered(id: 9, outcome: .joined, name: "Anna's iPhone"), .membersChanged, .syncStatusChanged, .nearbyChanged])
        for (f, o) in [(FfiInviteOutcome.declined, InviteOutcome.declined), (.busy, .busy), (.alreadyMember, .alreadyMember),
                       (.noAnswer, .noAnswer), (.failed, .failed)] {
            XCTAssertEqual(Map.events(.inviteAnswered(id: 9, outcome: f, name: "")), [.inviteAnswered(id: 9, outcome: o, name: "")], "\(f)")
        }
    }

    func testClipFileMinutesClampOnTheWayIn() {
        // Case: clipFileMinutes 0, -10, 1, 30, Int.max; clipboardSync true/false.
        // Expected: FFI minutes 1, 1, 1, 30, UInt32.max (the core then caps at 1 440); clipboardSync copied.
        let rows: [(Int, UInt32)] = [(0, 1), (-10, 1), (1, 1), (30, 30), (Int.max, UInt32.max)]
        for (m, expected) in rows {
            let f = Map.ffiSettings(Settings(clipboardSync: m.isMultiple(of: 2), clipFileMinutes: m))
            XCTAssertEqual(f.clipFileMinutes, expected, "\(m)")
            XCTAssertEqual(f.clipboardSync, m.isMultiple(of: 2), "\(m)")
        }
        XCTAssertEqual(Map.settings(Map.ffiSettings(Settings())).clipFileMinutes, 30)
        XCTAssertTrue(Map.settings(Map.ffiSettings(Settings())).clipboardSync)
    }

    // MARK: Errors

    func testEveryFfiErrorMapsToCoreError() {
        // Case: every FfiError case, with boundary payloads.
        // Expected: the per-row CoreError (connection errors and internal details become `.other`).
        let rows: [(String, FfiError, CoreError)] = [
            ("no space", .NoSpace(needed: 4096), .noSpace(neededBytes: 4096)),
            ("no space clamps", .NoSpace(needed: .max), .noSpace(neededBytes: .max)),
            ("source missing", .SourceMissing, .sourceMissing),
            ("not found", .NotFound(what: "favorite x"), .notFound),
            ("corrupt", .Corrupt(detail: "hash"), .corrupt),
            ("wrong password left", .WrongPassword(attemptsLeft: 3), .wrongPassword(attemptsLeft: 3)),
            ("wrong password 0 left", .WrongPassword(attemptsLeft: 0), .wrongPassword(attemptsLeft: 0)),
            ("wrong password unknown", .WrongPassword(attemptsLeft: nil), .wrongPassword(attemptsLeft: nil)),
            ("wrong device code", .WrongDeviceCode, .wrongDeviceCode),
            ("too many attempts", .TooManyAttempts(retryAfterSecs: 300), .tooManyAttempts(retryAfterSeconds: 300)),
            ("too many attempts clamps", .TooManyAttempts(retryAfterSecs: .max), .tooManyAttempts(retryAfterSeconds: .max)),
            ("version mismatch", .VersionMismatch(peerMin: 1, peerMax: 1, oursMin: 2, oursMax: 2), .versionMismatch),
            ("not member", .NotMember, .notMember),
            ("no group", .NoGroup, .noGroup),
            ("network not allowed", .NetworkNotAllowed, .networkNotAllowed),
            ("closed", .Closed, .other("The connection closed. Try again.")),
            ("timeout", .Timeout, .other("The other device didn't answer in time. Try again.")),
            ("invalid raw", .Invalid(detail: "something odd"), .invalid("something odd")),
            ("invalid friendly", .Invalid(detail: "password must have at least 10 characters"), .invalid("Use at least 10 characters.")),
            ("io", .Io(detail: "disk"), .other("disk")),
            ("db", .Db(detail: "locked"), .other("locked")),
            ("protocol", .Protocol(detail: "bad frame"), .other("bad frame")),
            ("crypto", .Crypto(detail: "mac"), .other("mac")),
            ("internal", .Internal(detail: "panic"), .other("panic")),
        ]
        for (label, e, expected) in rows { XCTAssertEqual(CoreError(e), expected, label) }
    }

    func testFriendlyInvalidWording() {
        // Case: each core detail the adapter rewords (any case), and one it does not.
        // Expected: the per-row friendly text; unknown details unchanged.
        let rows: [(String, String)] = [
            ("Password must have at least 10 characters", "Use at least 10 characters."),
            ("empty favorite body", "Write something first."),
            ("this device is ALREADY IN A GROUP", "This device is already in a sync group."),
            ("empty collection name", "Give the collection a name."),
            ("Empty device name", "Give this device a name."),
            ("tag too long", "tag too long"),
            ("", ""),
        ]
        for (detail, expected) in rows { XCTAssertEqual(CoreError.friendly(detail), expected, detail) }
    }

    func testFfiHelperRethrowsFfiErrorsAsCoreErrorAndPassesOthers() async throws {
        // Case: `ffi {}` around a value, an FfiError and a non-FFI error.
        // Expected: the value; CoreError.noGroup; the original error unchanged.
        let v = try await ffi { 7 }
        XCTAssertEqual(v, 7)
        do { _ = try await ffi { () async throws -> Int in throw FfiError.NoGroup }; XCTFail("no throw") } catch let e as CoreError { XCTAssertEqual(e, .noGroup) }
        struct Other: Error {}
        do { _ = try await ffi { () async throws -> Int in throw Other() }; XCTFail("no throw") } catch { XCTAssertTrue(error is Other) }
    }

    // MARK: Android and Windows

    func testSyncPhaseOnAndroidAndWindows() {
        // Case: waitingForNetwork and upToDate mapped for an Android and a Windows device.
        // Expected: waitingForNetwork → .waitingForWiFi on Android (a phone), .offline on Windows (a computer); upToDate → idle on both.
        let wait = FfiSyncStatus(phase: .waitingForNetwork, onlinePeers: 0, totalPeers: 1, pendingChanges: 0, transfersInFlight: 0)
        XCTAssertEqual(Map.syncStatus(wait, kind: .android).phase, .waitingForWiFi)
        XCTAssertEqual(Map.syncStatus(wait, kind: .windows).phase, .offline)
        let ok = FfiSyncStatus(phase: .upToDate, onlinePeers: 1, totalPeers: 1, pendingChanges: 0, transfersInFlight: 0)
        XCTAssertEqual(Map.syncStatus(ok, kind: .android).phase, .idle)
        XCTAssertEqual(Map.syncStatus(ok, kind: .windows).phase, .idle)
    }

    func testAndroidAndWindowsMembersMapWithTheirKind() {
        // Case: FFI members of kind android and windows.
        // Expected: kind .android / .windows; FFI round trip keeps the kind; status code upToDate like any member.
        for (f, k) in [(FfiDeviceKind.android, DeviceKind.android), (.windows, .windows)] {
            let m = Self.member(status: .upToDate, kind: f)
            XCTAssertEqual(Map.deviceKind(m.kind), k)
            XCTAssertEqual(Map.deviceKind(Map.ffiDeviceKind(k)), k)
            XCTAssertEqual(Map.memberStatusCode(m), .upToDate)
        }
    }
}
