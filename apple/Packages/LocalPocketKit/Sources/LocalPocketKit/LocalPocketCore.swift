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
    /// `update` for an edit that took a while. `start` is the favorite as it was when the edit began:
    /// a title or text another device wrote since is kept as a conflict, not replaced.
    func saveEdit(from start: FavoriteDetail, title: String?, body: String?, notes: String?) async throws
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
    /// Share a collection (with its sub-collections and favorites) with the whole team, or make
    /// it "Only me" again, which withdraws it from teammates' devices.
    func setCollectionTeam(id: String, team: Bool) async throws
    /// `deleteContents == false` moves the favorites to Unsorted.
    func deleteCollection(id: String, deleteContents: Bool) async throws

    // MARK: Files on this device
    /// Start downloading a favorite's file (iPhone on-demand). Progress arrives as events.
    /// Returns the state right after the request: `.local` (or `.none` for text) means nothing will
    /// download, `.remote` / `.downloading` means progress and `transferFinished` follow.
    @discardableResult
    func ensureLocal(favoriteId: String) async throws -> AssetLocalState
    func setKeepOffline(favoriteId: String, keep: Bool) async throws
    /// URL of the complete local file, or nil if it is not on this device.
    func fileURL(favoriteId: String) async throws -> URL?

    // MARK: History (never synced)
    func history(search: String) async throws -> [HistoryClip]
    /// Returns the clip id, or nil if it was a repeat of the latest clip (its time is updated).
    @discardableResult func recordClip(_ clip: NewClip) async throws -> String?
    func favoriteFromHistory(clipId: String) async throws -> SaveResult
    /// "Save to collection…" from History, for one clip or a selection (`collectionId` nil =
    /// Unsorted; a Team collection shares them with the team). New favorites land in the
    /// collection; clips that are already favorites move there; images or files still on another
    /// device are skipped (`notDownloaded`). Throws only when the collection is gone.
    func saveClips(ids: [String], toCollection collectionId: String?) async throws -> SaveClipsResult
    /// The star turned off in History: the clip's favorite goes to Recently Deleted on every
    /// device that has it (a Team favorite leaves teammates' devices too), like Delete in
    /// Favorites. Returns its id for Undo (`restore(ids:)`), or nil when it was not a favorite.
    func unfavoriteClip(id: String) async throws -> String?
    func setClipPinned(id: String, pinned: Bool) async throws
    func removeClips(ids: [String]) async throws
    func clearHistory() async throws

    // MARK: Group and sync
    func groupState() async throws -> GroupState
    /// `personName`: what teammates will see for this person.
    func createGroup(password: String, personName: String?) async throws
    /// Join as a new person, or as another of my devices with the code my other device shows.
    func join(endpoint: PeerEndpoint, password: String, as joinAs: JoinAs) async throws
    /// A one-time "Add my device" code (valid 10 minutes). A device that joins through this one
    /// with it becomes another of this person's devices and gets their "Only me" favorites.
    func newDeviceCode() async throws -> String
    /// Set the name teammates see for this person.
    func setPersonName(_ name: String) async throws
    /// Leave the group on this device only (teammates see it removed; favorites stay).
    func leaveGroup() async throws
    /// Remove every device of a teammate (`personId` from `DeviceInfo.personId`).
    func removePerson(personId: String) async throws
    /// A one-time invite for a QR code: `myDevice` = "Add my device", else "Invite family".
    func newInvite(myDevice: Bool) async throws -> Invite
    /// Join with the invite code another device shows (scanned or typed), without the password.
    /// `name`: yours, if the invite makes you a new person.
    func joinWithInvite(endpoint: PeerEndpoint, code: String, name: String?) async throws
    /// Download an image or file copied on another of your devices (a tap in History).
    func downloadClip(id: String) async throws
    /// Stores a small JPEG preview (≤ 24 KB) of an image, video or file clip; your other devices
    /// get it with the clipboard offer and show it before downloading.
    func setClipThumbnail(id: String, jpeg: Data) async throws
    /// The preview of a clip (made here or received), if any.
    func clipThumbnail(id: String) async -> Data?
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

    // MARK: Added in contract v1.1 (default implementations below)
    /// Sidebar counts without listing rows.
    func counts() async throws -> LibraryCounts
    /// The content of a history clip, for copying it again.
    func clipContent(id: String) async throws -> ClipContent

    // MARK: Clipboard batches (docs/batch-clipboard.md; default implementations below)
    /// The received files of `ids` to put on the clipboard as one batch, in that order, each under
    /// its real name (unique within the batch). Text clips, clips not from another device and files
    /// not here are left out. Write them, then call `clipboardWritten(change:)`.
    func filesForClipboard(ids: [String]) async throws -> [ClipboardFile]
    /// For items that were just sent here: like `filesForClipboard`, but when the batch on the
    /// clipboard also came from sends within the last minute, the new files join it and the whole
    /// batch comes back (earlier files first), so items shared one at a time paste together.
    func filesForSentClipboard(ids: [String]) async throws -> [ClipboardFile]
    /// The newest batch is on the clipboard; `change` is the clipboard's change count right after.
    func clipboardWritten(change: Int) async
    /// The clipboard is at `change` (every change the app notices, and once at start). Another
    /// count than the batch's own write starts its 15-minute grace period.
    func clipboardChanged(change: Int) async
    /// Connect to a device by address (manual entry when Bonjour is blocked). Kept across restarts.
    func addPeer(host: String, port: UInt16) async throws

    // MARK: Nearby invites (1.1)
    /// Devices on this Wi-Fi that can be invited (FaveShare open there, not in this group).
    /// Re-query on `.nearbyChanged`.
    func nearbyDevices() async -> [NearbyDevice]
    /// Invite a nearby device; it must be online now. Returns once it shows the invitation; the
    /// answer arrives as `.inviteAnswered`. Without a group, one is made when it accepts.
    /// `mine`: "Add my device" (it becomes another of my devices and gets everything, Only me
    /// included); else it joins the shared group as a new person.
    func invite(nearbyId: String, mine: Bool) async throws -> OutgoingInvite
    /// Withdraw an invitation this device sent.
    func cancelInvite(id: UInt64) async
    /// The invitation waiting here, if any.
    func pendingInvite() async -> IncomingInvite?
    /// Accept or decline. Accepting a shared-group invitation moves my whole person to the
    /// inviter's shared group as a new person named `name` (leaving the shared group it was in; My
    /// devices stay linked); accepting "Add my device" makes this device the inviter's, leaving My
    /// devices and the shared group. Throws `.notFound` if it was withdrawn or timed out.
    func answerInvite(id: UInt64, accept: Bool, name: String?) async throws
    /// Leave the shared group with all of my devices; they stay linked (My devices).
    func leaveSharedGroup() async throws

    // MARK: Ask to join (1.2)
    /// Ask a nearby device (`canAskToJoin`) to let this person join its shared group as a new person
    /// named `name`. Returns once it shows the request; the answer arrives as `.joinRequestAnswered`.
    /// Joining moves my whole person (all my devices), like accepting a shared-group invitation.
    func askToJoin(nearbyId: String, name: String?) async throws -> OutgoingJoinRequest
    /// Withdraw a request this device sent.
    func cancelJoinRequest(id: UInt64) async
    /// The request waiting here for an answer, if any.
    func pendingJoinRequest() async -> IncomingJoinRequest?
    /// Accept (admit them as a new person) or decline.
    func answerJoinRequest(id: UInt64, accept: Bool) async throws

    // MARK: Send to … (1.3, docs/protocol-send.md)
    /// My other devices I can send to, computers first (never teammates). Empty without a group.
    func sendTargets() async throws -> [SendTarget]
    /// Sends `items` (at most 100) to one of `sendTargets()`. Throws when it can't be reached
    /// (or a file is gone: `.sourceMissing`); a "no" from it is `.refused`.
    func sendItems(to targetId: String, items: [SendItem], progress: SendProgressHandler?) async throws -> SendOutcome
    /// The secret kit the iPhone Share Extension sends with; nil without a group.
    func sendKit() async throws -> Data?

    // MARK: Computer clip → phone clipboard (1.3)
    /// Phones, on open: the clip just copied on one of my computers to put on the clipboard, or
    /// nil. A file not here yet starts downloading (`.downloading`): ask again on `.historyChanged`.
    func desktopClipForClipboard() async -> DesktopClip?
    /// After writing the clipboard (or showing the "too big" hint): never offer `id` again.
    func markDesktopClipApplied(id: String) async

    // MARK: Phone copy → computer clipboard (1.3)
    /// Computers, on every `.historyChanged`: the text, link or code just copied on one of my
    /// phones to put on the clipboard, or nil (rule in the core, `lp_store::phone_clip`). It is
    /// remembered as applied before it is returned: write it once, as FaveShare's own write.
    /// `localChangeMs`: when the app last noticed a clipboard change here that was not its own
    /// write (Unix ms), 0 when none since it started.
    func takePhoneClipForClipboard(localChangeMs: Int64) async -> HistoryClip?
}

