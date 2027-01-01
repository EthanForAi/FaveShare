import Foundation
import LocalPocketKit
import LocalPocketCoreFFI

/// `LocalPocketCore` backed by the Rust core (`lp-ffi` → `lp-node`).
///
///     let core = try RustCore.make(dataDirectory: dir, deviceName: "Studio Mac", kind: .mac)
///
/// One instance per process and data directory; keep it for the app's lifetime. Every method may
/// be called from any task. Errors are `CoreError`. Events from the core arrive on the core's event
/// thread and are fanned out to every `events()` stream.
public final class RustCore: LocalPocketCore, @unchecked Sendable {
    /// Storage and sync policy: the Mac keeps full copies; the iPhone downloads large files on
    /// demand and winds sync down in the background.
    public enum Profile: Sendable { case desktop, phone }

    /// Less common start options.
    public struct Options: Sendable {
        /// Whether sync may use the network at start (`SyncCoordinator` updates it). Default:
        /// true on the Mac, false on iPhone/iPad until the network monitor reports Wi-Fi.
        public var networkAllowed: Bool?
        /// Fixed TCP port; nil = any free port (advertised through `discoveryInfo()`).
        public var listenPort: UInt16?
        /// Generate thumbnails for files saved on this device (QuickLook).
        public var thumbnails: Bool
        /// Tests only: insecure fast password hashing, short back-offs, loopback listener.
        public var testMode: Bool
        /// The model nearby devices see before joining ("iPhone 17") instead of the generic
        /// "iPhone". Never the user's device name.
        public var modelName: String?

        public init(networkAllowed: Bool? = nil, listenPort: UInt16? = nil, thumbnails: Bool = true, testMode: Bool = false,
                    modelName: String? = nil) {
            self.networkAllowed = networkAllowed
            self.listenPort = listenPort
            self.thumbnails = thumbnails
            self.testMode = testMode
            self.modelName = modelName
        }
    }

    public let deviceId: String
    public var deviceName: String { node.deviceName() }
    public let deviceKind: DeviceKind
    public let dataDirectory: URL
    /// The FFI object, for calls `LocalPocketCore` does not cover (static peers, collection
    /// colors, thumbnails).
    public let node: LocalPocketNode

    private let hub: EventHub
    private let named: NamedFiles
    let thumbnails: ThumbnailService?

    private init(node: LocalPocketNode, hub: EventHub, kind: DeviceKind, dataDirectory: URL, thumbnails: Bool) {
        self.node = node
        self.hub = hub
        self.deviceKind = kind
        self.deviceId = node.deviceId()
        self.dataDirectory = dataDirectory
        self.named = NamedFiles(dataDirectory: dataDirectory)
        self.thumbnails = thumbnails ? ThumbnailService(node: node, dataDirectory: dataDirectory) : nil
    }

    /// Opens (creating if needed) the core in `dataDirectory` and starts it.
    ///
    /// - Mac: `~/Library/Application Support/LocalPocket` (see `defaultDataDirectory()`).
    /// - iPhone: a folder in the App Group container, so the Share Extension's `inbox/` is next to
    ///   it: `AppGroup.shared().root.appendingPathComponent("LocalPocket")`.
    /// - `secrets`: defaults to the Keychain (`KeychainSecretStore`).
    public static func make(dataDirectory: URL, deviceName: String, kind: DeviceKind, profile: Profile? = nil,
                            secrets: (any FfiSecretStore)? = nil, options: Options = Options()) throws -> RustCore {
        let fm = FileManager.default
        do {
            try fm.createDirectory(at: dataDirectory, withIntermediateDirectories: true)
        } catch {
            throw CoreError.other(CoreText.f("Can't create the data folder: %@", error.localizedDescription))
        }
        #if os(iOS)
        // Sync must be able to finish in the background after the first unlock (architecture §5.1).
        try? fm.setAttributes([.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication], ofItemAtPath: dataDirectory.path)
        #endif
        let isPhone = kind.isPhone
        let profile = profile ?? (isPhone ? .phone : .desktop)
        let config = FfiNodeConfig(dataDir: dataDirectory.path, deviceName: deviceName, deviceKind: Map.ffiDeviceKind(kind),
                                   profile: profile == .phone ? .phone : .desktop, listenPort: options.listenPort,
                                   networkAllowed: options.networkAllowed ?? !isPhone, testMode: options.testMode)
        let hub = EventHub()
        let node: LocalPocketNode
        do {
            node = try LocalPocketNode.start(config: config, secrets: secrets ?? KeychainSecretStore(), listener: hub)
        } catch let e as FfiError {
            throw CoreError(e)
        }
        if let model = options.modelName { node.setModelName(model: model) }
        let core = RustCore(node: node, hub: hub, kind: kind, dataDirectory: dataDirectory, thumbnails: options.thumbnails)
        core.named.clean(olderThan: 0)
        core.thumbnails?.scheduleBackfill()
        return core
    }

