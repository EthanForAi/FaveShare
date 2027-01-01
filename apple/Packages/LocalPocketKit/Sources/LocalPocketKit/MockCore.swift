import Foundation
import CoreGraphics
import ImageIO
import UniformTypeIdentifiers

/// In-memory `LocalPocketCore` for UI work, previews and UI tests.
///
/// Seeded with the same sample library as the web prototype. Two instances can be linked with
/// `MockCore.link(_:_:)`: changes on one then appear on the other after `syncDelay`, unless the
/// network is not allowed on either side, in which case they queue and flush on reconnect.
public final class MockCore: LocalPocketCore, @unchecked Sendable {
    public let deviceId: String
    /// This device's name; `renameThisDevice` changes it (read-only from outside, as before).
    public var deviceName: String { nameLock.withLock { _deviceName } }
    private var _deviceName: String
    private let nameLock = NSLock()
    public let deviceKind: DeviceKind
    public var syncDelay: Duration = .milliseconds(900)

    private let lock = NSLock()
    private var favs: [String: Fav] = [:]
    private var colls: [String: CollectionInfo] = [:]
    private var clips: [HistoryClip] = []
    /// History clip → the favorite it was saved as (like the core's `favorited_as`). History
    /// shows the star while that favorite is live.
    private var clipFavorites: [String: String] = [:]
    private var trashed: [String: Date] = [:]
    /// Purged favorites and deleted collections: the core keeps their tombstones, so calls that
    /// name them again are no-ops there, not `notFound`.
    private var purgedIds: Set<String> = []
    private var deletedCollections: Set<String> = []
    private var _settings = Settings()
    private var networkAllowed = true
    private var foreground = true
    private var hasGroup: Bool
    private var password: String? = "harbor-maple-71"
    private var pwNudge = false
    private var removed = false
    private var conflicts: [String: ConflictInfo] = [:]
    private weak var peer: MockCore?
    private var pending: [(MockCore) -> Void] = []
    private var lastDelivery: Task<Void, Never>?
    private var continuations: [UUID: AsyncStream<CoreEvent>.Continuation] = [:]
    private let filesDir: URL

    struct Fav {
        var s: FavoriteSummary
        var body: String?
        var notes = ""
        var tags: [String] = []
        var filename: String?
        var mime: String?
        var info: String?
        var keepOffline = false
        var created = Date()
        var origin: String
    }

    public init(deviceName: String, kind: DeviceKind, seed: Bool = true, hasGroup: Bool = true) {
        self.hasGroup = hasGroup
        self.deviceId = UUID().uuidString.lowercased().replacingOccurrences(of: "-", with: "")
        self._deviceName = deviceName
        self.deviceKind = kind
        self.filesDir = FileManager.default.temporaryDirectory.appendingPathComponent("MockCore-\(deviceName)-\(UUID().uuidString)")
        try? FileManager.default.createDirectory(at: filesDir, withIntermediateDirectories: true)
        if seed { seedSample() }
    }

    /// Link two mocks so they sync with each other.
    public static func link(_ a: MockCore, _ b: MockCore) {
        a.peer = b
        b.peer = a
    }

    // MARK: Events

    public func events() -> AsyncStream<CoreEvent> {
        AsyncStream { cont in
            let id = UUID()
            lock.withLock { continuations[id] = cont }
            cont.onTermination = { [weak self] _ in _ = self?.lock.withLock { self?.continuations.removeValue(forKey: id) } }
        }
    }

    private func emit(_ e: CoreEvent) {
        let conts = lock.withLock { Array(continuations.values) }
        conts.forEach { $0.yield(e) }
    }

    // MARK: Sync simulation

    /// In a group with a peer that is still a member (a removed peer gets nothing more).
    private var linked: Bool { hasGroup && !removed && peer.map { $0.hasGroup && !$0.removed } == true }
    private var canSend: Bool { linked && networkAllowed && !_settings.syncPaused && (peer?.networkAllowed ?? false) }

    /// Run `change` on the peer later (or queue it when offline).
    private func replicate(_ ids: [String], _ change: @escaping (MockCore) -> Void) {
        guard linked else { return }
        lock.withLock {
            for id in ids { favs[id]?.s.delivery = canSend ? .sending : .waiting }
            pending.append(change)
        }
        emit(.libraryChanged)
        flush()
    }

    private func flush() {
        guard canSend, let peer else { return }
        let work: [(MockCore) -> Void] = lock.withLock { let w = pending; pending = []; return w }
        guard !work.isEmpty else { return }
        emit(.syncStatusChanged)
        lock.withLock {
            // Each batch waits for the one before it, so changes reach the peer in the order they
            // were made (a rename must not overtake the creation it belongs to).
            let previous = lastDelivery
            lastDelivery = Task { [weak self] in
                guard let self else { return }
                try? await Task.sleep(for: self.syncDelay)
                await previous?.value
                for w in work { w(peer) }
                self.lock.withLock {
                    for k in self.favs.keys where self.favs[k]?.s.delivery == .sending || self.favs[k]?.s.delivery == .waiting {
                        self.favs[k]?.s.delivery = self.conflicts[k] == nil ? .synced : .conflict
                    }
                }
                peer.emit(.libraryChanged)
                self.emit(.libraryChanged)
                self.emit(.syncStatusChanged)
            }
        }
    }

    private func receive(_ f: Fav, fromName: String, announce: Bool) {
        var copy = f
        copy.s.delivery = .synced
        if deviceKind.isPhone, let size = f.s.byteSize, size > Int64(max(_settings.phoneAutoDownloadMB, 0)) * 1_048_576, _settings.phoneAutoDownloadMB >= 0, !f.s.kind.isTextual {
            copy.s.localState = .remote
        }
        lock.withLock { favs[f.s.id] = copy }
        if announce { emit(.itemArrived(id: f.s.id, title: f.s.title, fromDevice: fromName)) }
    }

    // MARK: Favorites

    public func favorites(_ q: FavoriteQuery) async throws -> [FavoriteSummary] {
        // Like the core: every whitespace-separated term has to match somewhere in the favorite.
        let terms = q.text.lowercased().split(whereSeparator: \.isWhitespace)
        // Like the core: a blank collection id is no collection filter.
        let collectionId = q.collectionId.flatMap { $0.trimmingCharacters(in: .whitespaces).isEmpty ? nil : $0 }
        let all: [FavoriteSummary] = lock.withLock {
            favs.values.filter { f in
                guard trashed[f.s.id] == nil,
                      collectionId == nil ? (!q.unsortedOnly || f.s.collectionId == nil) : f.s.collectionId == collectionId,
                      q.kind.matches(f.s.kind) else { return false }
                if terms.isEmpty { return true }
                let hay = [f.s.title, f.body ?? "", f.notes, f.tags.joined(separator: " "), f.filename ?? ""].joined(separator: " ").lowercased()
                return terms.allSatisfy { hay.contains($0) }
            }.map(\.s)
        }
        let sorted = all.sorted { ($0.pinned ? 1 : 0, $0.updatedAt) > ($1.pinned ? 1 : 0, $1.updatedAt) }
        return Array(sorted.dropFirst(max(0, q.offset)).prefix(max(0, q.limit)))
    }

    public func favorite(id: String) async throws -> FavoriteDetail {
        guard let f = lock.withLock({ favs[id] }) else { throw CoreError.notFound }
        let other = peer
        let here: DeliveryCode = f.s.localState == .remote ? .downloadsWhenOpened : .savedHere
        var deliveries = [DeviceDelivery(deviceId: deviceId, deviceName: deviceName, deviceKind: deviceKind, isThisDevice: true,
                                         status: CoreText.delivery(here), ok: true, code: here)]
        if hasGroup, let other {
            let code: DeliveryCode
            switch f.s.delivery {
            case .synced: code = .upToDate
            case .sending: code = .sending
            case .waiting: code = .waitingForWiFi
            case .conflict: code = .differentVersion
            case .onlyHere: code = .notPaired
            }
            deliveries.append(DeviceDelivery(deviceId: other.deviceId, deviceName: other.deviceName, deviceKind: other.deviceKind,
                                             isThisDevice: false, status: CoreText.delivery(code), ok: f.s.delivery == .synced, code: code))
        }
        let url = f.s.localState == .local && !f.s.kind.isTextual ? fileFor(f) : nil
        var detail = FavoriteDetail(summary: f.s, body: f.body, notes: f.notes, tags: f.tags, filename: f.filename, mime: f.mime, info: f.info,
                                    fileURL: url, keepOffline: f.keepOffline, createdAt: f.created, originDeviceName: f.origin,
                                    deliveries: deliveries, conflict: lock.withLock { conflicts[id] })
        // A favorite is shared with the team exactly while it is in a Team collection.
        detail.team = lock.withLock { f.s.collectionId.flatMap { colls[$0]?.team } ?? false }
        return detail
    }

    private func fileFor(_ f: Fav) -> URL {
        let url = filesDir.appendingPathComponent(f.filename ?? f.s.id)
        if !FileManager.default.fileExists(atPath: url.path) {
            try? Data("FaveShare sample file: \(f.s.title)".utf8).write(to: url)
        }
        return url
    }

    @discardableResult
    private func add(_ f: Fav, announce: Bool = true) -> String {
        var f = f
        f.s.delivery = linked ? .sending : .onlyHere
        lock.withLock { favs[f.s.id] = f }
        emit(.libraryChanged)
        let name = deviceName
        replicate([f.s.id]) { $0.receive(f, fromName: name, announce: announce) }
        return f.s.id
    }

    public func createText(title: String?, body: String, kind: FavoriteKind, collectionId: String?) async throws -> String {
        let trimmed = body.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { throw CoreError.invalid(kind == .link ? CoreText.l("Add a link first.") : CoreText.l("Write something first.")) }
        let collectionId = try existingCollection(collectionId)
        let given = title?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let t = given.isEmpty ? Self.defaultTitle(trimmed) : given
        return add(Fav(s: summary(kind: kind, title: t, subtitle: oneLine(trimmed), coll: collectionId), body: trimmed, origin: deviceName))
    }

