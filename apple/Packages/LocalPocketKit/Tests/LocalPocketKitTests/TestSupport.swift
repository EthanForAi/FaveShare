import XCTest
@testable import LocalPocketKit

// Shared helpers for the LocalPocketKit tests.

/// Collects a core's events in arrival order. Create it right before the action under test: the
/// stream is registered synchronously, so every later event is captured and none before.
final class EventLog: @unchecked Sendable {
    private let lock = NSLock()
    private var items: [CoreEvent] = []
    private var task: Task<Void, Never>?

    init(_ core: any LocalPocketCore) {
        let stream = core.events()
        task = Task { [weak self] in
            for await e in stream { self?.append(e) }
        }
    }

    private func append(_ e: CoreEvent) { lock.withLock { items.append(e) } }
    var events: [CoreEvent] { lock.withLock { items } }
    func cancel() { task?.cancel() }
    deinit { task?.cancel() }

    /// Waits (with a deadline) until at least `count` events arrived, lets anything already
    /// emitted behind them drain, and returns everything seen.
    func settled(atLeast count: Int, timeout: TimeInterval = 5) async -> [CoreEvent] {
        _ = await eventually(timeout: timeout) { self.events.count >= count }
        for _ in 0..<50 { await Task.yield() }
        return events
    }
}

/// Polls `condition` until it holds or the deadline passes. Returns the final answer.
func eventually(timeout: TimeInterval = 5, _ condition: @escaping () async -> Bool) async -> Bool {
    let deadline = Date().addingTimeInterval(timeout)
    while Date() < deadline {
        if await condition() { return true }
        try? await Task.sleep(for: .milliseconds(5))
    }
    return await condition()
}

/// Asserts that `body` throws exactly `expected`.
func assertThrows<T>(_ expected: CoreError, _ label: String = "", file: StaticString = #filePath, line: UInt = #line,
                     _ body: () async throws -> T) async {
    do {
        let value = try await body()
        XCTFail("expected \(expected) but got \(value). \(label)", file: file, line: line)
    } catch let e as CoreError {
        XCTAssertEqual(e, expected, label, file: file, line: line)
    } catch {
        XCTFail("expected \(expected) but got \(error). \(label)", file: file, line: line)
    }
}

/// The system's file-size wording ("3 bytes", "2 KB"), as the cores use it in subtitles.
func sizeText(_ n: Int64) -> String { ByteCountFormatter.string(fromByteCount: n, countStyle: .file) }

/// Id of the n-th seeded favorite ("f" + 31 digits).
func seedId(_ n: Int) -> String { String(format: "f%031d", n) }

/// Seeded collection ids.
enum SeedCollection {
    static let sales = "c0000000000000000000000000000001"
    static let replies = "c0000000000000000000000000000002"
    static let images = "c0000000000000000000000000000003"
    static let snippets = "c0000000000000000000000000000004"
}

/// A unique temporary directory, removed by the returned cleanup.
func makeTempDir(_ name: String = "lp-kit") throws -> URL {
    let url = FileManager.default.temporaryDirectory.appendingPathComponent("\(name)-\(UUID().uuidString)", isDirectory: true)
    try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
    return url
}

/// Writes a file of `bytes` bytes (sparse above 1 MB, so large sizes cost no disk space).
@discardableResult
func makeFile(in dir: URL, named name: String, bytes: Int) throws -> URL {
    let url = dir.appendingPathComponent(name)
    if bytes > 1_048_576 {
        XCTAssertTrue(FileManager.default.createFile(atPath: url.path, contents: nil))
        let h = try FileHandle(forWritingTo: url)
        try h.truncate(atOffset: UInt64(bytes))
        try h.close()
    } else {
        try Data(repeating: 0x41, count: bytes).write(to: url)
    }
    return url
}

/// A `LocalPocketCore` that only implements the required methods, to reach the protocol's default
/// implementations (`counts`, `clipContent`, `addPeer`, `createGroup(password:)`).
final class StubCore: LocalPocketCore, @unchecked Sendable {
    let deviceId = "stub-device"
    let deviceName = "Stub"
    var favs: [FavoriteSummary] = []
    var clips: [HistoryClip] = []
    var trashItems: [TrashItem] = []
    var queries: [FavoriteQuery] = []
    var historySearches: [String] = []
    var createdGroups: [[String?]] = []