    /// `~/Library/Application Support/LocalPocket` (sandboxed apps: inside their container).
    public static func defaultDataDirectory() -> URL {
        let base = (try? FileManager.default.url(for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true))
            ?? FileManager.default.temporaryDirectory
        return base.appendingPathComponent("LocalPocket", isDirectory: true)
    }

    /// Stops sync cleanly (sessions say goodbye) and the core. Later calls fail.
    public func shutdown() async {
        await thumbnails?.waitIdle()
        await node.shutdown()
        hub.finishAll()
    }

    /// Waits until queued thumbnail work is done (tests, before quitting).
    public func waitForThumbnails() async {
        await thumbnails?.waitIdle()
    }

    // MARK: Events

    public func events() -> AsyncStream<CoreEvent> { hub.stream() }

    private func emit(_ e: CoreEvent...) { hub.yield(e) }

    // MARK: Favorites

    public func favorites(_ q: FavoriteQuery) async throws -> [FavoriteSummary] {
        let query = FfiFavoriteQuery(text: q.text, collectionId: q.collectionId, unsortedOnly: q.unsortedOnly, kind: Map.kindFilter(q.kind),
                                     offset: UInt32(clamping: max(0, q.offset)), limit: UInt32(clamping: max(0, q.limit)))
        return try await ffi { try await node.favorites(query: query) }.map(Map.summary)
    }

    public func favorite(id: String) async throws -> FavoriteDetail {
        let d = try await ffi { try await node.favorite(id: id) }
        let url = d.filePath.map { named.url(favoriteId: d.summary.id, assetPath: $0, filename: d.summary.filename) }
        return Map.detail(d, fileURL: url)
    }

