import XCTest
@testable import LocalPocketKit

/// Value types in `Models.swift`: enum cases and raw values, computed properties, defaults,
/// equality/hashing, `GroupState.people`, and the error wording.
final class ModelsTests: XCTestCase {

    // MARK: Kinds and filters

    func testIsTextualForEveryKind() {
        // Case: every FavoriteKind.
        // Expected: text, link and code are textual; image, video and file are not.
        let expected: [FavoriteKind: Bool] = [.text: true, .link: true, .code: true, .image: false, .video: false, .file: false]
        XCTAssertEqual(FavoriteKind.allCases.count, 6)
        for kind in FavoriteKind.allCases {
            XCTAssertEqual(kind.isTextual, expected[kind], "isTextual for \(kind)")
        }
    }

    func testKindFilterMatchesEveryCombination() {
        // Case: each of the 5 filter chips against each of the 6 kinds (30 combinations).
        // Expected: all → everything; text → text+code; links → link; images → image; files → file+video.
        let table: [(KindFilter, Set<FavoriteKind>)] = [
            (.all, [.text, .link, .image, .video, .file, .code]),
            (.text, [.text, .code]),
            (.links, [.link]),
            (.images, [.image]),
            (.files, [.file, .video]),
        ]
        XCTAssertEqual(KindFilter.allCases, [.all, .text, .links, .images, .files])
        for (filter, matching) in table {
            for kind in FavoriteKind.allCases {
                XCTAssertEqual(filter.matches(kind), matching.contains(kind), "\(filter) matches \(kind)")
            }
        }
    }

    // MARK: Raw values (they are stored and sent between layers)

    func testEnumRawValuesAreStable() {
        // Case: every case of every string-backed enum.
        // Expected: the raw value is the case name written here (a rename would break stored data).
        XCTAssertEqual(FavoriteKind.allCases.map(\.rawValue), ["text", "link", "image", "video", "file", "code"])
        XCTAssertEqual(KindFilter.allCases.map(\.rawValue), ["all", "text", "links", "images", "files"])
        XCTAssertEqual([AssetLocalState.none, .local, .remote, .downloading].map(\.rawValue), ["none", "local", "remote", "downloading"])
        XCTAssertEqual([DeliveryState.onlyHere, .synced, .sending, .waiting, .conflict].map(\.rawValue),
                       ["onlyHere", "synced", "sending", "waiting", "conflict"])
        XCTAssertEqual([DeliveryCode.savedHere, .upToDate, .sending, .waitingForWiFi, .offline, .downloadsWhenOpened, .downloading,
                        .differentVersion, .notPaired, .paused, .updateRequired, .other].map(\.rawValue),
                       ["savedHere", "upToDate", "sending", "waitingForWiFi", "offline", "downloadsWhenOpened", "downloading",
                        "differentVersion", "notPaired", "paused", "updateRequired", "other"])
        XCTAssertEqual([DeviceKind.mac, .iphone, .ipad, .windows, .android, .other].map(\.rawValue),
                       ["mac", "iphone", "ipad", "windows", "android", "other"])
        XCTAssertEqual([MemberStatusCode.thisDevice, .upToDate, .sending, .waitingForNetwork, .paused, .offline, .updateRequired,
                        .receiving, .connected].map(\.rawValue),
                       ["thisDevice", "upToDate", "sending", "waitingForNetwork", "paused", "offline", "updateRequired", "receiving", "connected"])
        XCTAssertEqual([SyncPhase.noGroup, .paused, .offline, .waitingForWiFi, .idle, .syncing].map(\.rawValue),
                       ["noGroup", "paused", "offline", "waitingForWiFi", "idle", "syncing"])
    }

    func testEnumsFromRawValue() {
        // Case: valid, wrong-case and unknown raw strings.
        // Expected: only the exact raw value maps to a case; anything else is nil.
        XCTAssertEqual(FavoriteKind(rawValue: "video"), .video)
        XCTAssertNil(FavoriteKind(rawValue: "Video"))
        XCTAssertNil(FavoriteKind(rawValue: ""))
        XCTAssertNil(FavoriteKind(rawValue: "audio"))
        XCTAssertEqual(DeviceKind(rawValue: "ipad"), .ipad)
        XCTAssertNil(DeviceKind(rawValue: "iPad"))
        XCTAssertNil(DeviceKind(rawValue: "toaster"))
        XCTAssertEqual(AssetLocalState(rawValue: "none"), AssetLocalState.none)
        XCTAssertNil(DeliveryState(rawValue: "queued"))
        XCTAssertNil(SyncPhase(rawValue: "upToDate"))
    }