    /// Like the core: an empty id means Unsorted, an id that is not a collection is `notFound`.
    private func existingCollection(_ id: String?) throws -> String? {
        guard let id, !id.trimmingCharacters(in: .whitespaces).isEmpty else { return nil }
        guard lock.withLock({ colls[id] != nil }) else { throw CoreError.notFound }
        return id
    }

    /// Like the core: one unknown id fails the whole call. A purged id is known (its tombstone
    /// remains) unless `purgedIsNotFound`.
    private func requireFavorites(_ ids: [String], purgedIsNotFound: Bool = false) throws {
        guard lock.withLock({ ids.allSatisfy { favs[$0] != nil || (!purgedIsNotFound && purgedIds.contains($0)) } }) else { throw CoreError.notFound }
    }

    /// Same cleaning as the core: trimmed, leading "#" removed, empty and duplicate tags dropped, order kept.
    static func cleanTags(_ tags: [String]) -> [String] {
        var out: [String] = []
        for t in tags {
            let c = String(t.trimmingCharacters(in: .whitespacesAndNewlines).drop(while: { $0 == "#" }))
                .trimmingCharacters(in: .whitespacesAndNewlines)
            if !c.isEmpty && !out.contains(c) { out.append(c) }
        }
        return out
    }

    /// `id` and every collection below it. Call with the lock held.
    private func subtree(of id: String) -> [String] {
        var all = [id], i = 0
        while i < all.count {
            let parent = all[i]
            all += colls.values.filter { $0.parentId == parent && !all.contains($0.id) }.map(\.id)
            i += 1
        }
        return all
    }

    /// Same rule as the core: first non-empty line, at most 40 characters, cut at a word boundary + "…".
    static func defaultTitle(_ body: String) -> String {
        let first = body.split(whereSeparator: \.isNewline).map { $0.trimmingCharacters(in: .whitespaces) }.first { !$0.isEmpty } ?? ""
        let line = first.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        guard line.count > 40 else { return line }
        let hard = String(line.prefix(40))
        let next = line[line.index(line.startIndex, offsetBy: 40)]
        var cut = Substring(hard)
        if next.isLetter || next.isNumber, let sp = hard.lastIndex(of: " "), hard.distance(from: hard.startIndex, to: sp) >= 20 {
            cut = hard[..<sp]
        }
        while let last = cut.last, last.isWhitespace || ",;:-–—.，、；：".contains(last) { cut = cut.dropLast() }
        return cut + "…"
    }

    public func importFile(at url: URL, title: String?, collectionId: String?) async throws -> SaveResult {
        guard let attrs = try? FileManager.default.attributesOfItem(atPath: url.path) else { throw CoreError.sourceMissing }
        let size = (attrs[.size] as? NSNumber)?.int64Value ?? 0
        let name = url.lastPathComponent
        let kind = Self.kind(forExtension: url.pathExtension)
        let collectionId = try existingCollection(collectionId)
        // The hint points at a copy that is still in the library, not one in Recently Deleted.
        let dup = lock.withLock { favs.values.first { $0.filename == name && $0.s.byteSize == size && trashed[$0.s.id] == nil } }
        let given = title?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        var s = summary(kind: kind, title: given.isEmpty ? name : given, subtitle: "\(CoreText.kindWord(kind)) · \(Self.bytes(size))", coll: collectionId)
        s.byteSize = size
        s.localState = .local
        let id = add(Fav(s: s, filename: name, mime: nil, origin: deviceName))
        let dupName = dup.flatMap { d in lock.withLock { d.s.collectionId.flatMap { colls[$0]?.name } ?? CoreText.unsorted } }
        return SaveResult(favoriteId: id, alreadyIn: dupName)
    }

    private func mutate(_ ids: [String], _ body: @escaping (inout Fav) -> Void) {
        lock.withLock {
            for id in ids where favs[id] != nil {
                body(&favs[id]!)
                favs[id]!.s.updatedAt = Date()
            }
        }
        emit(.libraryChanged)
        replicate(ids) { p in
            p.lock.withLock { for id in ids where p.favs[id] != nil { body(&p.favs[id]!) } }
        }
    }

    /// Edits fail while this is on, as with a full disk.
    public var failEdits: Bool { get { lock.withLock { failsEdits } } set { lock.withLock { failsEdits = newValue } } }
    private var failsEdits = false