    public func createText(title: String?, body: String, kind: FavoriteKind, collectionId: String?) async throws -> String {
        guard kind.isTextual else { throw CoreError.invalid(CoreText.l("Only text, links and code can be typed in.")) }
        guard !body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw CoreError.invalid(kind == .link ? CoreText.l("Add a link first.") : CoreText.l("Write something first."))
        }
        return try await ffi { try await node.createText(kind: Map.ffiKind(kind), title: title, body: body, collectionId: collectionId) }
    }

    public func importFile(at url: URL, title: String?, collectionId: String?) async throws -> SaveResult {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let r = try await ffi { try await node.importFile(path: url.path, title: title, collectionId: collectionId) }
        // Also for bytes saved before: the core gives a repeat the thumbnail its twin has, and
        // `generate` skips it then; a twin without one (2026-12-13) gets one made here.
        thumbnails?.schedule(favoriteId: r.favoriteId)
        return Map.save(r)
    }

    public func update(id: String, title: String?, body: String?, notes: String?) async throws {
        try await refuseBlankLink(id: id, body: body)
        try await ffi { try await node.update(id: id, title: title, body: body, notes: notes) }
    }

    public func saveEdit(from start: FavoriteDetail, title: String?, body: String?, notes: String?) async throws {
        try await refuseBlankLink(id: start.id, body: body)
        try await ffi {
            try await node.saveEdit(id: start.id, title: title, body: body, notes: notes,
                                    seenTitle: start.shownTitles, seenBody: start.shownBodies)
        }
    }

    /// The core refuses a blank body with one wording; links get their own, as in `createText`.
    private func refuseBlankLink(id: String, body: String?) async throws {
        if let body, body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
           let d = try? await node.favorite(id: id), d.summary.kind == .link {
            throw CoreError.invalid(CoreText.l("Add a link first."))
        }
    }

    public func setTags(id: String, tags: [String]) async throws {
        try await ffi { try await node.setTags(id: id, tags: tags) }
    }

    public func move(ids: [String], toCollection collectionId: String?) async throws {
        try await ffi { try await node.moveFavorites(ids: ids, collectionId: collectionId) }
    }

    public func setPinned(id: String, pinned: Bool) async throws {
        try await ffi { try await node.setPinned(id: id, pinned: pinned) }
    }

    public func delete(ids: [String]) async throws {
        try await ffi { try await node.delete(ids: ids) }
    }

    public func restore(ids: [String]) async throws {
        try await ffi { try await node.restore(ids: ids) }
    }

    public func purge(ids: [String]) async throws {
        try await ffi { try await node.purge(ids: ids) }
    }

    public func trash() async throws -> [TrashItem] {
        try await ffi { try await node.trash() }.map(Map.trash)
    }

    public func resolveConflict(favoriteId: String, choice: ConflictChoice) async throws {
        let c: FfiConflictChoice
        switch choice {
        case .a: c = .a
        case .b: c = .b
        case .keepBoth: c = .keepBoth
        }
        _ = try await ffi { try await node.resolveConflict(id: favoriteId, choice: c) }
    }

    public func duplicateSuggestions() async throws -> [DuplicateGroup] {
        try await ffi { try await node.duplicateSuggestions() }.map { DuplicateGroup(id: $0.key, favoriteIds: $0.favoriteIds, title: $0.title) }
    }

    // MARK: Collections

    public func collections() async throws -> [CollectionInfo] {
        try await ffi { try await node.collections() }.map(Map.collection)
    }

    public func createCollection(name: String, parentId: String?) async throws -> String {
        try await ffi { try await node.createCollection(name: name, parentId: parentId) }
    }

    public func renameCollection(id: String, name: String) async throws {
        try await ffi { try await node.renameCollection(id: id, name: name) }
    }

    public func setCollectionTeam(id: String, team: Bool) async throws {
        try await ffi { try await node.setCollectionTeam(id: id, team: team) }
    }

    public func deleteCollection(id: String, deleteContents: Bool) async throws {
        try await ffi { try await node.deleteCollection(id: id, deleteContents: deleteContents) }
    }

    // MARK: Files on this device

    @discardableResult
    public func ensureLocal(favoriteId: String) async throws -> AssetLocalState {
        let state = try await ffi { try await node.ensureLocal(id: favoriteId) }
        switch state {
        case .local: return .local
        case .none: return .none
        case .remote, .downloading:
            // Requested either way; say so when it has to wait for Wi-Fi.
            if (try? await node.syncStatus())?.phase == .waitingForNetwork { throw CoreError.networkNotAllowed }
            return state == .remote ? .remote : .downloading
        }
    }

    public func setKeepOffline(favoriteId: String, keep: Bool) async throws {
        try await ffi { try await node.setKeepOffline(id: favoriteId, keep: keep) }
    }

    /// The complete local file under its original name (a hard link to the stored asset), or nil.
    public func fileURL(favoriteId: String) async throws -> URL? {
        guard let path = try await ffi({ try await node.filePath(id: favoriteId) }) else { return nil }
        let d = try? await node.favorite(id: favoriteId)
        return named.url(favoriteId: favoriteId, assetPath: path, filename: d?.summary.filename)
    }

    // MARK: History

    /// History (pinned first, then newest). Returns at most 5,000 clips; the contract has no paging.
    public func history(search: String) async throws -> [HistoryClip] {
        try await ffi { try await node.history(search: search, offset: 0, limit: 5000) }.map(Map.clip)
    }

    @discardableResult
    public func recordClip(_ clip: NewClip) async throws -> String? {
        try await ffi { try await node.recordClip(clip: Map.newClip(clip)) }
    }

    /// Saves a clip as a favorite. File clips: the bookmark is resolved here (security scope held
    /// during the import) and the core imports the resolved file; a bookmark that no longer
    /// resolves falls back to the recorded path, and a missing file throws `.sourceMissing`.
    public func favoriteFromHistory(clipId: String) async throws -> SaveResult {
        let content = try await ffi { try await node.clipContent(id: clipId) }
        var resolved: URL?
        if case .reference(_, let bookmark) = content, let bookmark {
            resolved = Bookmarks.resolve(bookmark)
        }
        let scoped = resolved?.startAccessingSecurityScopedResource() ?? false
        defer { if scoped { resolved?.stopAccessingSecurityScopedResource() } }
        let r = try await ffi { try await node.favoriteFromHistory(clipId: clipId, resolvedPath: resolved?.path) }
        // Also for bytes saved before: the core gives a repeat the thumbnail its twin has, and
        // `generate` skips it then; a twin without one (2026-12-13) gets one made here.
        thumbnails?.schedule(favoriteId: r.favoriteId)
        return Map.save(r)
    }

    /// "Save to collection…": file clips' bookmarks are resolved here and their security scopes
    /// held for the whole call (as for the star); the core does the rest per clip.
    public func saveClips(ids: [String], toCollection collectionId: String?) async throws -> SaveClipsResult {
        var items: [FfiClipToSave] = []
        var scoped: [URL] = []
        defer { scoped.forEach { $0.stopAccessingSecurityScopedResource() } }
        for id in ids {
            var resolved: URL?
            if case .reference(_, let bookmark)? = try? await ffi({ try await node.clipContent(id: id) }), let bookmark {
                resolved = Bookmarks.resolve(bookmark)
            }
            if let u = resolved, u.startAccessingSecurityScopedResource() { scoped.append(u) }
            items.append(FfiClipToSave(clipId: id, resolvedPath: resolved?.path))
        }
        let out = try await ffi { try await node.saveClipsToCollection(clips: items, collectionId: collectionId) }
        for o in out { if case .saved(let s) = o.outcome { thumbnails?.schedule(favoriteId: s.favoriteId) } }
        return Map.saveClips(out)
    }

    public func unfavoriteClip(id: String) async throws -> String? {
        try await ffi { try await node.unfavoriteClip(clipId: id) }
    }

    public func setClipPinned(id: String, pinned: Bool) async throws {
        try await ffi { try await node.setClipPinned(id: id, pinned: pinned) }
    }

    public func removeClips(ids: [String]) async throws {
        _ = try await ffi { try await node.removeClips(ids: ids) }
    }

    public func clearHistory() async throws {
        _ = try await ffi { try await node.clearHistory() }
    }

    public func clipContent(id: String) async throws -> ClipContent {
        switch try await ffi({ try await node.clipContent(id: id) }) {
        case .text(let t): return .text(t)
        case .file(let p): return .file(URL(fileURLWithPath: p))
        case .reference(let path, let bookmark):
            if let bookmark, let url = Bookmarks.resolve(bookmark) { Bookmarks.keepAccess(url); return .file(url) }
            if FileManager.default.fileExists(atPath: path) { return .file(URL(fileURLWithPath: path)) }
            try? await node.markClipSourceMissing(id: id, missing: true)
            return .unavailable
        case .unavailable: return .unavailable
        }
    }

    public func filesForClipboard(ids: [String]) async throws -> [ClipboardFile] {
        try await ffi { try await node.filesForClipboard(ids: ids) }
            .map { ClipboardFile(clipId: $0.clipId, url: URL(fileURLWithPath: $0.path), named: $0.named) }
    }

    public func filesForSentClipboard(ids: [String]) async throws -> [ClipboardFile] {
        try await ffi { try await node.filesForSentClipboard(ids: ids) }
            .map { ClipboardFile(clipId: $0.clipId, url: URL(fileURLWithPath: $0.path), named: $0.named) }
    }

    public func clipboardWritten(change: Int) async {
        try? await node.clipboardWritten(change: Int64(change))
    }

    public func clipboardChanged(change: Int) async {
        try? await node.clipboardChanged(change: Int64(change))
    }

    // MARK: Group and sync

    public func groupState() async throws -> GroupState {
        let g = try await ffi { try await node.groupState() }
        let all = (try? await node.counts()).map { Int(clamping: $0.all) }
        var members = g.members.filter { $0.isThisDevice || !$0.removed }.map { m in
            DeviceInfo(id: m.deviceId, name: m.name, kind: Map.deviceKind(m.kind), isThisDevice: m.isThisDevice,
                       online: m.isThisDevice || m.online, status: Map.memberStatus(m), favoriteCount: m.isThisDevice ? all : nil,
                       statusCode: Map.memberStatusCode(m), pendingChanges: Int(clamping: m.pendingChanges),
                       personId: m.personId, personName: m.personName)
        }
        if !members.contains(where: \.isThisDevice) {
            members.insert(DeviceInfo(id: deviceId, name: g.thisName, kind: deviceKind, isThisDevice: true, online: true,
                                      status: CoreText.thisDevice, favoriteCount: all, statusCode: .thisDevice,
                                      personId: g.myPersonId, personName: g.myPersonName), at: 0)
        }
        // The core's autoPassword describes My devices only. A device that is only in a shared group (it was
        // invited, or invited someone, before linking a device of its own) has no My devices yet, so there is
        // no password of its own to show, type or change either: "Add my device" makes them with a random one.
        let noOwnPassword = g.autoPassword || (g.inShared && g.epoch == nil)
        return GroupState(hasGroup: g.inGroup && !g.removed, members: members,
                          passwordChangeRecommended: g.passwordChangeRecommended && !noOwnPassword, removedFromGroup: g.removed,
                          shortCode: g.shortCode, myPersonId: g.myPersonId, myPersonName: g.myPersonName, isTeam: g.isTeam,
                          autoPassword: noOwnPassword, inShared: g.inShared)
    }

    public func createGroup(password: String, personName: String?) async throws {
        try await ffi { try await node.createGroup(password: password, personName: personName) }
        emit(.membersChanged, .syncStatusChanged)
    }

    public func newDeviceCode() async throws -> String {
        try await ffi { try node.newDeviceCode() }
    }

    public func leaveGroup() async throws {
        try await ffi { try await node.leaveGroup() }
        emit(.membersChanged, .syncStatusChanged)
    }

    public func removePerson(personId: String) async throws {
        _ = try await ffi { try await node.removePerson(personId: personId) }
        emit(.membersChanged, .syncStatusChanged)
    }

    // MARK: Nearby invites

    public func nearbyDevices() async -> [NearbyDevice] {
        node.nearbyDevices().map(Map.nearby)
    }

    public func invite(nearbyId: String, mine: Bool) async throws -> OutgoingInvite {
        do {
            let o = try await node.invite(nearbyId: nearbyId, mine: mine)
            return OutgoingInvite(id: o.id, number: Int(o.number))
        } catch let e as FfiError {
            switch e {
            case .Io, .Closed, .Timeout, .NotFound:
                throw CoreError.other(CoreText.l("Couldn't reach that device. Make sure FaveShare is open on it and it is on the same Wi-Fi."))
            default: throw CoreError(e)
            }
        }
    }

    public func cancelInvite(id: UInt64) async {
        node.cancelInvite(id: id)
    }

    public func pendingInvite() async -> IncomingInvite? {
        node.pendingInvite().map(Map.incoming)
    }

    public func answerInvite(id: UInt64, accept: Bool, name: String?) async throws {
        do {
            _ = try await node.answerInvite(id: id, accept: accept, name: name)
        } catch let e as FfiError {
            switch e {
            case .NotFound:
                throw CoreError.other(CoreText.l("The invitation is no longer open. Ask them to invite you again."))
            case .Io, .Closed, .Timeout, .Protocol:
                throw CoreError.other(CoreText.l("Couldn't join. Make sure both devices are on the same Wi-Fi and try again."))
            default: throw CoreError(e)
            }
        }
        if accept { emit(.membersChanged, .syncStatusChanged, .libraryChanged, .nearbyChanged) }
    }

    // MARK: Ask to join

    public func askToJoin(nearbyId: String, name: String?) async throws -> OutgoingJoinRequest {
        do {
            let o = try await node.askToJoin(nearbyId: nearbyId, name: name)
            return OutgoingJoinRequest(id: o.id, number: Int(o.number))
        } catch let e as FfiError {
            switch e {
            // Gone, unreachable, or an older FaveShare that does not know the request.
            case .Io, .Closed, .Timeout, .NotFound, .Protocol, .Invalid:
                throw CoreError.other(CoreText.l("Couldn't reach that device. Make sure FaveShare is open on it and it is on the same Wi-Fi."))
            default: throw CoreError(e)
            }
        }
    }

    public func cancelJoinRequest(id: UInt64) async {
        node.cancelJoinRequest(id: id)
    }

    public func pendingJoinRequest() async -> IncomingJoinRequest? {
        node.pendingJoinRequest().map(Map.incomingJoin)
    }

    public func answerJoinRequest(id: UInt64, accept: Bool) async throws {
        // NotFound (withdrawn or timed out) maps to `.notFound`, as MockCore throws.
        try await ffi { try await node.answerJoinRequest(id: id, accept: accept) }
        if accept { emit(.membersChanged, .syncStatusChanged, .nearbyChanged) }
    }

    public func leaveSharedGroup() async throws {
        try await ffi { try await node.leaveShared() }
        emit(.membersChanged, .syncStatusChanged, .nearbyChanged)
    }

    public func newInvite(myDevice: Bool) async throws -> Invite {
        let i = try await ffi { try node.newInvite(myDevice: myDevice) }
        return Invite(code: i.code, myDevice: i.myDevice, expiresAt: Map.date(i.expiresMs), port: i.port)
    }

    public func joinWithInvite(endpoint: PeerEndpoint, code: String, name: String?) async throws {
        do {
            _ = try await node.joinWithInvite(host: endpoint.host, port: endpoint.port, code: code, name: name)
        } catch let e as FfiError {
            switch e {
            case .Io, .Closed, .Timeout:
                throw CoreError.other(CoreText.l("Couldn't reach that device. Make sure it is on the same Wi-Fi and FaveShare is open on it."))
            default: throw CoreError(e)
            }
        }
        emit(.membersChanged, .syncStatusChanged, .libraryChanged)
    }

    public func setClipThumbnail(id: String, jpeg: Data) async throws {
        try await ffi { try await node.setClipThumbnail(id: id, jpeg: jpeg) }
    }

    public func clipThumbnail(id: String) async -> Data? {
        (try? await node.clipThumbnail(id: id)) ?? nil
    }

    public func downloadClip(id: String) async throws {
        try await ffi { try await node.downloadClip(id: id) }
        emit(.historyChanged)
    }

    public func setPersonName(_ name: String) async throws {
        try await ffi { try await node.setPersonName(name: name) }
        emit(.membersChanged)
    }

    public func join(endpoint: PeerEndpoint, password: String, as joinAs: JoinAs) async throws {
        let ffiAs: FfiJoinAs
        switch joinAs {
        case .newPerson(let name): ffiAs = .newPerson(name: name)
        case .myDevice(let code): ffiAs = .myDevice(code: code)
        }
        do {
            _ = try await node.join(host: endpoint.host, port: endpoint.port, password: password, joinAs: ffiAs)
        } catch let e as FfiError {
            switch e {
            case .Io, .Closed, .Timeout:
                throw CoreError.other(CoreText.l("Couldn't reach that device. Make sure it is on the same Wi-Fi and FaveShare is open on it."))
            default: throw CoreError(e)
            }
        }
        emit(.membersChanged, .syncStatusChanged, .libraryChanged)
    }

    public func removeMember(deviceId: String) async throws {
        try await ffi { try await node.removeMember(deviceId: deviceId) }
        emit(.membersChanged, .syncStatusChanged)
    }

    public func changePassword(_ newPassword: String) async throws {
        try await ffi { try await node.changePassword(newPassword: newPassword) }
        emit(.membersChanged)
    }

    public func revealPassword() async throws -> String? {
        try await ffi { try await node.revealPassword() }
    }

    public func renameThisDevice(_ name: String) async throws {
        try await ffi { try await node.renameThisDevice(name: name) }
        emit(.membersChanged)
    }

    public func syncStatus() async -> SyncStatus {
        guard let s = try? await node.syncStatus() else { return SyncStatus(phase: .noGroup, onlinePeers: 0, totalPeers: 0, pendingChanges: 0) }
        return Map.syncStatus(s, kind: deviceKind)
    }

    public func syncNow() async {
        node.syncNow()
    }

    public func setNetworkAllowed(_ allowed: Bool) async {
        await node.setNetworkAllowed(allowed: allowed)
        emit(.syncStatusChanged)
    }

    public func discoveryInfo() async -> DiscoveryInfo? {
        node.discoveryInfo().map(Map.discovery)
    }

    public func addPeer(host: String, port: UInt16) async throws {
        try await ffi { try node.addStaticPeer(host: host, port: port) }
        emit(.syncStatusChanged)
    }

    public func peersChanged(_ endpoints: [PeerEndpoint]) async {
        node.peersChanged(peers: endpoints.map(Map.peer))
    }

    public func setForeground(_ foreground: Bool) async {
        await node.setForeground(foreground: foreground)
        emit(.syncStatusChanged)
    }

    // MARK: Settings and storage

    public func settings() async -> Settings {
        (try? await node.settings()).map(Map.settings) ?? Settings()
    }

    public func updateSettings(_ s: Settings) async throws {
        try await ffi { try await node.updateSettings(settings: Map.ffiSettings(s)) }
        emit(.syncStatusChanged)
    }

    public func storageReport() async throws -> StorageReport {
        Map.storage(try await ffi { try await node.storageReport() })
    }

    public func runMaintenance() async throws {
        _ = try await ffi { try await node.runMaintenance() }
        named.clean(olderThan: 3600)
        thumbnails?.scheduleBackfill()
    }

    // MARK: v1.1

    // MARK: Send to …

    public func sendTargets() async throws -> [SendTarget] {
        try await ffi { try await node.sendTargets() }.map(Map.sendTarget)
    }

    public func sendItems(to targetId: String, items: [SendItem], progress: SendProgressHandler?) async throws -> SendOutcome {
        let p = progress.map { SendProgressBridge($0) }
        let out = try await ffi { try await node.sendItems(targetDeviceId: targetId, items: items.map(Map.sendItem), progress: p) }
        return Map.sendOutcome(out)
    }

    public func sendKit() async throws -> Data? {
        try await ffi { try await node.sendKit() }
    }

    public func desktopClipForClipboard() async -> DesktopClip? {
        guard let d = try? await ffi({ try await node.desktopClipForClipboard() }) else { return nil }
        return Map.desktopClip(d)
    }

    public func markDesktopClipApplied(id: String) async {
        _ = try? await ffi { try await node.markDesktopClipApplied(id: id) }
    }

    public func takePhoneClipForClipboard(localChangeMs: Int64) async -> HistoryClip? {
        let ms = UInt64(max(localChangeMs, 0))
        guard let c = try? await ffi({ try await node.takePhoneClipForClipboard(localChangeMs: ms) }) else { return nil }
        return Map.clip(c)
    }

    public func counts() async throws -> LibraryCounts {
        let c = try await ffi { try await node.counts() }
        return LibraryCounts(all: Int(clamping: c.all), unsorted: Int(clamping: c.unsorted),
                             byCollection: c.byCollection.mapValues { Int(clamping: $0) },
                             history: Int(clamping: c.history), trash: Int(clamping: c.trash))
    }
}

/// Receives core events (on the core's `lp-events` thread) and fans them out to every
/// `events()` stream as LocalPocketKit `CoreEvent`s.
final class EventHub: FfiEventListener, @unchecked Sendable {
    private let lock = NSLock()
    private var continuations: [UUID: AsyncStream<CoreEvent>.Continuation] = [:]

    func stream() -> AsyncStream<CoreEvent> {
        AsyncStream(bufferingPolicy: .bufferingNewest(1024)) { cont in
            let id = UUID()
            lock.withLock { continuations[id] = cont }
            cont.onTermination = { [weak self] _ in
                guard let self else { return }
                _ = self.lock.withLock { self.continuations.removeValue(forKey: id) }
            }
        }
    }

    func onEvent(event: FfiEvent) {
        yield(Map.events(event))
    }

    func yield(_ events: [CoreEvent]) {
        guard !events.isEmpty else { return }
        let conts = lock.withLock { Array(continuations.values) }
        for c in conts { for e in events { c.yield(e) } }
    }

    func finishAll() {
        let conts = lock.withLock { () -> [AsyncStream<CoreEvent>.Continuation] in
            let c = Array(continuations.values)
            continuations.removeAll()
            return c
        }
        conts.forEach { $0.finish() }
    }
}