    func testCodableEnumsRoundTripAsStrings() throws {
        // Case: encode each Codable enum inside an array, decode it again.
        // Expected: JSON is the raw string; decoding gives back the same cases.
        func roundTrip<T: Codable & Equatable>(_ values: [T], json expected: String, file: StaticString = #filePath, line: UInt = #line) throws {
            let data = try JSONEncoder().encode(values)
            XCTAssertEqual(String(decoding: data, as: UTF8.self), expected, file: file, line: line)
            XCTAssertEqual(try JSONDecoder().decode([T].self, from: data), values, file: file, line: line)
        }
        try roundTrip([FavoriteKind.text, .link, .image, .video, .file, .code], json: #"["text","link","image","video","file","code"]"#)
        try roundTrip([AssetLocalState.none, .local, .remote, .downloading], json: #"["none","local","remote","downloading"]"#)
        try roundTrip([DeliveryState.onlyHere, .synced, .sending, .waiting, .conflict], json: #"["onlyHere","synced","sending","waiting","conflict"]"#)
        try roundTrip([DeliveryCode.savedHere, .notPaired, .other], json: #"["savedHere","notPaired","other"]"#)
        try roundTrip([DeviceKind.mac, .iphone, .ipad, .windows, .android, .other], json: #"["mac","iphone","ipad","windows","android","other"]"#)
        try roundTrip([MemberStatusCode.thisDevice, .waitingForNetwork, .connected], json: #"["thisDevice","waitingForNetwork","connected"]"#)
    }

    func testCodableEnumsRejectUnknownValues() {
        // Case: JSON with a value that is not a case (unknown word, wrong case, a number).
        // Expected: decoding throws DecodingError.dataCorrupted / typeMismatch instead of guessing.
        func assertFails<T: Decodable>(_ type: T.Type, _ json: String, file: StaticString = #filePath, line: UInt = #line) {
            XCTAssertThrowsError(try JSONDecoder().decode([T].self, from: Data(json.utf8)), json, file: file, line: line) { error in
                XCTAssertTrue(error is DecodingError, "\(error)", file: file, line: line)
            }
        }
        assertFails(FavoriteKind.self, #"["audio"]"#)
        assertFails(FavoriteKind.self, #"["TEXT"]"#)
        assertFails(FavoriteKind.self, "[1]")
        assertFails(DeviceKind.self, #"["watch"]"#)
        assertFails(DeliveryCode.self, #"[""]"#)
        assertFails(AssetLocalState.self, "[null]")
    }

    // MARK: Defaults

    func testFavoriteQueryDefaults() {
        // Case: FavoriteQuery() with no arguments.
        // Expected: no text, all collections, all kinds, offset 0, limit 200, not unsorted-only.
        let q = FavoriteQuery()
        XCTAssertEqual(q.text, "")
        XCTAssertNil(q.collectionId)
        XCTAssertEqual(q.kind, .all)
        XCTAssertEqual(q.offset, 0)
        XCTAssertEqual(q.limit, 200)
        XCTAssertFalse(q.unsortedOnly)
    }

    func testSettingsDefaults() {
        // Case: Settings() with no arguments.
        // Expected: the documented defaults (history on, 1 day, 500 MB, skip concealed, no
        // excluded apps, phone auto-download Always (-1), check clipboard on open, sync not paused,
        // clipboard shared with my devices, received files kept 30 minutes).
        let s = Settings()
        XCTAssertTrue(s.historyEnabled)
        XCTAssertEqual(s.historyRetentionDays, 1)
        XCTAssertEqual(s.historyCacheLimitMB, 500)
        XCTAssertTrue(s.skipConcealed)
        XCTAssertEqual(s.excludedApps, [])
        XCTAssertEqual(s.phoneAutoDownloadMB, -1)
        XCTAssertTrue(s.checkClipboardOnOpen)
        XCTAssertFalse(s.syncPaused)
        XCTAssertTrue(s.clipboardSync)
        XCTAssertEqual(s.clipFileMinutes, 30)
    }

    func testOptionalInitializerArgumentsDefault() {
        // Case: the initializers called without their optional trailing arguments.
        // Expected: CollectionInfo.team false; DeviceDelivery.code .other; HistoryClip.nameOnly false;
        // DeviceInfo statusCode nil, pendingChanges 0, no person; GroupState no short code / person,
        // isTeam false; PeerEndpoint.instanceName nil; FavoriteDetail team false and addedBy nil.
        XCTAssertFalse(CollectionInfo(id: "c", name: "n", parentId: nil, colorIndex: 0, count: 0).team)
        XCTAssertEqual(DeviceDelivery(deviceId: "d", deviceName: "n", deviceKind: .mac, isThisDevice: true, status: "s", ok: true).code, .other)
        let clip = HistoryClip(id: "h", kind: .text, text: "t", sourceApp: nil, copiedAt: Date(), byteSize: nil, storedAs: "",
                               pinned: false, sourceMissing: false, favorited: false)
        XCTAssertFalse(clip.nameOnly)
        // Clipboard between my devices: a clip made here has no origin device, received file or MIME type.
        XCTAssertNil(clip.fromDevice)
        XCTAssertNil(clip.receivedFile)
        XCTAssertNil(clip.mime)
        let d = DeviceInfo(id: "d", name: "n", kind: .mac, isThisDevice: true, online: true, status: "", favoriteCount: nil)
        XCTAssertNil(d.statusCode)
        XCTAssertEqual(d.pendingChanges, 0)
        XCTAssertNil(d.personId)
        XCTAssertNil(d.personName)
        let g = GroupState(hasGroup: true, members: [], passwordChangeRecommended: false, removedFromGroup: false)
        XCTAssertNil(g.shortCode)
        XCTAssertNil(g.myPersonId)
        XCTAssertNil(g.myPersonName)
        XCTAssertFalse(g.isTeam)
        XCTAssertNil(PeerEndpoint(host: "h", port: 1, name: "n", kind: .mac, shortCode: nil, groupTag: nil).instanceName)
        let detail = Self.detail()
        XCTAssertFalse(detail.team)
        XCTAssertNil(detail.addedBy)
    }

    // MARK: Identity

    func testIdentifiers() {
        // Case: the Identifiable types whose id is computed.
        // Expected: PeerEndpoint.id is "host:port"; DeviceDelivery.id is the device id;
        // FavoriteDetail.id is its summary's id.
        XCTAssertEqual(PeerEndpoint(host: "mac.local", port: 47_600, name: "Mac", kind: .mac, shortCode: nil, groupTag: nil).id, "mac.local:47600")
        XCTAssertEqual(PeerEndpoint(host: "", port: 0, name: "", kind: .other, shortCode: nil, groupTag: nil).id, ":0")
        XCTAssertEqual(PeerEndpoint(host: "fe80::1", port: 65_535, name: "", kind: .other, shortCode: nil, groupTag: nil).id, "fe80::1:65535")
        XCTAssertEqual(DeviceDelivery(deviceId: "dev-1", deviceName: "n", deviceKind: .mac, isThisDevice: false, status: "", ok: false).id, "dev-1")
        XCTAssertEqual(Self.detail(id: "fav-9").id, "fav-9")
    }

    func testPeerEndpointIdentityIgnoresNameButEqualityDoesNot() {
        // Case: two endpoints with the same host and port but different names / instance names.
        // Expected: same `id` (one row in a list), but not equal (a changed name is a change).
        let a = PeerEndpoint(host: "m.local", port: 1, name: "Mac", kind: .mac, shortCode: "AB12", groupTag: nil, instanceName: "i1")
        var b = a
        b.name = "MacBook"
        XCTAssertEqual(a.id, b.id)
        XCTAssertNotEqual(a, b)
        var c = a
        c.instanceName = "i2"
        XCTAssertEqual(a.id, c.id)
        XCTAssertNotEqual(a, c)
    }

    // MARK: Equality and hashing

    private func assertEveryFieldCounts<T: Hashable>(_ base: T, _ changes: [(String, (inout T) -> Void)],
                                                      file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertEqual(base, base, file: file, line: line)
        for (label, change) in changes {
            var other = base
            change(&other)
            XCTAssertNotEqual(base, other, "changing \(label) must make the values unequal", file: file, line: line)
            XCTAssertEqual(Set([base, other]).count, 2, "changing \(label) must give two set members", file: file, line: line)
        }
        let copy = base
        XCTAssertEqual(base.hashValue, copy.hashValue, file: file, line: line)
        XCTAssertEqual(Set([base, copy]).count, 1, file: file, line: line)
    }

    func testFavoriteSummaryEqualityUsesEveryField() {
        // Case: a summary and copies that differ in exactly one field (11 fields).
        // Expected: each copy is unequal to the original; an unchanged copy is equal and hashes the same.
        let date = Date(timeIntervalSince1970: 1_700_000_000)
        let base = FavoriteSummary(id: "f1", kind: .text, title: "T", subtitle: "S", collectionId: "c1", pinned: false, delivery: .synced,
                                   localState: .none, byteSize: 10, thumbnailURL: URL(string: "file:///t.png"), updatedAt: date)
        assertEveryFieldCounts(base, [
            ("id", { $0.id = "f2" }), ("kind", { $0.kind = .link }), ("title", { $0.title = "U" }), ("subtitle", { $0.subtitle = "V" }),
            ("collectionId", { $0.collectionId = nil }), ("pinned", { $0.pinned = true }), ("delivery", { $0.delivery = .waiting }),
            ("localState", { $0.localState = .local }), ("byteSize", { $0.byteSize = nil }), ("thumbnailURL", { $0.thumbnailURL = nil }),
            ("updatedAt", { $0.updatedAt = date.addingTimeInterval(1) }),
        ])
    }

    func testOtherValueTypesEqualityUsesEveryField() {
        // Case: one-field changes on the other shared structs.
        // Expected: every field takes part in == and hashing.
        let date = Date(timeIntervalSince1970: 1_700_000_000)
        assertEveryFieldCounts(CollectionInfo(id: "c", name: "n", parentId: nil, colorIndex: 1, count: 2, team: false), [
            ("id", { $0.id = "d" }), ("name", { $0.name = "m" }), ("parentId", { $0.parentId = "p" }), ("colorIndex", { $0.colorIndex = 2 }),
            ("count", { $0.count = 3 }), ("team", { $0.team = true }),
        ])
        assertEveryFieldCounts(TrashItem(id: "t", kind: .file, title: "x", deletedAt: date, daysLeft: 30), [
            ("id", { $0.id = "u" }), ("kind", { $0.kind = .image }), ("title", { $0.title = "y" }),
            ("deletedAt", { $0.deletedAt = date.addingTimeInterval(1) }), ("daysLeft", { $0.daysLeft = 29 }),
        ])
        assertEveryFieldCounts(SaveResult(favoriteId: "f", alreadyIn: nil), [
            ("favoriteId", { $0.favoriteId = "g" }), ("alreadyIn", { $0.alreadyIn = "Unsorted" }),
        ])
        assertEveryFieldCounts(HistoryClip(id: "h", kind: .text, text: "t", sourceApp: "Mail", copiedAt: date, byteSize: 1, storedAs: "s",
                                           pinned: false, sourceMissing: false, favorited: false, nameOnly: false), [
            ("id", { $0.id = "i" }), ("kind", { $0.kind = .code }), ("text", { $0.text = "u" }), ("sourceApp", { $0.sourceApp = nil }),
            ("copiedAt", { $0.copiedAt = date.addingTimeInterval(1) }), ("byteSize", { $0.byteSize = 2 }), ("storedAs", { $0.storedAs = "x" }),
            ("pinned", { $0.pinned = true }), ("sourceMissing", { $0.sourceMissing = true }), ("favorited", { $0.favorited = true }),
            ("nameOnly", { $0.nameOnly = true }),
        ])
        assertEveryFieldCounts(LibraryCounts(all: 1, unsorted: 0, byCollection: ["c": 1], history: 2, trash: 3), [
            ("all", { $0.all = 2 }), ("unsorted", { $0.unsorted = 1 }), ("byCollection", { $0.byCollection = [:] }),
            ("history", { $0.history = 0 }), ("trash", { $0.trash = 0 }),
        ])
        assertEveryFieldCounts(SyncStatus(phase: .idle, onlinePeers: 1, totalPeers: 2, pendingChanges: 3), [
            ("phase", { $0.phase = .syncing }), ("onlinePeers", { $0.onlinePeers = 0 }), ("totalPeers", { $0.totalPeers = 1 }),
            ("pendingChanges", { $0.pendingChanges = 0 }),
        ])
        assertEveryFieldCounts(StorageReport(favoritesBytes: 1, historyCacheBytes: 2, historyCacheLimitBytes: 3, trashBytes: 4, partialBytes: 5, databaseBytes: 6), [
            ("favoritesBytes", { $0.favoritesBytes = 0 }), ("historyCacheBytes", { $0.historyCacheBytes = 0 }),
            ("historyCacheLimitBytes", { $0.historyCacheLimitBytes = 0 }), ("trashBytes", { $0.trashBytes = 0 }),
            ("partialBytes", { $0.partialBytes = 0 }), ("databaseBytes", { $0.databaseBytes = 0 }),
        ])
        assertEveryFieldCounts(Settings(), [
            ("historyEnabled", { $0.historyEnabled = false }), ("historyRetentionDays", { $0.historyRetentionDays = 0 }),
            ("historyCacheLimitMB", { $0.historyCacheLimitMB = 200 }), ("skipConcealed", { $0.skipConcealed = false }),
            ("excludedApps", { $0.excludedApps = ["com.example"] }), ("phoneAutoDownloadMB", { $0.phoneAutoDownloadMB = 20 }),
            ("checkClipboardOnOpen", { $0.checkClipboardOnOpen = false }), ("syncPaused", { $0.syncPaused = true }),
            ("clipboardSync", { $0.clipboardSync = false }), ("clipFileMinutes", { $0.clipFileMinutes = 10 }),
        ])
        assertEveryFieldCounts(HistoryClip(id: "h", kind: .image, text: "a.png", sourceApp: nil, copiedAt: date, byteSize: 1, storedAs: "",
                                           pinned: false, sourceMissing: false, favorited: false, fromDevice: "Mac",
                                           receivedFile: ReceivedFile(requested: false, downloaded: false, expiresAt: date), mime: "image/png"), [
            ("fromDevice", { $0.fromDevice = nil }), ("mime", { $0.mime = "image/jpeg" }),
            ("receivedFile", { $0.receivedFile = nil }), ("receivedFile.requested", { $0.receivedFile?.requested = true }),
            ("receivedFile.downloaded", { $0.receivedFile?.downloaded = true }),
            ("receivedFile.expiresAt", { $0.receivedFile?.expiresAt = date.addingTimeInterval(60) }),
        ])
        assertEveryFieldCounts(Invite(code: "K7Q2-M9XD", myDevice: true, expiresAt: date, port: 47_600), [
            ("code", { $0.code = "AAAA-BBBB" }), ("myDevice", { $0.myDevice = false }),
            ("expiresAt", { $0.expiresAt = date.addingTimeInterval(1) }), ("port", { $0.port = nil }),
        ])
        assertEveryFieldCounts(ScannedInvite(host: "h", port: 1, code: "K7Q2-M9XD", myDevice: false), [
            ("host", { $0.host = "i" }), ("port", { $0.port = 2 }), ("code", { $0.code = "AAAA-BBBB" }), ("myDevice", { $0.myDevice = true }),
        ])
        assertEveryFieldCounts(DiscoveryInfo(serviceType: "_localpocket._tcp", instanceName: "i", port: 1, txt: ["v": "1"]), [
            ("serviceType", { $0.serviceType = "_x._tcp" }), ("instanceName", { $0.instanceName = "j" }), ("port", { $0.port = 2 }),
            ("txt", { $0.txt = ["v": "2"] }),
        ])
        assertEveryFieldCounts(DuplicateGroup(id: "g", favoriteIds: ["a", "b"], title: "t"), [
            ("id", { $0.id = "h" }), ("favoriteIds", { $0.favoriteIds = ["b", "a"] }), ("title", { $0.title = "u" }),
        ])
        assertEveryFieldCounts(DeviceInfo(id: "d", name: "n", kind: .mac, isThisDevice: false, online: true, status: "s", favoriteCount: 1,
                                          statusCode: .upToDate, pendingChanges: 0, personId: "p", personName: "Ann"), [
            ("id", { $0.id = "e" }), ("name", { $0.name = "m" }), ("kind", { $0.kind = .iphone }), ("isThisDevice", { $0.isThisDevice = true }),
            ("online", { $0.online = false }), ("status", { $0.status = "t" }), ("favoriteCount", { $0.favoriteCount = nil }),
            ("statusCode", { $0.statusCode = .sending }), ("pendingChanges", { $0.pendingChanges = 2 }), ("personId", { $0.personId = "q" }),
            ("personName", { $0.personName = nil }),
        ])
        let v = ConflictVersion(deviceName: "Mac", editedAt: date, text: "a")
        assertEveryFieldCounts(ConflictInfo(field: "body", a: v, b: v), [
            ("field", { $0.field = "title" }), ("a.text", { $0.a.text = "x" }), ("b.deviceName", { $0.b.deviceName = "iPhone" }),
            ("b.editedAt", { $0.b.editedAt = date.addingTimeInterval(1) }),
        ])
    }

    func testFavoriteQueryEquality() {
        // Case: queries that differ in one field.
        // Expected: unequal for each field; equal when nothing differs.
        let base = FavoriteQuery(text: "a", collectionId: "c", kind: .text, offset: 1, limit: 2, unsortedOnly: false)
        XCTAssertEqual(base, FavoriteQuery(text: "a", collectionId: "c", kind: .text, offset: 1, limit: 2, unsortedOnly: false))
        let changes: [(String, (inout FavoriteQuery) -> Void)] = [
            ("text", { $0.text = "b" }), ("collectionId", { $0.collectionId = nil }), ("kind", { $0.kind = .all }),
            ("offset", { $0.offset = 0 }), ("limit", { $0.limit = 3 }), ("unsortedOnly", { $0.unsortedOnly = true }),
        ]
        for (label, change) in changes {
            var other = base
            change(&other)
            XCTAssertNotEqual(base, other, label)
        }
    }

    func testJoinAsAndClipContentEquality() {
        // Case: enum values with associated data.
        // Expected: equal only when the case and its payload are the same.
        XCTAssertEqual(JoinAs.newPerson(name: "Ann"), .newPerson(name: "Ann"))
        XCTAssertNotEqual(JoinAs.newPerson(name: "Ann"), .newPerson(name: nil))
        XCTAssertNotEqual(JoinAs.newPerson(name: "K7Q2-M9XD"), .myDevice(code: "K7Q2-M9XD"))
        XCTAssertEqual(Set([JoinAs.myDevice(code: "A"), .myDevice(code: "A"), .myDevice(code: "B")]).count, 2)
        XCTAssertEqual(ClipContent.text("a"), .text("a"))
        XCTAssertNotEqual(ClipContent.text("a"), .text("b"))
        XCTAssertNotEqual(ClipContent.text("/tmp/a"), .file(URL(fileURLWithPath: "/tmp/a")))
        XCTAssertEqual(ClipContent.file(URL(fileURLWithPath: "/tmp/a")), .file(URL(fileURLWithPath: "/tmp/a")))
        XCTAssertNotEqual(ClipContent.unavailable, .text(""))
        XCTAssertEqual(ClipContent.unavailable, .unavailable)
    }

    func testCoreEventEquality() {
        // Case: every CoreEvent case, compared with itself and with a different payload.
        // Expected: equal only for the same case with the same payload.
        let same: [CoreEvent] = [
            .libraryChanged, .historyChanged, .membersChanged, .syncStatusChanged, .removedFromGroup,
            .itemArrived(id: "a", title: "t", fromDevice: "Mac"),
            .transferProgress(favoriteId: "a", done: 1, total: 2),
            .transferFinished(favoriteId: "a", ok: true),
            .transferPaused(favoriteId: "a", reason: .noSpace(neededBytes: 5)),
            .versionMismatch(deviceName: "Mac"),
        ]
        for (i, a) in same.enumerated() {
            for (j, b) in same.enumerated() {
                XCTAssertEqual(a == b, i == j, "\(a) vs \(b)")
            }
        }
        XCTAssertNotEqual(CoreEvent.itemArrived(id: "a", title: "t", fromDevice: "Mac"), .itemArrived(id: "a", title: "t", fromDevice: "iPhone"))
        XCTAssertNotEqual(CoreEvent.transferProgress(favoriteId: "a", done: 1, total: 2), .transferProgress(favoriteId: nil, done: 1, total: 2))
        XCTAssertNotEqual(CoreEvent.transferProgress(favoriteId: "a", done: 1, total: 2), .transferProgress(favoriteId: "a", done: 2, total: 2))
        XCTAssertNotEqual(CoreEvent.transferFinished(favoriteId: "a", ok: true), .transferFinished(favoriteId: "a", ok: false))
        XCTAssertNotEqual(CoreEvent.transferPaused(favoriteId: "a", reason: .noSpace(neededBytes: 5)), .transferPaused(favoriteId: "a", reason: .noSpace(neededBytes: 6)))
        XCTAssertNotEqual(CoreEvent.transferPaused(favoriteId: "a", reason: .networkNotAllowed), .transferPaused(favoriteId: "a", reason: .disconnected))
        XCTAssertNotEqual(CoreEvent.versionMismatch(deviceName: "Mac"), .versionMismatch(deviceName: "PC"))
    }

    // MARK: GroupState.people

    private func device(_ id: String, person: String?, name personName: String? = nil, this: Bool = false) -> DeviceInfo {
        DeviceInfo(id: id, name: id, kind: .mac, isThisDevice: this, online: true, status: "", favoriteCount: nil, personId: person, personName: personName)
    }

    func testPeopleEmptyGroup() {
        // Case: a group state without members.
        // Expected: no people.
        XCTAssertEqual(GroupState(hasGroup: false, members: [], passwordChangeRecommended: false, removedFromGroup: false).people, [])
    }

    func testPeopleSinglePersonWithTwoDevices() {
        // Case: my Mac and my iPhone, both with my person id "p2"; only the Mac carries the name.
        // Expected: one person "p2" named "Wen", isMe, with both devices in member order.
        let mac = device("mac", person: "p2", name: "Wen", this: true), phone = device("phone", person: "p2")
        let g = GroupState(hasGroup: true, members: [mac, phone], passwordChangeRecommended: false, removedFromGroup: false, myPersonId: "p2")
        XCTAssertEqual(g.people, [PersonGroup(id: "p2", name: "Wen", isMe: true, devices: [mac, phone])])
    }

    func testPeoplePutsMeFirstThenOthersByIdAndKeepsDeviceOrder() {
        // Case: members listed as p3's tablet, p1's phone, my Mac (p2), p1's Mac, my phone (p2).
        // Expected: people in the order p2 (me), p1, p3; each person's devices keep member order;
        // names come from the first device that has one; p3 has no name.
        let t3 = device("tab3", person: "p3"), ph1 = device("phone1", person: "p1"), mac2 = device("mac2", person: "p2", this: true)
        let mac1 = device("mac1", person: "p1", name: "Ann"), ph2 = device("phone2", person: "p2", name: "Wen")
        let g = GroupState(hasGroup: true, members: [t3, ph1, mac2, mac1, ph2], passwordChangeRecommended: false, removedFromGroup: false,
                           myPersonId: "p2", myPersonName: "Fallback", isTeam: true)
        XCTAssertEqual(g.people, [
            PersonGroup(id: "p2", name: "Wen", isMe: true, devices: [mac2, ph2]),
            PersonGroup(id: "p1", name: "Ann", isMe: false, devices: [ph1, mac1]),
            PersonGroup(id: "p3", name: nil, isMe: false, devices: [t3]),
        ])
    }

    func testPeopleDevicesWithoutPersonJoinMe() {
        // Case: my person id is "p2"; two members have no person id, one belongs to "p1".
        // Expected: the two id-less devices are grouped under me ("p2"); "p1" follows.
        let a = device("a", person: nil, this: true), b = device("b", person: nil), c = device("c", person: "p1")
        let g = GroupState(hasGroup: true, members: [c, a, b], passwordChangeRecommended: false, removedFromGroup: false, myPersonId: "p2", myPersonName: "Wen")
        XCTAssertEqual(g.people, [
            PersonGroup(id: "p2", name: "Wen", isMe: true, devices: [a, b]),
            PersonGroup(id: "p1", name: nil, isMe: false, devices: [c]),
        ])
    }

    func testPeopleWithoutAnyPersonIds() {
        // Case: an older group: nobody has a person id and myPersonId is nil.
        // Expected: one person with id "" that is me, named by myPersonName, holding all devices.
        let a = device("a", person: nil, this: true), b = device("b", person: nil)
        let g = GroupState(hasGroup: true, members: [a, b], passwordChangeRecommended: false, removedFromGroup: false, myPersonName: "Wen")
        XCTAssertEqual(g.people, [PersonGroup(id: "", name: "Wen", isMe: true, devices: [a, b])])
    }

    func testPeopleNameFallbackAppliesOnlyToMe() {
        // Case: no device carries a person name; myPersonName is "Wen"; another person "p9" exists.
        // Expected: I am named "Wen"; the other person has no name (my name is not borrowed).
        let mine = device("mine", person: "p2", this: true), theirs = device("theirs", person: "p9")
        let g = GroupState(hasGroup: true, members: [theirs, mine], passwordChangeRecommended: false, removedFromGroup: false, myPersonId: "p2", myPersonName: "Wen")
        XCTAssertEqual(g.people.map(\.name), ["Wen", nil])
        XCTAssertEqual(g.people.map(\.isMe), [true, false])
        XCTAssertEqual(g.people.map(\.id), ["p2", "p9"])
    }

    func testPeopleSortsOtherPeopleByIdWhenIAmNotListed() {
        // Case: myPersonId "p5" has no device in the list; members belong to "b", "a", "c".
        // Expected: people sorted by id: a, b, c; none is me.
        let g = GroupState(hasGroup: true, members: [device("1", person: "b"), device("2", person: "a"), device("3", person: "c")],
                           passwordChangeRecommended: false, removedFromGroup: false, myPersonId: "p5")
        XCTAssertEqual(g.people.map(\.id), ["a", "b", "c"])
        XCTAssertEqual(g.people.map(\.isMe), [false, false, false])
    }

    // MARK: Errors

    func testCoreErrorDescriptionsForEveryVariant() {
        // Case: every CoreError variant (no app catalog in unit tests, so English).
        // Expected: the exact user-facing sentence for each.
        let table: [(CoreError, String)] = [
            (.noSpace(neededBytes: 5_000_000), "Not enough free space. Free up \(sizeText(5_000_000)) and try again."),
            (.sourceMissing, "The original file is missing, so it can't be saved. Find the file and copy it again."),
            (.notFound, "This item no longer exists."),
            (.corrupt, "The file didn't pass its integrity check. It will be downloaded again."),
            (.wrongPassword(attemptsLeft: 4), "That password didn't work. 4 tries left before a short wait."),
            (.wrongPassword(attemptsLeft: 0), "That password didn't work. 0 tries left before a short wait."),
            (.wrongPassword(attemptsLeft: nil), "That password didn't work."),
            (.wrongDeviceCode, "That code didn't match. On your other device, open Devices, tap Add my device and type the code it shows."),
            (.versionMismatch, "Update FaveShare on all your devices to keep syncing."),
            (.notMember, "This device isn't in your sync group."),
            (.noGroup, "Set up your sync group first."),
            (.networkNotAllowed, "Sync waits for Wi-Fi. Nothing uses mobile data."),
            (.invalid("Write something first."), "Write something first."),
            (.invalid(""), ""),
            (.other("disk I/O error"), "disk I/O error"),
        ]
        for (error, text) in table {
            XCTAssertEqual(error.errorDescription, text, "\(error)")
            XCTAssertEqual((error as Error).localizedDescription, text, "localizedDescription of \(error)")
        }
    }

    func testTooManyAttemptsRoundsDownToMinutesWithAMinimumOfOne() {
        // Case: lockout seconds 0, 1, 59, 60, 119, 120, 300, 3600, and a negative value.
        // Expected: minutes = max(1, seconds / 60): 1, 1, 1, 1, 1, 2, 5, 60, 1.
        let table: [(Int, Int)] = [(0, 1), (1, 1), (59, 1), (60, 1), (119, 1), (120, 2), (300, 5), (3600, 60), (-30, 1)]
        for (seconds, minutes) in table {
            XCTAssertEqual(CoreError.tooManyAttempts(retryAfterSeconds: seconds).errorDescription,
                           "Too many tries. Wait \(minutes) minutes, then try again.", "\(seconds) s")
        }
    }

    func testCoreErrorEquality() {
        // Case: errors with and without payloads.
        // Expected: equal only for the same variant and payload.
        XCTAssertEqual(CoreError.notFound, .notFound)
        XCTAssertNotEqual(CoreError.notFound, .sourceMissing)
        XCTAssertEqual(CoreError.wrongPassword(attemptsLeft: 3), .wrongPassword(attemptsLeft: 3))
        XCTAssertNotEqual(CoreError.wrongPassword(attemptsLeft: 3), .wrongPassword(attemptsLeft: 2))
        XCTAssertNotEqual(CoreError.wrongPassword(attemptsLeft: nil), .wrongPassword(attemptsLeft: 0))
        XCTAssertNotEqual(CoreError.invalid("a"), .other("a"))
        XCTAssertNotEqual(CoreError.invalid("a"), .invalid("b"))
        XCTAssertEqual(CoreError.noSpace(neededBytes: 1), .noSpace(neededBytes: 1))
        XCTAssertNotEqual(CoreError.tooManyAttempts(retryAfterSeconds: 300), .tooManyAttempts(retryAfterSeconds: 600))
    }

    // MARK: Protocol defaults (LocalPocketCore extension)

    func testDefaultCountsAreDerivedFromListsHistoryAndTrash() async throws {
        // Case: a core without its own `counts()`: 3 favorites (2 in "c1", 1 unsorted), 2 clips, 1 trashed item.
        // Expected: all 3, unsorted 1, byCollection ["c1": 2], history 2, trash 1; the list is asked
        // for everything (limit Int.max) and the history with an empty search.
        let core = StubCore()
        func fav(_ id: String, _ coll: String?) -> FavoriteSummary {
            FavoriteSummary(id: id, kind: .text, title: id, subtitle: "", collectionId: coll, pinned: false, delivery: .onlyHere,
                            localState: .none, byteSize: nil, thumbnailURL: nil, updatedAt: Date(timeIntervalSince1970: 0))
        }
        func clip(_ id: String, _ kind: FavoriteKind) -> HistoryClip {
            HistoryClip(id: id, kind: kind, text: "text of \(id)", sourceApp: nil, copiedAt: Date(timeIntervalSince1970: 0), byteSize: nil,
                        storedAs: "", pinned: false, sourceMissing: false, favorited: false)
        }
        core.favs = [fav("a", "c1"), fav("b", "c1"), fav("c", nil)]
        core.clips = [clip("h1", .text), clip("h2", .image)]
        core.trashItems = [TrashItem(id: "t", kind: .text, title: "t", deletedAt: Date(timeIntervalSince1970: 0), daysLeft: 30)]
        let counts = try await core.counts()
        XCTAssertEqual(counts, LibraryCounts(all: 3, unsorted: 1, byCollection: ["c1": 2], history: 2, trash: 1))
        XCTAssertEqual(core.queries, [FavoriteQuery(limit: Int.max)])
        XCTAssertEqual(core.historySearches, [""])
    }

    func testDefaultCountsForAnEmptyCore() async throws {
        // Case: a core with nothing in it.
        // Expected: all zeros and no collection entries.
        let counts = try await StubCore().counts()
        XCTAssertEqual(counts, LibraryCounts(all: 0, unsorted: 0, byCollection: [:], history: 0, trash: 0))
    }

    func testDefaultClipContent() async throws {
        // Case: the default `clipContent` for a text clip, a link clip, an image clip and an unknown id.
        // Expected: .text(clip text) for textual kinds, .unavailable for files, CoreError.notFound for an unknown id.
        let core = StubCore()
        func clip(_ id: String, _ kind: FavoriteKind) -> HistoryClip {
            HistoryClip(id: id, kind: kind, text: "text of \(id)", sourceApp: nil, copiedAt: Date(timeIntervalSince1970: 0), byteSize: nil,
                        storedAs: "", pinned: false, sourceMissing: false, favorited: false)
        }
        core.clips = [clip("h1", .text), clip("h2", .link), clip("h3", .image), clip("h4", .code)]
        let text = try await core.clipContent(id: "h1")
        XCTAssertEqual(text, .text("text of h1"))
        let link = try await core.clipContent(id: "h2")
        XCTAssertEqual(link, .text("text of h2"))
        let image = try await core.clipContent(id: "h3")
        XCTAssertEqual(image, .unavailable)
        let code = try await core.clipContent(id: "h4")
        XCTAssertEqual(code, .text("text of h4"))
        await assertThrows(.notFound) { try await core.clipContent(id: "missing") }
    }

    func testDefaultCreateGroupPassesNoPersonName() async throws {
        // Case: the one-argument `createGroup(password:)` convenience.
        // Expected: it calls `createGroup(password:personName:)` once with a nil person name.
        let core = StubCore()
        try await core.createGroup(password: "harbor-maple-71")
        XCTAssertEqual(core.createdGroups, [["harbor-maple-71", nil]])
    }

    func testDefaultAddPeerDoesNothing() async throws {
        // Case: the default `addPeer` (cores that have no manual peers).
        // Expected: it returns without throwing and without touching the library.
        let core = StubCore()
        try await core.addPeer(host: "10.0.0.2", port: 47_600)
        XCTAssertEqual(core.queries, [])
        XCTAssertEqual(core.createdGroups.count, 0)
    }

    // MARK: Fixtures

    static func detail(id: String = "f1") -> FavoriteDetail {
        let s = FavoriteSummary(id: id, kind: .text, title: "T", subtitle: "S", collectionId: nil, pinned: false, delivery: .onlyHere,
                                localState: .none, byteSize: nil, thumbnailURL: nil, updatedAt: Date(timeIntervalSince1970: 0))
        return FavoriteDetail(summary: s, body: "B", notes: "", tags: [], filename: nil, mime: nil, info: nil, fileURL: nil, keepOffline: false,
                              createdAt: Date(timeIntervalSince1970: 0), originDeviceName: "Mac", deliveries: [], conflict: nil)
    }

    // MARK: Android and Windows device kinds

    func testHostOfAddressAsTyped() {
        // Case: addresses as the core reports them for "PeerInOtherGroup" ("host:port"), plus odd input.
        // Expected: IPv4 and names lose the port; bracketed IPv6 loses brackets and port; a bare host,
        // a bare IPv6 address (several colons) and an empty string come back unchanged.
        let rows: [(String, String)] = [
            ("172.168.21.41:52346", "172.168.21.41"),
            ("mac.local:7", "mac.local"),
            ("[fe80::1]:7", "fe80::1"),
            ("[::1]:52011", "::1"),
            ("192.168.1.5", "192.168.1.5"),
            ("fe80::1", "fe80::1"),
            ("", ""),
        ]
        for (given, want) in rows { XCTAssertEqual(CoreEvent.host(ofAddress: given), want, given) }
    }

    func testDeviceKindPhoneAndComputerForEveryKind() {
        // Case: every DeviceKind, including Android and Windows.
        // Expected: iPhone, iPad and Android are phones; Mac and Windows are computers; other is neither.
        let rows: [(DeviceKind, Bool, Bool)] = [(.mac, false, true), (.iphone, true, false), (.ipad, true, false),
                                                (.windows, false, true), (.android, true, false), (.other, false, false)]
        for (kind, phone, computer) in rows {
            XCTAssertEqual(kind.isPhone, phone, "isPhone \(kind)")
            XCTAssertEqual(kind.isComputer, computer, "isComputer \(kind)")
        }
    }

    func testDeviceKindRawValuesOfAndroidAndWindows() {
        // Case: the raw values Android and Windows devices use on the wire and in JSON.
        // Expected: "android" and "windows", decoding back to the same kind.
        XCTAssertEqual(DeviceKind.android.rawValue, "android")
        XCTAssertEqual(DeviceKind.windows.rawValue, "windows")
        XCTAssertEqual(DeviceKind(rawValue: "android"), .android)
        XCTAssertEqual(DeviceKind(rawValue: "windows"), .windows)
    }
}