public extension LocalPocketCore {
    func saveClips(ids: [String], toCollection collectionId: String?) async throws -> SaveClipsResult { throw CoreError.notFound }
    func unfavoriteClip(id: String) async throws -> String? { nil }
    func addPeer(host: String, port: UInt16) async throws {}
    func nearbyDevices() async -> [NearbyDevice] { [] }
    func invite(nearbyId: String, mine: Bool) async throws -> OutgoingInvite { throw CoreError.notFound }
    func cancelInvite(id: UInt64) async {}
    func pendingInvite() async -> IncomingInvite? { nil }
    func answerInvite(id: UInt64, accept: Bool, name: String?) async throws { throw CoreError.notFound }
    func leaveSharedGroup() async throws {}
    func askToJoin(nearbyId: String, name: String?) async throws -> OutgoingJoinRequest { throw CoreError.notFound }
    func cancelJoinRequest(id: UInt64) async {}
    func pendingJoinRequest() async -> IncomingJoinRequest? { nil }
    func answerJoinRequest(id: UInt64, accept: Bool) async throws { throw CoreError.notFound }
    func sendTargets() async throws -> [SendTarget] { [] }
    func sendItems(to targetId: String, items: [SendItem], progress: SendProgressHandler?) async throws -> SendOutcome {
        .refused(.notYourDevice, neededBytes: 0)
    }
    func sendKit() async throws -> Data? { nil }
    func desktopClipForClipboard() async -> DesktopClip? { nil }
    func markDesktopClipApplied(id: String) async {}
    func takePhoneClipForClipboard(localChangeMs: Int64) async -> HistoryClip? { nil }

