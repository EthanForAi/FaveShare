import Foundation

/// Everything the apps need from the core.
///
/// Two implementations:
/// - `MockCore` (in this package): in-memory, seeded like the web prototype; two instances can be
///   linked with `MockCore.link(_:_:)` to simulate sync. Used for UI work, previews and UI tests.
/// - `RustCore` (added at integration): wraps the Rust core through UniFFI.
///
/// All methods may be called from any task. Lists are small pages; re-query after events.
public protocol LocalPocketCore: AnyObject, Sendable {
    /// This device's id and name.
    var deviceId: String { get }
    var deviceName: String { get }

    /// Core events. Each call returns a new stream; cancel the task to stop listening.
    func events() -> AsyncStream<CoreEvent>

    // MARK: Favorites
    func favorites(_ query: FavoriteQuery) async throws -> [FavoriteSummary]
    func favorite(id: String) async throws -> FavoriteDetail
    func createText(title: String?, body: String, kind: FavoriteKind, collectionId: String?) async throws -> String
    /// Copies the file into the asset store (streamed, hashed, de-duplicated).
    func importFile(at url: URL, title: String?, collectionId: String?) async throws -> SaveResult
    func update(id: String, title: String?, body: String?, notes: String?) async throws
    func setTags(id: String, tags: [String]) async throws
    func move(ids: [String], toCollection collectionId: String?) async throws
    func setPinned(id: String, pinned: Bool) async throws
    /// Moves to Recently Deleted on every group device.
    func delete(ids: [String]) async throws
    func restore(ids: [String]) async throws
    /// Permanently delete items that are already in Recently Deleted.
    func purge(ids: [String]) async throws
    func trash() async throws -> [TrashItem]
    func resolveConflict(favoriteId: String, choice: ConflictChoice) async throws
    func duplicateSuggestions() async throws -> [DuplicateGroup]

    // MARK: Collections
    func collections() async throws -> [CollectionInfo]
    func createCollection(name: String, parentId: String?) async throws -> String
    func renameCollection(id: String, name: String) async throws
    /// `deleteContents == false` moves the favorites to Unsorted.
    func deleteCollection(id: String, deleteContents: Bool) async throws

    // MARK: Files on this device
    /// Start downloading a favorite's file (iPhone on-demand). Progress arrives as events.
    func ensureLocal(favoriteId: String) async throws
    func setKeepOffline(favoriteId: String, keep: Bool) async throws
    /// URL of the complete local file, or nil if it is not on this device.
    func fileURL(favoriteId: String) async throws -> URL?

    // MARK: History (never synced)
    func history(search: String) async throws -> [HistoryClip]
    /// Returns the clip id, or nil if it was a repeat of the latest clip (its time is updated).
    @discardableResult func recordClip(_ clip: NewClip) async throws -> String?
    func favoriteFromHistory(clipId: String) async throws -> SaveResult
    func setClipPinned(id: String, pinned: Bool) async throws
    func removeClips(ids: [String]) async throws
    func clearHistory() async throws

    // MARK: Group and sync
    func groupState() async throws -> GroupState
    func createGroup(password: String) async throws
    func join(endpoint: PeerEndpoint, password: String) async throws
    func removeMember(deviceId: String) async throws
    func changePassword(_ newPassword: String) async throws
    /// The plain password, only on devices where it was typed.
    func revealPassword() async throws -> String?
    func renameThisDevice(_ name: String) async throws
    func syncStatus() async -> SyncStatus
    func syncNow() async
    /// From the platform network monitor: true on Wi-Fi (and Ethernet on Mac).
    func setNetworkAllowed(_ allowed: Bool) async
    /// What to advertise over Bonjour; nil while sync is not allowed.
    func discoveryInfo() async -> DiscoveryInfo?
    /// Bonjour results; the core decides which are group members and connects.
    func peersChanged(_ endpoints: [PeerEndpoint]) async
    /// The app moved to background / foreground (iPhone lifecycle).
    func setForeground(_ foreground: Bool) async

    // MARK: Settings and storage
    func settings() async -> Settings
    func updateSettings(_ s: Settings) async throws
    func storageReport() async throws -> StorageReport
    /// Run cleanup now (history retention, cache cap, trash purge, orphaned temp files).
    func runMaintenance() async throws
}