    func events() -> AsyncStream<CoreEvent> { AsyncStream { $0.finish() } }
    func favorites(_ query: FavoriteQuery) async throws -> [FavoriteSummary] { queries.append(query); return favs }
    func favorite(id: String) async throws -> FavoriteDetail { throw CoreError.notFound }
    func createText(title: String?, body: String, kind: FavoriteKind, collectionId: String?) async throws -> String { "" }
    func importFile(at url: URL, title: String?, collectionId: String?) async throws -> SaveResult { SaveResult(favoriteId: "", alreadyIn: nil) }
    func update(id: String, title: String?, body: String?, notes: String?) async throws {}
    func saveEdit(from start: FavoriteDetail, title: String?, body: String?, notes: String?) async throws {}
    func setTags(id: String, tags: [String]) async throws {}
    func move(ids: [String], toCollection collectionId: String?) async throws {}
    func setPinned(id: String, pinned: Bool) async throws {}
    func delete(ids: [String]) async throws {}
    func restore(ids: [String]) async throws {}
    func purge(ids: [String]) async throws {}
    func trash() async throws -> [TrashItem] { trashItems }
    func resolveConflict(favoriteId: String, choice: ConflictChoice) async throws {}
    func duplicateSuggestions() async throws -> [DuplicateGroup] { [] }
    func collections() async throws -> [CollectionInfo] { [] }
    func createCollection(name: String, parentId: String?) async throws -> String { "" }
    func renameCollection(id: String, name: String) async throws {}
    func setCollectionTeam(id: String, team: Bool) async throws {}
    func deleteCollection(id: String, deleteContents: Bool) async throws {}
    func ensureLocal(favoriteId: String) async throws -> AssetLocalState { .none }
    func setKeepOffline(favoriteId: String, keep: Bool) async throws {}
    func fileURL(favoriteId: String) async throws -> URL? { nil }
    func history(search: String) async throws -> [HistoryClip] { historySearches.append(search); return clips }
    func recordClip(_ clip: NewClip) async throws -> String? { nil }
    func favoriteFromHistory(clipId: String) async throws -> SaveResult { SaveResult(favoriteId: "", alreadyIn: nil) }
    func setClipPinned(id: String, pinned: Bool) async throws {}
    func removeClips(ids: [String]) async throws {}
    func clearHistory() async throws {}
    func groupState() async throws -> GroupState { GroupState(hasGroup: false, members: [], passwordChangeRecommended: false, removedFromGroup: false) }
    func createGroup(password: String, personName: String?) async throws { createdGroups.append([password, personName]) }
    func join(endpoint: PeerEndpoint, password: String, as joinAs: JoinAs) async throws {}
    func newDeviceCode() async throws -> String { "" }
    func setPersonName(_ name: String) async throws {}
    func leaveGroup() async throws {}
    func removePerson(personId: String) async throws {}
    func newInvite(myDevice: Bool) async throws -> Invite { throw CoreError.notFound }
    func joinWithInvite(endpoint: PeerEndpoint, code: String, name: String?) async throws {}
    func downloadClip(id: String) async throws {}
    func setClipThumbnail(id: String, jpeg: Data) async throws {}
    func clipThumbnail(id: String) async -> Data? { nil }
    func removeMember(deviceId: String) async throws {}
    func changePassword(_ newPassword: String) async throws {}
    func revealPassword() async throws -> String? { nil }
    func renameThisDevice(_ name: String) async throws {}
    func syncStatus() async -> SyncStatus { SyncStatus(phase: .noGroup, onlinePeers: 0, totalPeers: 0, pendingChanges: 0) }
    func syncNow() async {}
    func setNetworkAllowed(_ allowed: Bool) async {}
    func discoveryInfo() async -> DiscoveryInfo? { nil }
    func peersChanged(_ endpoints: [PeerEndpoint]) async {}
    func setForeground(_ foreground: Bool) async {}
    func settings() async -> Settings { Settings() }
    func updateSettings(_ s: Settings) async throws {}
    func storageReport() async throws -> StorageReport {
        StorageReport(favoritesBytes: 0, historyCacheBytes: 0, historyCacheLimitBytes: 0, trashBytes: 0, partialBytes: 0, databaseBytes: 0)
    }
    func runMaintenance() async throws {}
}