    func createGroup(password: String) async throws {
        try await createGroup(password: password, personName: nil)
    }

    func counts() async throws -> LibraryCounts {
        let all = try await favorites(FavoriteQuery(limit: Int.max))
        var by: [String: Int] = [:]
        for f in all { if let c = f.collectionId { by[c, default: 0] += 1 } }
        let hist = try await history(search: "").count
        let tr = try await trash().count
        return LibraryCounts(all: all.count, unsorted: all.filter { $0.collectionId == nil }.count, byCollection: by, history: hist, trash: tr)
    }

    func clipContent(id: String) async throws -> ClipContent {
        guard let c = try await history(search: "").first(where: { $0.id == id }) else { throw CoreError.notFound }
        return c.kind.isTextual ? .text(c.text) : .unavailable
    }

    func filesForClipboard(ids: [String]) async throws -> [ClipboardFile] {
        let all = try await history(search: "")
        var out: [ClipboardFile] = []
        for id in ids {
            guard let c = all.first(where: { $0.id == id }), !c.kind.isTextual, c.fromDevice != nil else { continue }
            if case .file(let url) = try await clipContent(id: id) { out.append(ClipboardFile(clipId: id, url: url, named: true)) }
        }
        return out
    }
    func filesForSentClipboard(ids: [String]) async throws -> [ClipboardFile] { try await filesForClipboard(ids: ids) }
    func clipboardWritten(change: Int) async {}
    func clipboardChanged(change: Int) async {}
}