    public func update(id: String, title: String?, body: String?, notes: String?) async throws {
        if failEdits { throw CoreError.invalid("disk full") }
        try requireFavorites([id], purgedIsNotFound: true)
        if let body, body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            let kind = lock.withLock { favs[id]?.s.kind }
            throw CoreError.invalid(kind == .link ? CoreText.l("Add a link first.") : CoreText.l("Write something first."))
        }
        mutate([id]) { f in
            if let title { f.s.title = title }
            if let body { f.body = body; f.s.subtitle = MockCore.oneLineStatic(body) }
            if let notes { f.notes = notes }
        }
    }

    public func saveEdit(from start: FavoriteDetail, title: String?, body: String?, notes: String?) async throws {
        let old = lock.withLock { favs[start.id] }
        try await update(id: start.id, title: title, body: body, notes: notes)
        // One conflict at a time here, a text before a title; the other version always comes from the iPhone.
        let edits = [("body", body, old?.body, start.shownBodies), ("title", title, old?.s.title, start.shownTitles)]
        guard case let (field, written?, other?, _)? = edits.first(where: { _, new, other, seen in
            new != nil && other != nil && new != other && !seen.contains(other!)
        }) else { return }
        lock.withLock {
            conflicts[start.id] = ConflictInfo(field: field, a: ConflictVersion(deviceName: deviceName, editedAt: Date(), text: written),
                                               b: ConflictVersion(deviceName: "iPhone", editedAt: Date(), text: other))
            favs[start.id]?.s.delivery = .conflict
        }
        emit(.libraryChanged)
    }

    public func setTags(id: String, tags: [String]) async throws {
        try requireFavorites([id])
        let tags = Self.cleanTags(tags)
        mutate([id]) { $0.tags = tags }
    }
    public func move(ids: [String], toCollection c: String?) async throws {
        try requireFavorites(ids)
        let c = try existingCollection(c)
        mutate(ids) { $0.s.collectionId = c }
    }
    public func setPinned(id: String, pinned: Bool) async throws {
        try requireFavorites([id])
        mutate([id]) { $0.s.pinned = pinned }
    }

    public func delete(ids: [String]) async throws {
        try requireFavorites(ids)
        let now = Date()
        // Items already in Recently Deleted keep their deletion time.
        let ids = lock.withLock { ids.filter { favs[$0] != nil && trashed[$0] == nil } }
        lock.withLock { ids.forEach { trashed[$0] = now } }
        emit(.libraryChanged)
        replicate(ids) { p in p.lock.withLock { ids.forEach { p.trashed[$0] = now } } }
    }

    public func restore(ids: [String]) async throws {
        try requireFavorites(ids)
        // An item whose collection was deleted meanwhile comes back in Unsorted.
        let apply: (MockCore) -> Void = { m in
            m.lock.withLock {
                for id in ids where m.trashed.removeValue(forKey: id) != nil {
                    if let c = m.favs[id]?.s.collectionId, m.colls[c] == nil { m.favs[id]?.s.collectionId = nil }
                }
            }
        }
        apply(self)
        emit(.libraryChanged)
        replicate(ids, apply)
    }

    public func purge(ids: [String]) async throws {
        try requireFavorites(ids)
        // Only what is in Recently Deleted can be purged; live items are left alone.
        let ids = lock.withLock { ids.filter { trashed[$0] != nil } }
        lock.withLock { ids.forEach { trashed.removeValue(forKey: $0); favs.removeValue(forKey: $0); purgedIds.insert($0) } }
        emit(.libraryChanged)
        replicate([]) { p in p.lock.withLock { ids.forEach { p.trashed.removeValue(forKey: $0); p.favs.removeValue(forKey: $0); p.purgedIds.insert($0) } } }
    }

    public func trash() async throws -> [TrashItem] {
        lock.withLock {
            trashed.compactMap { id, at in
                favs[id].map { f in
                    TrashItem(id: id, kind: f.s.kind, title: f.s.title, deletedAt: at,
                              daysLeft: max(0, 30 - Int(Date().timeIntervalSince(at) / 86400)))
                }
            }.sorted { $0.deletedAt > $1.deletedAt }
        }
    }

    public func resolveConflict(favoriteId: String, choice: ConflictChoice) async throws {
        guard let c = lock.withLock({ conflicts[favoriteId] }) else { return }
        let apply: (MockCore) -> Void = { m in
            m.lock.withLock {
                m.conflicts.removeValue(forKey: favoriteId)
                guard m.favs[favoriteId] != nil else { return }
                m.favs[favoriteId]!.s.delivery = .synced
                let text = choice == .b ? c.b.text : c.a.text
                if c.field == "title" { m.favs[favoriteId]!.s.title = text; return }
                m.favs[favoriteId]!.body = text
                m.favs[favoriteId]!.s.subtitle = MockCore.oneLineStatic(text)
            }
        }
        apply(self)
        if choice == .keepBoth, let f = lock.withLock({ favs[favoriteId] }) {
            _ = try await createText(title: f.s.title + " " + CoreText.f("(%@ version)", c.b.deviceName), body: c.b.text, kind: f.s.kind, collectionId: f.s.collectionId)
        }
        emit(.libraryChanged)
        replicate([favoriteId], apply)
    }

    public func duplicateSuggestions() async throws -> [DuplicateGroup] { [] }

    // MARK: Collections

    public func collections() async throws -> [CollectionInfo] {
        lock.withLock {
            colls.values.map { c in
                var c = c
                c.count = favs.values.filter { $0.s.collectionId == c.id && trashed[$0.s.id] == nil }.count
                return c
            }.sorted { ($0.name.lowercased(), $0.name, $0.id) < ($1.name.lowercased(), $1.name, $1.id) }
        }
    }

    private func collectionName(_ raw: String) throws -> String {
        let name = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty else { throw CoreError.invalid(CoreText.l("Give the collection a name.")) }
        return name
    }

    public func createCollection(name: String, parentId: String?) async throws -> String {
        let name = try collectionName(name)
        let parentId = try existingCollection(parentId)
        let id = Self.newId()
        // A collection made inside a Team collection is shared too.
        let c = lock.withLock {
            CollectionInfo(id: id, name: name, parentId: parentId, colorIndex: colls.count % 6, count: 0,
                           team: parentId.flatMap { colls[$0]?.team } ?? false)
        }
        lock.withLock { colls[id] = c }
        emit(.libraryChanged)
        replicate([]) { p in p.lock.withLock { p.colls[id] = c } }
        return id
    }

    public func renameCollection(id: String, name: String) async throws {
        let name = try collectionName(name)
        guard try existingCollection(id) != nil else { throw CoreError.notFound }
        lock.withLock { colls[id]?.name = name }
        emit(.libraryChanged)
        replicate([]) { p in p.lock.withLock { p.colls[id]?.name = name } }
    }

    public func setCollectionTeam(id: String, team: Bool) async throws {
        guard try existingCollection(id) != nil else { throw CoreError.notFound }
        // Sharing covers the sub-collections as well.
        let all = lock.withLock { subtree(of: id) }
        lock.withLock { all.forEach { colls[$0]?.team = team } }
        emit(.libraryChanged)
        replicate([]) { p in p.lock.withLock { all.forEach { p.colls[$0]?.team = team } } }
    }

    public func deleteCollection(id: String, deleteContents: Bool) async throws {
        // Like the core: deleting a collection that is already deleted changes nothing.
        if lock.withLock({ deletedCollections.contains(id) }) { return }
        guard try existingCollection(id) != nil else { throw CoreError.notFound }
        // The sub-collections go with it; favorites already in Recently Deleted are left alone.
        let all = lock.withLock { subtree(of: id) }
        let members = lock.withLock {
            favs.values.filter { f in f.s.collectionId.map(all.contains) == true && trashed[f.s.id] == nil }.map(\.s.id)
        }
        if deleteContents { try await delete(ids: members) } else { try await move(ids: members, toCollection: nil) }
        lock.withLock { all.forEach { colls.removeValue(forKey: $0); deletedCollections.insert($0) } }
        emit(.libraryChanged)
        replicate([]) { p in p.lock.withLock { all.forEach { p.colls.removeValue(forKey: $0); p.deletedCollections.insert($0) } } }
    }

    // MARK: Files

    @discardableResult
    public func ensureLocal(favoriteId: String) async throws -> AssetLocalState {
        guard let f = lock.withLock({ favs[favoriteId] }) else { throw CoreError.notFound }
        // Text and files that are already here need no network; only a pending download waits for Wi-Fi.
        guard f.s.localState == .remote || f.s.localState == .downloading else { return f.s.localState }
        guard networkAllowed else { throw CoreError.networkNotAllowed }
        guard f.s.localState == .remote else { return f.s.localState }
        lock.withLock { favs[favoriteId]?.s.localState = .downloading }
        emit(.libraryChanged)
        let total = f.s.byteSize ?? 1
        Task {
            for step in 1...10 {
                try? await Task.sleep(for: .milliseconds(180))
                emit(.transferProgress(favoriteId: favoriteId, done: total * Int64(step) / 10, total: total))
            }
            lock.withLock { favs[favoriteId]?.s.localState = .local }
            emit(.transferFinished(favoriteId: favoriteId, ok: true))
            emit(.libraryChanged)
        }
        return .downloading
    }

    public func setKeepOffline(favoriteId: String, keep: Bool) async throws {
        try requireFavorites([favoriteId], purgedIsNotFound: true)
        lock.withLock { favs[favoriteId]?.keepOffline = keep }
        if keep { try await ensureLocal(favoriteId: favoriteId) }
        emit(.libraryChanged)
    }

    public func fileURL(favoriteId: String) async throws -> URL? {
        guard let f = lock.withLock({ favs[favoriteId] }), f.s.localState == .local, !f.s.kind.isTextual else { return nil }
        return fileFor(f)
    }

    // MARK: History

    public func history(search: String) async throws -> [HistoryClip] {
        let n = search.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        // Like the core: pinned clips first, then newest first (`clips` is kept newest first).
        let found = lock.withLock {
            clips.filter { n.isEmpty || $0.text.lowercased().contains(n) }.map { c -> HistoryClip in
                var c = c
                let fav = liveFavorite(ofClip: c.id)
                c.favorited = fav != nil
                c.favoriteTeam = fav.flatMap { favs[$0]?.s.collectionId }.flatMap { colls[$0]?.team } ?? false
                return c
            }
        }
        return found.filter(\.pinned) + found.filter { !$0.pinned }
    }

    /// The clip's favorite while it is live (not in Recently Deleted, not purged). Call under `lock`.
    private func liveFavorite(ofClip id: String) -> String? {
        guard let f = clipFavorites[id], favs[f] != nil, trashed[f] == nil else { return nil }
        return f
    }

    public func recordClip(_ clip: NewClip) async throws -> String? {
        guard _settings.historyEnabled else { return nil }
        let (kind, text, size, stored): (FavoriteKind, String, Int64?, String)
        var isNameOnly = false
        switch clip.content {
        case .text(let t): (kind, text, size, stored) = (.text, t, Int64(t.utf8.count), CoreText.storedTextCharacters(t.count))
        case .link(let t): (kind, text, size, stored) = (.link, t, Int64(t.utf8.count), CoreText.storedTextBytes(Int64(t.utf8.count)))
        case .code(let t): (kind, text, size, stored) = (.code, t, Int64(t.utf8.count), CoreText.storedTextCharacters(t.count))
        case .imageData(let d, _): (kind, text, size, stored) = (.image, CoreText.kindWord(.image), Int64(d.count), CoreText.storedCachedCopy(Self.bytes(Int64(d.count))))
        case .file(let url, _, let nameOnly):
            isNameOnly = nameOnly
            let s = ((try? FileManager.default.attributesOfItem(atPath: url.path))?[.size] as? NSNumber)?.int64Value
            (kind, text, size, stored) = (Self.kind(forExtension: url.pathExtension), url.lastPathComponent, s,
                                          nameOnly ? CoreText.storedNameOnly : CoreText.storedReference)
        }
        // A repeat is the same content as the latest clip: same kind, text and size (two screenshots
        // both read "Image" but differ in size; the same words as text and as a link are two clips).
        if let first = lock.withLock({ clips.first }), first.kind == kind, first.text == text, first.byteSize == size {
            lock.withLock { clips[0].copiedAt = Date() }
            emit(.historyChanged)
            return nil
        }
        let c = HistoryClip(id: Self.newId(), kind: kind, text: text, sourceApp: clip.sourceApp, copiedAt: Date(), byteSize: size,
                            storedAs: stored, pinned: false, sourceMissing: false, favorited: false, nameOnly: isNameOnly)
        lock.withLock { clips.insert(c, at: 0) }
        emit(.historyChanged)
        return c.id
    }

    public func favoriteFromHistory(clipId: String) async throws -> SaveResult {
        guard let c = lock.withLock({ clips.first { $0.id == clipId } }) else { throw CoreError.notFound }
        if c.sourceMissing || c.nameOnly { throw CoreError.sourceMissing }
        let id: String
        if c.kind.isTextual {
            id = try await createText(title: nil, body: c.text, kind: c.kind, collectionId: nil)
        } else {
            var s = summary(kind: c.kind, title: c.text, subtitle: "\(CoreText.kindWord(c.kind)) · \(Self.bytes(c.byteSize ?? 0))", coll: nil)
            s.byteSize = c.byteSize
            s.localState = .local
            id = add(Fav(s: s, filename: c.text, origin: deviceName))
        }
        lock.withLock { clipFavorites[clipId] = id }
        emit(.historyChanged)
        let dup = lock.withLock { favs.values.first { $0.s.id != id && $0.s.title == c.text } }
        return SaveResult(favoriteId: id, alreadyIn: dup.map { d in lock.withLock { d.s.collectionId.flatMap { colls[$0]?.name } ?? CoreText.unsorted } })
    }

    public func saveClips(ids: [String], toCollection collectionId: String?) async throws -> SaveClipsResult {
        let target = try existingCollection(collectionId)
        var r = SaveClipsResult()
        var seen = Set<String>()
        for clipId in ids where seen.insert(clipId).inserted {
            guard let c = lock.withLock({ clips.first { $0.id == clipId } }) else { r.missing += 1; continue }
            if let fav = lock.withLock({ liveFavorite(ofClip: clipId) }) {
                if lock.withLock({ favs[fav]?.s.collectionId }) == target {
                    r.alreadyThere += 1
                } else {
                    try await move(ids: [fav], toCollection: target)
                    emit(.historyChanged)
                    r.moved += 1
                }
                r.favoriteIds.append(fav)
                continue
            }
            if let f = c.receivedFile, !f.downloaded { r.notDownloaded += 1; continue }
            if c.sourceMissing || c.nameOnly { r.missing += 1; continue }
            do {
                let saved = try await favoriteFromHistory(clipId: clipId)
                if target != nil { try await move(ids: [saved.favoriteId], toCollection: target) }
                r.saved += 1
                r.favoriteIds.append(saved.favoriteId)
            } catch CoreError.sourceMissing {
                r.missing += 1
            } catch {
                r.failed += 1
            }
        }
        return r
    }

    public func unfavoriteClip(id: String) async throws -> String? {
        guard lock.withLock({ clips.contains { $0.id == id } }) else { throw CoreError.notFound }
        guard let fav = lock.withLock({ liveFavorite(ofClip: id) }) else { return nil }
        try await delete(ids: [fav])
        emit(.historyChanged)
        return fav
    }

    public func setClipPinned(id: String, pinned: Bool) async throws {
        guard lock.withLock({ clips.contains { $0.id == id } }) else { throw CoreError.notFound }
        lock.withLock { if let i = clips.firstIndex(where: { $0.id == id }) { clips[i].pinned = pinned } }
        emit(.historyChanged)
    }
    public func removeClips(ids: [String]) async throws {
        lock.withLock { clips.removeAll { ids.contains($0.id) } }
        emit(.historyChanged)
    }
    public func clearHistory() async throws {
        lock.withLock { clips.removeAll { !$0.pinned } }
        emit(.historyChanged)
    }

    // MARK: Group

    public func groupState() async throws -> GroupState {
        var members = [DeviceInfo(id: deviceId, name: deviceName, kind: deviceKind, isThisDevice: true, online: true,
                                  status: CoreText.thisDevice, favoriteCount: lock.withLock { favs.count }, statusCode: .thisDevice)]
        if linked, let p = peer {
            let online = canSend
            members.append(DeviceInfo(id: p.deviceId, name: p.deviceName, kind: p.deviceKind, isThisDevice: false, online: online,
                                      status: CoreText.member(online ? .upToDate : .waitingForNetwork, online: online), favoriteCount: nil,
                                      statusCode: online ? .upToDate : .waitingForNetwork))
        }
        let teammates = demoTeammates && hasGroup && !removed
        if teammates {
            // Demo: Anna, another person in the shared group, with two devices.
            for (id, name, kind) in [("demo-anna-iphone", "Anna's iPhone", DeviceKind.iphone), ("demo-anna-mac", "Anna's MacBook", .mac)] {
                members.append(DeviceInfo(id: id, name: name, kind: kind, isThisDevice: false, online: true,
                                          status: CoreText.member(.upToDate, online: true), favoriteCount: nil, statusCode: .upToDate,
                                          personId: Self.demoTeammateId, personName: "Anna"))
            }
        }
        let shared = demoShared || teammates
        return GroupState(hasGroup: (hasGroup && !removed) || demoShared, members: members, passwordChangeRecommended: pwNudge, removedFromGroup: removed,
                          myPersonName: personName, isTeam: shared, autoPassword: autoPassword, inShared: shared)
    }

    public func createGroup(password: String, personName: String?) async throws {
        guard password.count >= 10 else { throw CoreError.invalid(CoreText.l("Use at least 10 characters.")) }
        self.password = password
        self.personName = personName
        autoPassword = false
        hasGroup = true
        emit(.membersChanged)
    }

    /// Mock: the code a linked peer would show (fixed, so UI tests can type it).
    public static let demoDeviceCode = "K7Q2-M9XD"
    private var personName: String?
    /// The group was made by a nearby invite (no password to show).
    private var autoPassword = false

    public func newDeviceCode() async throws -> String { Self.demoDeviceCode }

    public func leaveGroup() async throws {
        // Like the core: only a device with a group can leave; afterwards it has none (not
        // "removed") and its teammate no longer lists it. The library stays.
        guard hasGroup else { throw CoreError.noGroup }
        let wasLinked = linked
        hasGroup = false
        demoShared = false
        removed = false
        personName = nil
        password = nil
        autoPassword = false
        emit(.membersChanged)
        if wasLinked { peer?.emit(.membersChanged) }
    }

    /// Demo: in a shared group (other people).
    public var demoShared = false

    public func leaveSharedGroup() async throws {
        demoShared = false
        emit(.membersChanged)
    }

    /// Demo: Anna (two devices) is another person in this group (UI tests of teammate rows).
    public var demoTeammates = false
    public static let demoTeammateId = "p-anna"

    public func removePerson(personId: String) async throws {
        if demoTeammates, personId == Self.demoTeammateId {
            demoTeammates = false
            emit(.membersChanged)
            return
        }
        // Every mock member is this person's device (no teammates), so like the core: this
        // person is refused, anyone else is not found.
        if personId.isEmpty || personId == deviceId { throw CoreError.invalid("that is you: remove your devices one by one or leave") }
        throw CoreError.notFound
    }

    /// The invite this device showed last (the joiner reads whether it is "Add my device").
    private var lastInvite: Invite?

    public func newInvite(myDevice: Bool) async throws -> Invite {
        guard hasGroup else { throw CoreError.noGroup }
        let invite = Invite(code: Self.demoDeviceCode, myDevice: myDevice, expiresAt: Date().addingTimeInterval(600), port: 47_600)
        lastInvite = invite
        return invite
    }

    public func joinWithInvite(endpoint: PeerEndpoint, code: String, name: String?) async throws {
        // Like `join`, the mock skips the core's "already in a group" and network checks: UI tests
        // run onboarding (`-LPOnboarding`) on a mock that already has a group.
        try await Task.sleep(for: .milliseconds(400))
        guard code.uppercased().filter({ $0.isLetter || $0.isNumber }) == Self.demoDeviceCode.filter({ $0 != "-" }) else {
            throw CoreError.wrongDeviceCode
        }
        hasGroup = true
        removed = false
        password = nil          // an invite never tells the joiner the password
        // Only a new person names itself; "Add my device" makes this one of the inviter's devices.
        if peer?.lastInvite?.myDevice != true, let name, Self.hasVisible(name) { personName = Self.sanitizedName(name) }
        adoptPeerLibrary()
        emit(.membersChanged)
        emit(.libraryChanged)
    }

    public func downloadClip(id: String) async throws {
        guard let c = lock.withLock({ clips.first { $0.id == id } }) else { throw CoreError.notFound }
        // Like the core: a copy from another device downloads on request, unless it has expired.
        if let r = c.receivedFile, !r.downloaded {
            if c.copiedAt.addingTimeInterval(clipFileTTL) < Date() { throw CoreError.notFound }
            updateClip(id) { $0.receivedFile?.requested = true }
            emit(.historyChanged)
            if finishClipDownloads { simulateClipDownloadFinished(id: id) }
            return
        }
        emit(.historyChanged)
    }

    // MARK: Clips from my other devices (simulated like the core)

    /// The bytes of clips copied on another device, until downloaded.
    private var receivedFiles: [String: Data] = [:]
    /// `downloadClip` and automatic downloads finish at once; false leaves them downloading until
    /// `simulateClipDownloadFinished`.
    public var finishClipDownloads = true
    /// How long a received file is kept: the clipboard file setting, like the core.
    private var clipFileTTL: TimeInterval { TimeInterval(lock.withLock { _settings.clipFileMinutes }) * 60 }

    private func updateClip(_ id: String, _ change: (inout HistoryClip) -> Void) {
        lock.withLock { if let i = clips.firstIndex(where: { $0.id == id }) { change(&clips[i]) } }
    }

    /// An image, video or file copied on `device` (one of my devices: teammates' clips never reach
    /// the core) arrives in History, as the core shows it: "Download until" copy time + the clipboard
    /// file setting, with the sender's preview if it came with the offer (pass nil and use
    /// `simulateClipPreviewArrived` for one that comes later). Like the core, it then downloads by
    /// itself when it qualifies (`autoDownloadClips`); otherwise it waits for a tap. `byteSize` is
    /// the size the offer claims (default: the size of `data`), to simulate a file over a limit.
    /// Text copied elsewhere arrives as plain text.
    @discardableResult
    public func simulateReceivedClip(kind: FavoriteKind = .image, text: String? = nil, data: Data, mime: String? = nil,
                                     from device: String = "iPhone 17", preview: Data? = nil, copiedAt: Date = Date(),
                                     byteSize: Int64? = nil) -> String {
        let id = Self.newId()
        let textual = kind.isTextual
        let c = HistoryClip(id: id, kind: kind, text: text ?? (textual ? String(decoding: data, as: UTF8.self) : CoreText.kindWord(kind)),
                            sourceApp: nil, copiedAt: copiedAt, byteSize: byteSize ?? Int64(data.count),
                            // Like the core: a received file lives in the shared file store, not the History
                            // cache, so the core reports it as an expired temporary copy (apps show the
                            // "Download until / Here until" wording instead).
                            storedAs: textual ? CoreText.storedTextCharacters(data.count) : CoreText.storedExpired,
                            pinned: false, sourceMissing: false, favorited: false, fromDevice: device,
                            receivedFile: textual ? nil : ReceivedFile(requested: false, downloaded: false, expiresAt: copiedAt.addingTimeInterval(clipFileTTL)),
                            mime: mime)
        lock.withLock {
            clips.insert(c, at: 0)
            clips.sort { $0.copiedAt > $1.copiedAt }
            if !textual { receivedFiles[id] = data }
            if let preview, !textual { clipThumbs[id] = preview }
        }
        emit(.historyChanged)
        autoDownloadClips()
        return id
    }

    /// Like the core (`CLIP_AUTO_DOWNLOAD_MAX_BYTES`): the most an image, video or file copied on
    /// another of my devices may weigh to download by itself; bigger ones wait for a tap.
    public static let clipAutoDownloadMaxBytes: Int64 = 200 * 1_048_576

    /// Like the core's `clip_auto_download_limit`: a computer takes up to the cap; a phone also
    /// follows "Download automatically" (-1 Always = the cap, 0 = nothing by itself).
    private var clipAutoDownloadLimit: Int64 {
        let cap = Self.clipAutoDownloadMaxBytes
        guard deviceKind.isPhone else { return cap }
        let mb = lock.withLock { _settings.phoneAutoDownloadMB }
        return mb < 0 ? cap : min(Int64(mb) * 1_048_576, cap)
    }

    /// Like the core's `auto_download_clips`: every received image, video or file that is still in
    /// its window, not requested or downloaded yet, and no bigger than the limit starts downloading
    /// (and, with `finishClipDownloads`, finishes at once). Needs clipboard sharing and History on.
    /// Never touches any clipboard.
    private func autoDownloadClips() {
        let (on, ttl) = lock.withLock { (_settings.clipboardSync && _settings.historyEnabled, TimeInterval(_settings.clipFileMinutes) * 60) }
        let limit = clipAutoDownloadLimit
        guard on, limit > 0 else { return }
        let now = Date()
        let ids: [String] = lock.withLock {
            clips.filter { c in
                guard let r = c.receivedFile, !r.requested, !r.downloaded, !c.sent, receivedFiles[c.id] != nil,
                      c.copiedAt.addingTimeInterval(ttl) >= now, let size = c.byteSize, size <= limit else { return false }
                return true
            }.map(\.id)
        }
        guard !ids.isEmpty else { return }
        ids.forEach { id in updateClip(id) { $0.receivedFile?.requested = true } }
        emit(.historyChanged)
        if finishClipDownloads { ids.forEach { simulateClipDownloadFinished(id: $0) } }
    }

    /// Samples copied on "iPhone 17" for the app's mock mode and screen snapshots, older than the
    /// other sample clips: a 480 MB video over the automatic-download cap (not downloaded; its
    /// preview came along) and a photo that downloaded by itself. Not part of the default sample,
    /// whose exact History the tests rely on.
    public func seedReceivedSamples() {
        let now = Date()
        simulateReceivedClip(kind: .video, data: Self.sampleJPEG(width: 1600, height: 1200), mime: "video/quicktime",
                             preview: Self.sampleJPEG(width: 240, height: 180), copiedAt: now.addingTimeInterval(-1000),
                             byteSize: 480 * 1_048_576)
        let here = simulateReceivedClip(kind: .image, data: Self.sampleJPEG(width: 1200, height: 1600), mime: "image/jpeg",
                                        preview: Self.sampleJPEG(width: 180, height: 240), copiedAt: now.addingTimeInterval(-1500))
        simulateClipDownloadFinished(id: here)
    }

    /// The sender's preview reaches this device after the clip (the core emits a History change).
    public func simulateClipPreviewArrived(id: String, jpeg: Data) {
        lock.withLock { if clips.contains(where: { $0.id == id }) { clipThumbs[id] = jpeg } }
        emit(.historyChanged)
    }

    /// A requested download completes: the file is here, kept for the clipboard file setting from now.
    public func simulateClipDownloadFinished(id: String) {
        let ttl = clipFileTTL
        guard let data = lock.withLock({ receivedFiles[id] }) else { return }
        let fileURL = receivedFileURL(id)
        try? FileManager.default.createDirectory(at: fileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? data.write(to: fileURL)
        updateClip(id) {
            $0.receivedFile?.requested = true
            $0.receivedFile?.downloaded = true
            $0.receivedFile?.expiresAt = Date().addingTimeInterval(ttl)
        }
        emit(.historyChanged)
    }

    /// The core's cleanup: received files past their time leave History (pinned ones stay).
    public func simulateClipFilesExpired(now: Date = Date()) {
        let gone: [String] = lock.withLock {
            let ids = clips.filter { !$0.pinned && !$0.sent && ($0.receivedFile.map { $0.expiresAt < now } ?? false) }.map(\.id)
            clips.removeAll { ids.contains($0.id) }
            ids.forEach { receivedFiles[$0] = nil; clipThumbs[$0] = nil }
            return ids
        }
        gone.forEach { try? FileManager.default.removeItem(at: filesDir.appendingPathComponent("received-\($0)", isDirectory: true)) }
        if !gone.isEmpty { emit(.historyChanged) }
    }

    /// A JPEG of the given size (a soft gradient), for sample photos and previews.
    public static func sampleJPEG(width: Int, height: Int) -> Data {
        let cs = CGColorSpaceCreateDeviceRGB()
        guard let ctx = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0, space: cs,
                                  bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue) else { return Data() }
        let colors = [CGColor(red: 0.98, green: 0.78, blue: 0.55, alpha: 1), CGColor(red: 0.45, green: 0.62, blue: 0.92, alpha: 1)] as CFArray
        if let g = CGGradient(colorsSpace: cs, colors: colors, locations: [0, 1]) {
            ctx.drawLinearGradient(g, start: .zero, end: CGPoint(x: width, y: height), options: [])
        }
        let out = NSMutableData()
        guard let img = ctx.makeImage(),
              let dest = CGImageDestinationCreateWithData(out, UTType.jpeg.identifier as CFString, 1, nil) else { return Data() }
        CGImageDestinationAddImage(dest, img, [kCGImageDestinationLossyCompressionQuality: 0.6] as CFDictionary)
        return CGImageDestinationFinalize(dest) ? out as Data : Data()
    }

    /// Like the core's asset store: named by id, no extension.
    /// Like the core's `clip-<id>/<name>` link: the clip's name with the extension of its type, so a
    /// received picture copies as a picture.
    private func receivedFileURL(_ id: String) -> URL {
        let c = lock.withLock { clips.first { $0.id == id } }
        var name = c?.text.replacingOccurrences(of: "/", with: "-") ?? "File"
        if name.isEmpty { name = "File" }
        if (name as NSString).pathExtension.isEmpty, let mime = c?.mime?.split(separator: ";").first,
           let ext = UTType(mimeType: String(mime).trimmingCharacters(in: .whitespaces).lowercased())?.preferredFilenameExtension {
            name += "." + ext
        }
        return filesDir.appendingPathComponent("received-\(id)", isDirectory: true).appendingPathComponent(name)
    }
    /// A sent file keeps its name (like the core's `clip-<id>/<name>` link), so it pastes as itself.
    private func sentFileURL(_ id: String, name: String) -> URL {
        filesDir.appendingPathComponent("sent-\(id)", isDirectory: true).appendingPathComponent(name)
    }
    private var clipThumbs: [String: Data] = [:]
    /// Same limit as the core: 1 byte to 24 KB; a clip that is not (or no longer) here is ignored.
    public func setClipThumbnail(id: String, jpeg: Data) async throws {
        guard !jpeg.isEmpty, jpeg.count <= 24 * 1024 else { throw CoreError.invalid("preview too large") }
        lock.withLock { if clips.contains(where: { $0.id == id }) { clipThumbs[id] = jpeg } }
        emit(.historyChanged)
    }
    public func clipThumbnail(id: String) async -> Data? {
        lock.withLock { clips.contains { $0.id == id } ? clipThumbs[id] : nil }
    }

    public func setPersonName(_ name: String) async throws {
        // Like the core: a name with nothing visible is refused first; only a member names its
        // person; the name is cleaned like a device name.
        guard Self.hasVisible(name) else { throw CoreError.invalid("name not accepted") }
        guard hasGroup else { throw CoreError.noGroup }
        guard !removed else { throw CoreError.notMember }
        personName = Self.sanitizedName(name)
        emit(.membersChanged)
    }

    private var attempts = 5
    public func join(endpoint: PeerEndpoint, password: String, as joinAs: JoinAs) async throws {
        try await Task.sleep(for: .milliseconds(600))
        let expected = peer?.password ?? "harbor-maple-71"
        guard password == expected else {
            attempts -= 1
            if attempts <= 0 { throw CoreError.tooManyAttempts(retryAfterSeconds: 300) }
            throw CoreError.wrongPassword(attemptsLeft: attempts)
        }
        switch joinAs {
        case .myDevice(let code):
            let normalized = code.uppercased().filter { $0.isLetter || $0.isNumber }
            guard normalized == Self.demoDeviceCode.filter({ $0 != "-" }) else { throw CoreError.wrongDeviceCode }
        case .newPerson(let name):
            // Like the core: a new person is named only by a non-blank name.
            if let name, Self.hasVisible(name) { personName = Self.sanitizedName(name) }
        }
        hasGroup = true
        removed = false
        self.password = password
        adoptPeerLibrary()
        emit(.membersChanged)
        emit(.libraryChanged)
    }

    /// After joining: the peer's favorites and collections arrive (Recently Deleted stays deleted).
    private func adoptPeerLibrary() {
        guard let p = peer else { return }
        let (theirs, theirColls, theirTrash) = p.lock.withLock { (p.favs, p.colls, p.trashed) }
        lock.withLock {
            for (k, v) in theirs where favs[k] == nil {
                var c = v; c.s.delivery = .synced; favs[k] = c
                if let at = theirTrash[k] { trashed[k] = at }   // deleted there stays deleted here
            }
            for (k, v) in theirColls where colls[k] == nil { colls[k] = v }
        }
    }

    public func removeMember(deviceId: String) async throws {
        if deviceId == self.deviceId { return }
        // Same order of checks as the core: no group, then removed, then not a member.
        guard hasGroup else { throw CoreError.noGroup }
        guard !removed else { throw CoreError.notMember }
        guard let p = peer, p.deviceId == deviceId, linked else { throw CoreError.notFound }
        pwNudge = true
        p.removed = true
        p.emit(.removedFromGroup)
        p.emit(.membersChanged)
        emit(.membersChanged)
        emit(.syncStatusChanged)
    }

    public func changePassword(_ newPassword: String) async throws {
        guard newPassword.count >= 10 else { throw CoreError.invalid(CoreText.l("Use at least 10 characters.")) }
        password = newPassword
        pwNudge = false
        emit(.membersChanged)
    }

    public func revealPassword() async throws -> String? { hasGroup ? password : nil }
    public func renameThisDevice(_ name: String) async throws {
        // Like the core: a name with nothing visible in its first 64 characters is refused.
        let visible = String(String.UnicodeScalarView(name.unicodeScalars.filter { !Self.isControl($0) }.prefix(64)))
        guard !visible.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw CoreError.invalid(CoreText.l("Give this device a name.")) }
        let clean = Self.sanitizedName(name)
        nameLock.withLock { _deviceName = clean }
        emit(.membersChanged)
    }

    /// The core's `sanitize_name`: control characters (Unicode Cc only, so emoji joiners stay)
    /// dropped, at most 64 characters and 128 UTF-8 bytes (cut at a character), trimmed;
    /// "Device" when nothing is left.
    static func sanitizedName(_ name: String) -> String {
        var scalars = Array(name.unicodeScalars.filter { !isControl($0) }.prefix(64))
        while scalars.reduce(0, { $0 + String($1).utf8.count }) > 128 { scalars.removeLast() }
        let s = String(String.UnicodeScalarView(scalars)).trimmingCharacters(in: .whitespacesAndNewlines)
        return s.isEmpty ? "Device" : s
    }

    private static func isControl(_ u: Unicode.Scalar) -> Bool { u.properties.generalCategory == .control }

    /// Has a character that is neither a control character nor white space (the core's check).
    static func hasVisible(_ name: String) -> Bool {
        name.unicodeScalars.contains { !isControl($0) && !$0.properties.isWhitespace }
    }

    public func syncStatus() async -> SyncStatus {
        let pendingCount = lock.withLock { pending.count }
        if !hasGroup || removed { return SyncStatus(phase: .noGroup, onlinePeers: 0, totalPeers: 0, pendingChanges: 0) }
        if _settings.syncPaused { return SyncStatus(phase: .paused, onlinePeers: 0, totalPeers: 1, pendingChanges: pendingCount) }
        if !networkAllowed { return SyncStatus(phase: deviceKind.isComputer ? .offline : .waitingForWiFi, onlinePeers: 0, totalPeers: 1, pendingChanges: pendingCount) }
        let online = canSend ? 1 : 0
        return SyncStatus(phase: pendingCount > 0 ? .syncing : .idle, onlinePeers: online, totalPeers: 1, pendingChanges: pendingCount)
    }

    public func syncNow() async { flush(); peer?.flush() }

    public func setNetworkAllowed(_ allowed: Bool) async {
        networkAllowed = allowed
        lock.withLock { for k in favs.keys where favs[k]?.s.delivery == .sending { favs[k]?.s.delivery = allowed ? .sending : .waiting } }
        emit(.syncStatusChanged)
        emit(.libraryChanged)
        if allowed { flush(); peer?.flush() }
    }

    public func discoveryInfo() async -> DiscoveryInfo? {
        gateOpen ? DiscoveryInfo(serviceType: "_localpocket._tcp", instanceName: "LocalPocket-\(deviceId.prefix(6))", port: 47_600, txt: ["v": "1"]) : nil
    }
    /// The core's network gate: allowed network, not paused, not removed, and a phone only in
    /// the foreground. Advertising and sending invitations need it.
    private var gateOpen: Bool { networkAllowed && !_settings.syncPaused && !removed && (deviceKind.isComputer || foreground) }
    public func peersChanged(_ endpoints: [PeerEndpoint]) async {}
    public func setForeground(_ fg: Bool) async { foreground = fg }

    // MARK: Nearby invites (simulated)

    /// Devices the Nearby list shows (demo mode, previews, screenshots).
    public var demoNearby: [NearbyDevice] = [
        NearbyDevice(id: "demo-iphone", model: "iPhone 17", kind: .iphone, shortCode: "4821", inOtherGroup: false),
        NearbyDevice(id: "demo-mac", model: "MacBook Air", kind: .mac, shortCode: "0937", inOtherGroup: true, canAskToJoin: true),
    ]
    /// How a simulated invitation ends, and after how long.
    public var demoInviteOutcome: InviteOutcome = .joined
    public var demoInviteDelay: Duration = .seconds(2)
    /// An invitation to show on this device (demo mode, screenshots of the prompt).
    public var demoIncoming: IncomingInvite?

    public func nearbyDevices() async -> [NearbyDevice] {
        networkAllowed ? lock.withLock { demoNearby } : []
    }

    /// Invitations sent and not answered or withdrawn yet.
    private var outgoingInvites: Set<UInt64> = []

    public func invite(nearbyId: String, mine: Bool) async throws -> OutgoingInvite {
        guard gateOpen else { throw CoreError.networkNotAllowed }
        guard let d = lock.withLock({ demoNearby.first { $0.id == nearbyId } }) else { throw CoreError.notFound }
        let out = OutgoingInvite(id: UInt64.random(in: 1...1_000_000), number: 47)
        let outcome = demoInviteOutcome, delay = demoInviteDelay
        lock.withLock { _ = outgoingInvites.insert(out.id) }
        Task { [weak self] in
            try? await Task.sleep(for: delay)
            guard let self else { return }
            // Like the core: a withdrawn invitation ends without an answer.
            guard self.lock.withLock({ self.outgoingInvites.remove(out.id) }) != nil else { return }
            if outcome == .joined {
                if !self.hasGroup {
                    // A group made by an invite has a random password nobody needs.
                    self.autoPassword = true
                    self.password = nil
                }
                self.hasGroup = true
                if !mine { self.demoShared = true }
                self.lock.withLock { self.demoNearby.removeAll { $0.id == nearbyId } }
                self.emit(.membersChanged)
                self.emit(.nearbyChanged)
            }
            let joinedName = mine ? "My \(d.model)" : "Anna's \(d.model)"
            self.emit(.inviteAnswered(id: out.id, outcome: outcome, name: outcome == .joined ? joinedName : d.model))
        }
        return out
    }

    public func cancelInvite(id: UInt64) async { _ = lock.withLock { outgoingInvites.remove(id) } }

    public func pendingInvite() async -> IncomingInvite? { demoIncoming }

    private var demoIncomingWasMine = false

    public func answerInvite(id: UInt64, accept: Bool, name: String?) async throws {
        guard demoIncoming?.id == id else { throw CoreError.notFound }
        demoIncomingWasMine = demoIncoming?.mine ?? false
        let invitingPerson = demoIncoming?.personName
        demoIncoming = nil
        emit(.inviteClosed(id: id))
        guard accept else { return }
        try await Task.sleep(for: .milliseconds(500))
        hasGroup = true
        removed = false
        if !demoIncomingWasMine { demoShared = true }
        password = nil          // joined through an invite: the password is never shown here
        // Like the core: "Add my device" takes the inviter's person; a new person names itself
        // if a name is given.
        if demoIncomingWasMine {
            personName = invitingPerson
        } else {
            personName = name.flatMap { Self.hasVisible($0) ? Self.sanitizedName($0) : nil }
        }
        pwNudge = false
        autoPassword = false
        emit(.membersChanged)
        emit(.syncStatusChanged)
    }

    /// Show an invitation here as if a nearby device sent one (demo mode).
    public func simulateIncomingInvite(from name: String = "Wen's Mac", person: String? = "Wen", mine: Bool = false) {
        let inv = IncomingInvite(id: UInt64.random(in: 1...1_000_000), fromName: name, fromKind: .mac, personName: person,
                                 people: mine ? [person].compactMap { $0 } : [person, "Anna"].compactMap { $0 }, number: 47, mine: mine)
        demoIncoming = inv
        emit(.inviteReceived(inv))
    }

    // MARK: Ask to join (simulated)

    /// How a simulated "Ask to join" ends, and after how long.
    public var demoJoinOutcome: InviteOutcome = .joined
    public var demoJoinDelay: Duration = .seconds(2)
    /// A request to show on this device (demo mode, screenshots of the prompt).
    public var demoIncomingJoin: IncomingJoinRequest?
    /// Requests sent and not answered or withdrawn yet.
    private var outgoingJoins: Set<UInt64> = []

    public func askToJoin(nearbyId: String, name: String?) async throws -> OutgoingJoinRequest {
        guard gateOpen else { throw CoreError.networkNotAllowed }
        guard lock.withLock({ demoNearby.contains { $0.id == nearbyId && $0.canAskToJoin } }) else { throw CoreError.notFound }
        let out = OutgoingJoinRequest(id: UInt64.random(in: 1...1_000_000), number: 58)
        let outcome = demoJoinOutcome, delay = demoJoinDelay
        let cleanName = name.flatMap { Self.hasVisible($0) ? Self.sanitizedName($0) : nil }
        lock.withLock { _ = outgoingJoins.insert(out.id) }
        Task { [weak self] in
            try? await Task.sleep(for: delay)
            guard let self else { return }
            // Like the core: a withdrawn request ends without an answer.
            guard self.lock.withLock({ self.outgoingJoins.remove(out.id) }) != nil else { return }
            if outcome == .joined {
                self.hasGroup = true
                self.removed = false
                self.demoShared = true
                self.password = nil
                self.autoPassword = false
                self.pwNudge = false
                if let cleanName { self.personName = cleanName }
                self.lock.withLock { self.demoNearby.removeAll { $0.id == nearbyId } }
                self.emit(.membersChanged)
                self.emit(.nearbyChanged)
            }
            self.emit(.joinRequestAnswered(id: out.id, outcome: outcome))
        }
        return out
    }

    public func cancelJoinRequest(id: UInt64) async { _ = lock.withLock { outgoingJoins.remove(id) } }

    public func pendingJoinRequest() async -> IncomingJoinRequest? { demoIncomingJoin }

    public func answerJoinRequest(id: UInt64, accept: Bool) async throws {
        guard demoIncomingJoin?.id == id else { throw CoreError.notFound }
        demoIncomingJoin = nil
        emit(.joinRequestClosed(id: id))
        guard accept else { return }
        // They join as a new person: this group becomes a shared one.
        hasGroup = true
        demoShared = true
        emit(.membersChanged)
    }

    /// Show an "Ask to join" request here as if a nearby device sent one (demo mode).
    public func simulateIncomingJoinRequest(from name: String = "Anna", kind: DeviceKind = .iphone) {
        let req = IncomingJoinRequest(id: UInt64.random(in: 1...1_000_000), fromName: name, fromKind: kind, number: 58)
        demoIncomingJoin = req
        emit(.joinRequestReceived(req))
    }

    /// The asking side withdrew or the request timed out (demo mode).
    public func simulateJoinRequestClosed() {
        guard let id = demoIncomingJoin?.id else { return }
        demoIncomingJoin = nil
        emit(.joinRequestClosed(id: id))
    }

    // MARK: Settings

    // MARK: Send to … (simulated like the core)

    /// The linked peer when it is another of my devices (teammates are never targets).
    public func sendTargets() async throws -> [SendTarget] {
        guard hasGroup, !removed else { return [] }
        guard linked, let p = peer else { return [] }
        return SendText.ordered([SendTarget(id: p.deviceId, name: p.deviceName, kind: p.deviceKind, online: canSend,
                                            lastSeen: canSend ? Date() : nil)])
    }

    /// Every send that reached this mock's targets: what the share card sent, for tests.
    public private(set) var sentLog: [(targetId: String, items: [SendItem])] = []
    /// Tests: make the next sends throw this (e.g. `.other("unreachable")`, `.sourceMissing`).
    public var sendError: CoreError?

    public func sendItems(to targetId: String, items: [SendItem], progress: SendProgressHandler?) async throws -> SendOutcome {
        if let e = sendError { throw e }
        guard !items.isEmpty, items.count <= 100 else { throw CoreError.invalid("send 1 to 100 items") }
        guard let p = peer, linked, p.deviceId == targetId else { return .refused(.notYourDevice, neededBytes: 0) }
        guard canSend else { throw CoreError.other(CoreText.l("The other device didn't answer in time. Try again.")) }
        for i in items where !i.kind.isTextual {
            guard let u = i.fileURL, FileManager.default.fileExists(atPath: u.path) else { throw CoreError.sourceMissing }
        }
        guard await p.settings().historyEnabled else { return .refused(.historyOff, neededBytes: 0) }
        let total = items.reduce(Int64(0)) { sum, i in
            sum + (i.fileURL.flatMap { ((try? FileManager.default.attributesOfItem(atPath: $0.path))?[.size] as? NSNumber)?.int64Value } ?? 0)
        }
        progress?(0, total)
        lock.withLock { sentLog.append((targetId, items)) }
        let ids = p.simulateSentArrival(items, fromDeviceId: deviceId, fromName: deviceName)
        progress?(total, total)
        return .sent(stored: ids.count, failed: 0)
    }

    /// Mock kit: present while in a group with a target.
    public func sendKit() async throws -> Data? {
        hasGroup && !removed ? Data("mock-send-kit:\(deviceId)".utf8) : nil
    }

    /// Items sent here from `fromName` arrive like the core makes them: History entries marked
    /// `sent`, files already downloaded with no expiry, then `.sentItemsArrived` (oldest first).
    @discardableResult
    public func simulateSentArrival(_ items: [SendItem], fromDeviceId: String = "mock-iphone", fromName: String = "iPhone 17") -> [String] {
        guard lock.withLock({ _settings.historyEnabled }) else { return [] }
        var ids: [String] = []
        let now = Date()
        for (n, i) in items.enumerated() {
            let id = Self.newId()
            let textual = i.kind.isTextual
            var size: Int64 = 0
            var data = Data()
            if !textual, let u = i.fileURL, let d = try? Data(contentsOf: u, options: .mappedIfSafe) { data = d; size = Int64(d.count) }
            let text = textual ? (i.text ?? "") : (i.name ?? i.fileURL?.lastPathComponent ?? CoreText.kindWord(i.kind))
            if textual { size = Int64(text.utf8.count) }
            let c = HistoryClip(id: id, kind: i.kind, text: text, sourceApp: nil, copiedAt: now.addingTimeInterval(Double(n) * 0.001), byteSize: size,
                                storedAs: textual ? CoreText.storedTextCharacters(text.count) : CoreText.storedExpired,
                                pinned: false, sourceMissing: false, favorited: false, fromDevice: fromName,
                                receivedFile: textual ? nil : ReceivedFile(requested: true, downloaded: true, expiresAt: Date(timeIntervalSince1970: 0)),
                                mime: i.mime, sent: true)
            if !textual {
                let u = sentFileURL(id, name: text)
                try? FileManager.default.createDirectory(at: u.deletingLastPathComponent(), withIntermediateDirectories: true)
                try? data.write(to: u)
            }
            lock.withLock {
                clips.insert(c, at: 0)
                if let t = i.thumb, !textual { clipThumbs[id] = t }
            }
            ids.append(id)
        }
        emit(.historyChanged)
        emit(.sentItemsArrived(fromDeviceId: fromDeviceId, fromName: fromName, clipIds: ids))
        return ids
    }

    // MARK: Computer clip → phone clipboard (test-controlled)

    /// What `desktopClipForClipboard` answers (tests set it; the real rule lives in the core).
    /// Answers nil when the settings are off or the clip was marked applied, like the core.
    public var desktopClipAnswer: DesktopClip? {
        get { lock.withLock { _desktopClipAnswer } }
        set { lock.withLock { _desktopClipAnswer = newValue } }
    }
    private var _desktopClipAnswer: DesktopClip?
    /// Ids passed to `markDesktopClipApplied`, in order.
    public var appliedDesktopClips: [String] { lock.withLock { _appliedDesktopClips } }
    private var _appliedDesktopClips: [String] = []
    /// How many times `desktopClipForClipboard` was asked.
    public var desktopClipAsks: Int { lock.withLock { _desktopClipAsks } }
    private var _desktopClipAsks = 0

    public func desktopClipForClipboard() async -> DesktopClip? {
        lock.withLock {
            _desktopClipAsks += 1
            let s = _settings
            guard s.clipboardSync, s.historyEnabled, s.desktopClipToClipboard,
                  let a = _desktopClipAnswer, !_appliedDesktopClips.contains(a.clip.id) else { return nil }
            return a
        }
    }

    public func markDesktopClipApplied(id: String) async {
        lock.withLock { _appliedDesktopClips.append(id) }
    }

    // MARK: Phone copy → computer clipboard (test-controlled)

    /// What `takePhoneClipForClipboard` answers once (tests set it; the real rule lives in the
    /// core). Nil when the settings are off, the clip was taken already, or `localChangeMs` is
    /// at or after its copy time, like the core.
    public var phoneClipAnswer: HistoryClip? {
        get { lock.withLock { _phoneClipAnswer } }
        set { lock.withLock { _phoneClipAnswer = newValue } }
    }
    private var _phoneClipAnswer: HistoryClip?
    /// Ids `takePhoneClipForClipboard` returned, in order.
    public var takenPhoneClips: [String] { lock.withLock { _takenPhoneClips } }
    private var _takenPhoneClips: [String] = []
    /// The `localChangeMs` of each ask, in order.
    public var phoneClipAsks: [Int64] { lock.withLock { _phoneClipAsks } }
    private var _phoneClipAsks: [Int64] = []

    public func takePhoneClipForClipboard(localChangeMs: Int64) async -> HistoryClip? {
        lock.withLock {
            _phoneClipAsks.append(localChangeMs)
            let s = _settings
            guard s.clipboardSync, s.historyEnabled, s.desktopClipToClipboard,
                  let c = _phoneClipAnswer, !_takenPhoneClips.contains(c.id) else { return nil }
            let copiedMs = Int64(c.copiedAt.timeIntervalSince1970 * 1000)
            if localChangeMs > 0, localChangeMs >= copiedMs { return nil }
            _takenPhoneClips.append(c.id)
            return c
        }
    }

    /// Tests: emits `.historyChanged` (a download finished, a clip arrived).
    public func simulateHistoryChanged() { emit(.historyChanged) }

    public func settings() async -> Settings { _settings }
    public func updateSettings(_ s: Settings) async throws {
        var s = s
        s.clipFileMinutes = min(max(s.clipFileMinutes, 1), 24 * 60)   // the core keeps 1 minute … 1 day
        _settings = s
        emit(.syncStatusChanged)
        if !s.syncPaused { flush() }
        // Like the core: a bigger limit (or sharing turned back on) starts what now qualifies.
        autoDownloadClips()
    }
    public func storageReport() async throws -> StorageReport {
        let fav = lock.withLock { favs.values.compactMap { $0.s.localState == .local ? $0.s.byteSize : nil }.reduce(0, +) }
        return StorageReport(favoritesBytes: fav, historyCacheBytes: 212 * 1_048_576, historyCacheLimitBytes: Int64(_settings.historyCacheLimitMB) * 1_048_576,
                             trashBytes: 0, partialBytes: 0, databaseBytes: 4 * 1_048_576)
    }
    public func runMaintenance() async throws {}

    public func clipContent(id: String) async throws -> ClipContent {
        guard let c = lock.withLock({ clips.first { $0.id == id } }) else { throw CoreError.notFound }
        if c.kind.isTextual { return .text(c.text) }
        if c.sourceMissing || c.nameOnly { return .unavailable }
        if c.sent, !c.kind.isTextual {
            let url = sentFileURL(c.id, name: c.text)
            return FileManager.default.fileExists(atPath: url.path) ? .file(url) : .unavailable
        }
        if let r = c.receivedFile {
            // Like the core: a copy from another device is a file only once downloaded.
            let url = receivedFileURL(c.id)
            return r.downloaded && FileManager.default.fileExists(atPath: url.path) ? .file(url) : .unavailable
        }
        let url = filesDir.appendingPathComponent(c.text)
        if !FileManager.default.fileExists(atPath: url.path) { try? Data("FaveShare sample clip".utf8).write(to: url) }
        return .file(url)
    }

    // MARK: Clipboard batches (like the core: docs/batch-clipboard.md)

    /// What the app told this mock about the clipboard, in order, for tests:
    /// "batch <n files>", "written <count>", "changed <count>".
    public private(set) var clipboardLog: [String] = []
    /// The batch on the clipboard: its files, the count of its write, and when it was replaced.
    public private(set) var clipboardBatch: (files: [ClipboardFile], change: Int?, replaced: Bool)?

    /// How long after a send the next one joins its batch (the core: 1 minute); tests shorten it.
    public var clipboardJoinSeconds: TimeInterval = 60
    /// When the batch on the clipboard last took a send (nil: not made by sends).
    private var batchSentAt: Date?

    public func filesForClipboard(ids: [String]) async throws -> [ClipboardFile] {
        try await makeBatch(ids: ids, sent: false)
    }

    public func filesForSentClipboard(ids: [String]) async throws -> [ClipboardFile] {
        try await makeBatch(ids: ids, sent: true)
    }

    private func makeBatch(ids: [String], sent: Bool) async throws -> [ClipboardFile] {
        let window = clipboardJoinSeconds
        let joined: [ClipboardFile]? = lock.withLock {
            guard sent, let b = clipboardBatch, !b.replaced, let at = batchSentAt,
                  Date().timeIntervalSince(at) <= window else { return nil }
            return b.files
        }
        var out: [ClipboardFile] = []
        var taken = Set((joined ?? []).map { $0.url.lastPathComponent.lowercased() })
        let dirIndex = lock.withLock { joined == nil ? clipboardLog.count : (clipboardBatchDir ?? clipboardLog.count) }
        for id in ids {
            guard let c = lock.withLock({ clips.first { $0.id == id } }), !c.kind.isTextual, c.fromDevice != nil,
                  case .file(let src) = try await clipContent(id: id) else { continue }
            // Unique names within the batch ("Photo.jpg", "Photo 2.jpg"), like the core.
            var name = src.lastPathComponent
            let stem = (name as NSString).deletingPathExtension, ext = (name as NSString).pathExtension
            var k = 2
            while taken.contains(name.lowercased()) { name = ext.isEmpty ? "\(stem) \(k)" : "\(stem) \(k).\(ext)"; k += 1 }
            taken.insert(name.lowercased())
            let dir = filesDir.appendingPathComponent("batch-\(dirIndex)", isDirectory: true)
            try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            let dest = dir.appendingPathComponent(name)
            try? FileManager.default.removeItem(at: dest)
            if (try? FileManager.default.linkItem(at: src, to: dest)) == nil { try? FileManager.default.copyItem(at: src, to: dest) }
            out.append(ClipboardFile(clipId: id, url: dest, named: true))
        }
        if out.isEmpty {
            lock.withLock { clipboardLog.append("batch 0") }
            return out
        }
        let all = (joined ?? []) + out
        lock.withLock {
            clipboardLog.append(joined == nil ? "batch \(out.count)" : "joined \(out.count) to \(all.count)")
            clipboardBatch = (all, nil, false)
            clipboardBatchDir = dirIndex
            batchSentAt = sent ? Date() : nil
        }
        return all
    }
    private var clipboardBatchDir: Int?

    public func clipboardWritten(change: Int) async {
        lock.withLock {
            clipboardLog.append("written \(change)")
            if var b = clipboardBatch, !b.replaced { b.change = change; clipboardBatch = b }
        }
    }

    public func clipboardChanged(change: Int) async {
        lock.withLock {
            clipboardLog.append("changed \(change)")
            if var b = clipboardBatch, !b.replaced, b.change != change { b.replaced = true; clipboardBatch = b }
        }
    }

    // MARK: Helpers

    static func newId() -> String { UUID().uuidString.lowercased().replacingOccurrences(of: "-", with: "") }
    static func oneLineStatic(_ s: String) -> String { s.split(whereSeparator: \.isNewline).joined(separator: " ") }
    private func oneLine(_ s: String) -> String { Self.oneLineStatic(s) }
    static func bytes(_ n: Int64) -> String { ByteCountFormatter.string(fromByteCount: n, countStyle: .file) }
    static func kind(forExtension e: String) -> FavoriteKind {
        switch e.lowercased() {
        case "png", "jpg", "jpeg", "heic", "gif", "webp", "tiff": return .image
        case "mp4", "mov", "m4v": return .video
        default: return .file
        }
    }

    private func summary(kind: FavoriteKind, title: String, subtitle: String, coll: String?) -> FavoriteSummary {
        FavoriteSummary(id: Self.newId(), kind: kind, title: title, subtitle: subtitle, collectionId: coll, pinned: false,
                        delivery: .onlyHere, localState: kind.isTextual ? .none : .local, byteSize: nil, thumbnailURL: nil, updatedAt: Date())
    }

    private func seedSample() {
        // Fixed ids so linked mocks share the same sample library.
        let sales = "c0000000000000000000000000000001", replies = "c0000000000000000000000000000002"
        let images = "c0000000000000000000000000000003", code = "c0000000000000000000000000000004"
        for (i, (id, name)) in [(sales, "School"), (replies, "Recipes"), (images, "Photos"), (code, "Tech help")].enumerated() {
            colls[id] = CollectionInfo(id: id, name: name, parentId: nil, colorIndex: i, count: 0)
        }
        let isPhone = deviceKind.isPhone
        func f(_ n: Int, _ kind: FavoriteKind, _ title: String, _ sub: String, _ coll: String?, body: String? = nil, size: Int64? = nil,
               file: String? = nil, info: String? = nil, pinned: Bool = false, tags: [String] = [], origin: String = "MacBook", ageDays: Double) {
            let id = String(format: "f%031d", n)
            var s = FavoriteSummary(id: id, kind: kind, title: title, subtitle: sub, collectionId: coll, pinned: pinned, delivery: .synced,
                                    localState: kind.isTextual ? .none : .local, byteSize: size, thumbnailURL: nil,
                                    updatedAt: Date().addingTimeInterval(-ageDays * 86400))
            if isPhone, let size, size > 20 * 1_048_576 { s.localState = .remote }
            favs[id] = Fav(s: s, body: body, tags: tags, filename: file, info: info, created: s.updatedAt, origin: origin)
        }
        let intro = "Pickup is at 3:15 at the north gate. Grandma has the pickup card on Tuesdays and Thursdays, and Leo has swimming on Fridays."
        f(1, .text, "School pickup", oneLine(intro), sales, body: intro, pinned: true, tags: ["school"], ageDays: 13)
        f(2, .file, "Uniform price list 2026 Q4.pdf", "PDF · 6 pages · 2.4 MB", sales, size: 2_400_000, file: "Uniform price list 2026 Q4.pdf", info: "6 pages", pinned: true, tags: ["uniform"], ageDays: 22)
        f(3, .video, "School play.mp4", "\(CoreText.kindWord(.video)) · 2:14 · 486 MB", sales, size: 486_000_000, file: "School play.mp4", info: "2:14", tags: ["play"], ageDays: 0.1)
        f(4, .image, "Birthday banner.png", "\(CoreText.kindWord(.image)) · 2400×1200 · 3.1 MB", images, size: 3_100_000, file: "Birthday banner.png", info: "2400×1200", tags: ["birthday"], origin: "iPhone", ageDays: 5)
        let a = "Bake at 180 °C for 45 minutes, then leave it on a cooling rack for 20 minutes."
        let b = "Bake at 175 °C for 50 minutes and cover the edges with foil after half an hour."
        f(5, .text, "Grandma's apple pie", a, replies, body: a, tags: ["baking"], ageDays: 28)
        let zh = "五花肉切块焯水，冰糖炒出糖色，加生抽、老抽和八角，小火炖一个小时，最后大火收汁。"
        f(6, .text, "红烧肉（外婆版）", zh, replies, body: zh, tags: ["zh"], origin: "iPhone", ageDays: 7)
        f(7, .link, "Uniform pricing", "https://uniforms.example/pricing", sales, body: "https://uniforms.example/pricing", ageDays: 23)
        f(8, .code, "Restart the router", "ssh admin@192.168.1.1 reboot", code, body: "ssh admin@192.168.1.1 reboot", tags: ["wifi"], ageDays: 56)
        let conflictId = String(format: "f%031d", 5)
        favs[conflictId]?.s.delivery = .conflict
        conflicts[conflictId] = ConflictInfo(field: "body",
                                             a: ConflictVersion(deviceName: "MacBook", editedAt: Date().addingTimeInterval(-3600), text: a),
                                             b: ConflictVersion(deviceName: "iPhone", editedAt: Date().addingTimeInterval(-3420), text: b))
        if !isPhone {
            let now = Date()
            clips = [
                HistoryClip(id: Self.newId(), kind: .link, text: "https://example.com/recipes/lemon-drizzle", sourceApp: "Safari", copiedAt: now.addingTimeInterval(-120), byteSize: 41, storedAs: CoreText.storedTextBytes(41), pinned: false, sourceMissing: false, favorited: false),
                HistoryClip(id: Self.newId(), kind: .text, text: "Happy birthday, Grandpa! We all miss you and can't wait to see you this summer.", sourceApp: "Messages", copiedAt: now.addingTimeInterval(-360), byteSize: 79, storedAs: CoreText.storedTextCharacters(79), pinned: false, sourceMissing: false, favorited: false),
                HistoryClip(id: Self.newId(), kind: .image, text: "Screenshot 10.42.png", sourceApp: "Screenshot", copiedAt: now.addingTimeInterval(-840), byteSize: 1_200_000, storedAs: CoreText.storedCachedCopy(Self.bytes(1_200_000)), pinned: false, sourceMissing: false, favorited: false),
                HistoryClip(id: Self.newId(), kind: .video, text: "Kids at the lake.mov", sourceApp: "Finder", copiedAt: now.addingTimeInterval(-3600), byteSize: 1_300_000_000, storedAs: CoreText.storedReference, pinned: false, sourceMissing: false, favorited: false),
                HistoryClip(id: Self.newId(), kind: .code, text: "ping 10.0.0.1", sourceApp: "Terminal", copiedAt: now.addingTimeInterval(-7200), byteSize: 13, storedAs: CoreText.storedTextCharacters(13), pinned: false, sourceMissing: false, favorited: false),
                HistoryClip(id: Self.newId(), kind: .file, text: "Boarding passes.pdf", sourceApp: "Finder", copiedAt: now.addingTimeInterval(-90000), byteSize: nil, storedAs: CoreText.storedReferenceMissing, pinned: false, sourceMissing: true, favorited: false),
            ]
        } else {
            clips = [
                HistoryClip(id: Self.newId(), kind: .text, text: "Can you send me the pie recipe?", sourceApp: nil, copiedAt: Date().addingTimeInterval(-180), byteSize: 31, storedAs: CoreText.storedTextCharacters(31), pinned: false, sourceMissing: false, favorited: false),
            ]
        }
    }
}
