import Foundation

/// In-memory `LocalPocketCore` for UI work, previews and UI tests.
///
/// Seeded with the same sample library as the web prototype. Two instances can be linked with
/// `MockCore.link(_:_:)`: changes on one then appear on the other after `syncDelay`, unless the
/// network is not allowed on either side, in which case they queue and flush on reconnect.
public final class MockCore: LocalPocketCore, @unchecked Sendable {
    public let deviceId: String
    public private(set) var deviceName: String
    public let deviceKind: DeviceKind
    public var syncDelay: Duration = .milliseconds(900)

    private let lock = NSLock()
    private var favs: [String: Fav] = [:]
    private var colls: [String: CollectionInfo] = [:]
    private var clips: [HistoryClip] = []
    private var trashed: [String: Date] = [:]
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
        self.deviceName = deviceName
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

    private var linked: Bool { hasGroup && !removed && peer != nil }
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
        Task { [weak self] in
            guard let self else { return }
            try? await Task.sleep(for: self.syncDelay)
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

    private func receive(_ f: Fav, fromName: String, announce: Bool) {
        var copy = f
        copy.s.delivery = .synced
        if deviceKind == .iphone || deviceKind == .ipad, let size = f.s.byteSize, size > Int64(max(_settings.phoneAutoDownloadMB, 0)) * 1_048_576, _settings.phoneAutoDownloadMB >= 0, !f.s.kind.isTextual {
            copy.s.localState = .remote
        }
        lock.withLock { favs[f.s.id] = copy }
        if announce { emit(.itemArrived(id: f.s.id, title: f.s.title, fromDevice: fromName)) }
    }

    // MARK: Favorites

    public func favorites(_ q: FavoriteQuery) async throws -> [FavoriteSummary] {
        let needle = q.text.trimmingCharacters(in: .whitespaces).lowercased()
        let all: [FavoriteSummary] = lock.withLock {
            favs.values.filter { f in
                trashed[f.s.id] == nil
                    && (q.collectionId == nil ? (!q.unsortedOnly || f.s.collectionId == nil) : f.s.collectionId == q.collectionId)
                    && q.kind.matches(f.s.kind)
                    && (needle.isEmpty || [f.s.title, f.body ?? "", f.notes, f.tags.joined(separator: " "), f.filename ?? ""]
                        .joined(separator: " ").lowercased().contains(needle))
            }.map(\.s)
        }
        let sorted = all.sorted { ($0.pinned ? 1 : 0, $0.updatedAt) > ($1.pinned ? 1 : 0, $1.updatedAt) }
        return Array(sorted.dropFirst(q.offset).prefix(q.limit))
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
        return FavoriteDetail(summary: f.s, body: f.body, notes: f.notes, tags: f.tags, filename: f.filename, mime: f.mime, info: f.info,
                              fileURL: url, keepOffline: f.keepOffline, createdAt: f.created, originDeviceName: f.origin,
                              deliveries: deliveries, conflict: lock.withLock { conflicts[id] })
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
        let t = (title?.isEmpty == false ? title! : Self.defaultTitle(trimmed))
        return add(Fav(s: summary(kind: kind, title: t, subtitle: oneLine(trimmed), coll: collectionId), body: trimmed, origin: deviceName))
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
        let dup = lock.withLock { favs.values.first { $0.filename == name && $0.s.byteSize == size } }
        var s = summary(kind: kind, title: title ?? name, subtitle: "\(CoreText.kindWord(kind)) · \(Self.bytes(size))", coll: collectionId)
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

    public func update(id: String, title: String?, body: String?, notes: String?) async throws {
        mutate([id]) { f in
            if let title { f.s.title = title }
            if let body { f.body = body; f.s.subtitle = MockCore.oneLineStatic(body) }
            if let notes { f.notes = notes }
        }
    }
    public func setTags(id: String, tags: [String]) async throws { mutate([id]) { $0.tags = tags } }
    public func move(ids: [String], toCollection c: String?) async throws { mutate(ids) { $0.s.collectionId = c } }
    public func setPinned(id: String, pinned: Bool) async throws { mutate([id]) { $0.s.pinned = pinned } }

    public func delete(ids: [String]) async throws {
        let now = Date()
        lock.withLock { ids.forEach { trashed[$0] = now } }
        emit(.libraryChanged)
        replicate(ids) { p in p.lock.withLock { ids.forEach { p.trashed[$0] = now } } }
    }

    public func restore(ids: [String]) async throws {
        lock.withLock { ids.forEach { trashed.removeValue(forKey: $0) } }
        emit(.libraryChanged)
        replicate(ids) { p in p.lock.withLock { ids.forEach { p.trashed.removeValue(forKey: $0) } } }
    }

    public func purge(ids: [String]) async throws {
        lock.withLock { ids.forEach { trashed.removeValue(forKey: $0); favs.removeValue(forKey: $0) } }
        emit(.libraryChanged)
        replicate([]) { p in p.lock.withLock { ids.forEach { p.trashed.removeValue(forKey: $0); p.favs.removeValue(forKey: $0) } } }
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
            }.sorted { $0.name < $1.name }
        }
    }

    public func createCollection(name: String, parentId: String?) async throws -> String {
        let id = Self.newId()
        let c = CollectionInfo(id: id, name: name, parentId: parentId, colorIndex: lock.withLock { colls.count } % 6, count: 0)
        lock.withLock { colls[id] = c }
        emit(.libraryChanged)
        replicate([]) { p in p.lock.withLock { p.colls[id] = c } }
        return id
    }

    public func renameCollection(id: String, name: String) async throws {
        lock.withLock { colls[id]?.name = name }
        emit(.libraryChanged)
        replicate([]) { p in p.lock.withLock { p.colls[id]?.name = name } }
    }

    public func setCollectionTeam(id: String, team: Bool) async throws {
        lock.withLock { colls[id]?.team = team }
        emit(.libraryChanged)
        replicate([]) { p in p.lock.withLock { p.colls[id]?.team = team } }
    }

    public func deleteCollection(id: String, deleteContents: Bool) async throws {
        let members = lock.withLock { favs.values.filter { $0.s.collectionId == id }.map(\.s.id) }
        if deleteContents { try await delete(ids: members) } else { try await move(ids: members, toCollection: nil) }
        lock.withLock { _ = colls.removeValue(forKey: id) }
        emit(.libraryChanged)
        replicate([]) { p in _ = p.lock.withLock { p.colls.removeValue(forKey: id) } }
    }

    // MARK: Files

    @discardableResult
    public func ensureLocal(favoriteId: String) async throws -> AssetLocalState {
        guard networkAllowed else { throw CoreError.networkNotAllowed }
        guard let f = lock.withLock({ favs[favoriteId] }) else { throw CoreError.notFound }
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
        let n = search.lowercased()
        return lock.withLock { clips.filter { n.isEmpty || $0.text.lowercased().contains(n) } }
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
        if let first = lock.withLock({ clips.first }), first.text == text {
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
        if c.sourceMissing { throw CoreError.sourceMissing }
        let id: String
        if c.kind.isTextual {
            id = try await createText(title: nil, body: c.text, kind: c.kind, collectionId: nil)
        } else {
            var s = summary(kind: c.kind, title: c.text, subtitle: "\(CoreText.kindWord(c.kind)) · \(Self.bytes(c.byteSize ?? 0))", coll: nil)
            s.byteSize = c.byteSize
            s.localState = .local
            id = add(Fav(s: s, filename: c.text, origin: deviceName))
        }
        lock.withLock { if let i = clips.firstIndex(where: { $0.id == clipId }) { clips[i].favorited = true } }
        emit(.historyChanged)
        let dup = lock.withLock { favs.values.first { $0.s.id != id && $0.s.title == c.text } }
        return SaveResult(favoriteId: id, alreadyIn: dup.map { d in lock.withLock { d.s.collectionId.flatMap { colls[$0]?.name } ?? CoreText.unsorted } })
    }

    public func setClipPinned(id: String, pinned: Bool) async throws {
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
        return GroupState(hasGroup: (hasGroup && !removed) || demoShared, members: members, passwordChangeRecommended: pwNudge, removedFromGroup: removed,
                          myPersonName: personName, isTeam: demoShared, inShared: demoShared)
    }

    public func createGroup(password: String, personName: String?) async throws {
        guard password.count >= 10 else { throw CoreError.invalid(CoreText.l("Use at least 10 characters.")) }
        self.password = password
        self.personName = personName
        hasGroup = true
        emit(.membersChanged)
    }

    /// Mock: the code a linked peer would show (fixed, so UI tests can type it).
    public static let demoDeviceCode = "K7Q2-M9XD"
    private var personName: String?

    public func newDeviceCode() async throws -> String { Self.demoDeviceCode }

    public func leaveGroup() async throws {
        hasGroup = false
        demoShared = false
        emit(.membersChanged)
    }

    /// Demo: in a shared group (other people).
    public var demoShared = false

    public func leaveSharedGroup() async throws {
        demoShared = false
        emit(.membersChanged)
    }

    public func removePerson(personId: String) async throws { emit(.membersChanged) }

    public func newInvite(myDevice: Bool) async throws -> Invite {
        Invite(code: Self.demoDeviceCode, myDevice: myDevice, expiresAt: Date().addingTimeInterval(600), port: 47_600)
    }

    public func joinWithInvite(endpoint: PeerEndpoint, code: String, name: String?) async throws {
        try await Task.sleep(for: .milliseconds(400))
        guard code.uppercased().filter({ $0.isLetter || $0.isNumber }) == Self.demoDeviceCode.filter({ $0 != "-" }) else {
            throw CoreError.wrongDeviceCode
        }
        hasGroup = true
        removed = false
        if let p = peer {
            let theirs = p.lock.withLock { p.favs }
            lock.withLock { for (k, v) in theirs where favs[k] == nil { var c = v; c.s.delivery = .synced; favs[k] = c } }
        }
        emit(.membersChanged)
        emit(.libraryChanged)
    }

    public func downloadClip(id: String) async throws { emit(.historyChanged) }
    private var clipThumbs: [String: Data] = [:]
    public func setClipThumbnail(id: String, jpeg: Data) async throws { clipThumbs[id] = jpeg }
    public func clipThumbnail(id: String) async -> Data? { clipThumbs[id] }

    public func setPersonName(_ name: String) async throws {
        personName = name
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
            personName = name
        }
        hasGroup = true
        removed = false
        self.password = password
        if let p = peer {
            let theirs = p.lock.withLock { p.favs }
            lock.withLock { for (k, v) in theirs where favs[k] == nil { var c = v; c.s.delivery = .synced; favs[k] = c } }
        }
        emit(.membersChanged)
        emit(.libraryChanged)
    }

    public func removeMember(deviceId: String) async throws {
        guard let p = peer, p.deviceId == deviceId else { return }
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

    public func revealPassword() async throws -> String? { password }
    public func renameThisDevice(_ name: String) async throws { deviceName = name; emit(.membersChanged) }

    public func syncStatus() async -> SyncStatus {
        let pendingCount = lock.withLock { pending.count }
        if !hasGroup || removed { return SyncStatus(phase: .noGroup, onlinePeers: 0, totalPeers: 0, pendingChanges: 0) }
        if _settings.syncPaused { return SyncStatus(phase: .paused, onlinePeers: 0, totalPeers: 1, pendingChanges: pendingCount) }
        if !networkAllowed { return SyncStatus(phase: deviceKind == .mac ? .offline : .waitingForWiFi, onlinePeers: 0, totalPeers: 1, pendingChanges: pendingCount) }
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
        networkAllowed ? DiscoveryInfo(serviceType: "_localpocket._tcp", instanceName: "LocalPocket-\(deviceId.prefix(6))", port: 47_600, txt: ["v": "1"]) : nil
    }
    public func peersChanged(_ endpoints: [PeerEndpoint]) async {}
    public func setForeground(_ fg: Bool) async { foreground = fg }

    // MARK: Nearby invites (simulated)

    /// Devices the Nearby list shows (demo mode, previews, screenshots).
    public var demoNearby: [NearbyDevice] = [
        NearbyDevice(id: "demo-iphone", model: "iPhone 17", kind: .iphone, shortCode: "4821", inOtherGroup: false),
        NearbyDevice(id: "demo-mac", model: "MacBook Air", kind: .mac, shortCode: "0937", inOtherGroup: true),
    ]
    /// How a simulated invitation ends, and after how long.
    public var demoInviteOutcome: InviteOutcome = .joined
    public var demoInviteDelay: Duration = .seconds(2)
    /// An invitation to show on this device (demo mode, screenshots of the prompt).
    public var demoIncoming: IncomingInvite?

    public func nearbyDevices() async -> [NearbyDevice] {
        networkAllowed ? lock.withLock { demoNearby } : []
    }

    public func invite(nearbyId: String, mine: Bool) async throws -> OutgoingInvite {
        guard networkAllowed else { throw CoreError.networkNotAllowed }
        guard let d = lock.withLock({ demoNearby.first { $0.id == nearbyId } }) else { throw CoreError.notFound }
        let out = OutgoingInvite(id: UInt64.random(in: 1...1_000_000), number: 47)
        let outcome = demoInviteOutcome, delay = demoInviteDelay
        Task { [weak self] in
            try? await Task.sleep(for: delay)
            guard let self else { return }
            if outcome == .joined {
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

    public func cancelInvite(id: UInt64) async {}

    public func pendingInvite() async -> IncomingInvite? { demoIncoming }

    private var demoIncomingWasMine = false

    public func answerInvite(id: UInt64, accept: Bool, name: String?) async throws {
        guard demoIncoming?.id == id else { throw CoreError.notFound }
        demoIncomingWasMine = demoIncoming?.mine ?? false
        demoIncoming = nil
        emit(.inviteClosed(id: id))
        guard accept else { return }
        try await Task.sleep(for: .milliseconds(500))
        hasGroup = true
        removed = false
        if !demoIncomingWasMine { demoShared = true }
        if let name, !name.isEmpty, demoIncomingWasMine == false { personName = name }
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

    // MARK: Settings

    public func settings() async -> Settings { _settings }
    public func updateSettings(_ s: Settings) async throws {
        _settings = s
        emit(.syncStatusChanged)
        if !s.syncPaused { flush() }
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
        let url = filesDir.appendingPathComponent(c.text)
        if !FileManager.default.fileExists(atPath: url.path) { try? Data("FaveShare sample clip".utf8).write(to: url) }
        return .file(url)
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
        for (i, (id, name)) in [(sales, "Sales kit"), (replies, "Quick replies"), (images, "Product images"), (code, "Snippets")].enumerated() {
            colls[id] = CollectionInfo(id: id, name: name, parentId: nil, colorIndex: i, count: 0)
        }
        let isPhone = deviceKind == .iphone || deviceKind == .ipad
        func f(_ n: Int, _ kind: FavoriteKind, _ title: String, _ sub: String, _ coll: String?, body: String? = nil, size: Int64? = nil,
               file: String? = nil, info: String? = nil, pinned: Bool = false, tags: [String] = [], origin: String = "MacBook", ageDays: Double) {
            let id = String(format: "f%031d", n)
            var s = FavoriteSummary(id: id, kind: kind, title: title, subtitle: sub, collectionId: coll, pinned: pinned, delivery: .synced,
                                    localState: kind.isTextual ? .none : .local, byteSize: size, thumbnailURL: nil,
                                    updatedAt: Date().addingTimeInterval(-ageDays * 86400))
            if isPhone, let size, size > 20 * 1_048_576 { s.localState = .remote }
            favs[id] = Fav(s: s, body: body, tags: tags, filename: file, info: info, created: s.updatedAt, origin: origin)
        }
        let intro = "Northwind Studio designs and builds custom furniture for offices and homes. We handle measuring, production and installation, usually within 3–4 weeks."
        f(1, .text, "Company intro, short", oneLine(intro), sales, body: intro, pinned: true, tags: ["intro"], ageDays: 13)
        f(2, .file, "Price list 2026 Q4.pdf", "PDF · 6 pages · 2.4 MB", sales, size: 2_400_000, file: "Price list 2026 Q4.pdf", info: "6 pages", pinned: true, tags: ["pricing"], ageDays: 22)
        f(3, .video, "Product demo.mp4", "\(CoreText.kindWord(.video)) · 2:14 · 486 MB", sales, size: 486_000_000, file: "Product demo.mp4", info: "2:14", tags: ["demo"], ageDays: 0.1)
        f(4, .image, "Winter promo banner.png", "\(CoreText.kindWord(.image)) · 2400×1200 · 3.1 MB", images, size: 3_100_000, file: "Winter promo banner.png", info: "2400×1200", tags: ["promo"], origin: "iPhone", ageDays: 5)
        let a = "Orders ship within 2 business days. You will get a tracking link by email."
        let b = "Orders ship within 1–2 business days, and express delivery is available."
        f(5, .text, "Reply: shipping times", a, replies, body: a, tags: ["support"], ageDays: 28)
        let zh = "我们的课程每周两次，每次 90 分钟，小班教学（不超过 8 人）。试听课免费，欢迎预约。"
        f(6, .text, "课程介绍（家长版）", zh, replies, body: zh, tags: ["zh"], origin: "iPhone", ageDays: 7)
        f(7, .link, "Pricing page", "https://northwind.example/pricing", sales, body: "https://northwind.example/pricing", ageDays: 23)
        f(8, .code, "Deploy command", "git pull && npm ci && npm run build", code, body: "git pull && npm ci && npm run build", tags: ["ops"], ageDays: 56)
        let conflictId = String(format: "f%031d", 5)
        favs[conflictId]?.s.delivery = .conflict
        conflicts[conflictId] = ConflictInfo(field: "body",
                                             a: ConflictVersion(deviceName: "MacBook", editedAt: Date().addingTimeInterval(-3600), text: a),
                                             b: ConflictVersion(deviceName: "iPhone", editedAt: Date().addingTimeInterval(-3420), text: b))
        if !isPhone {
            let now = Date()
            clips = [
                HistoryClip(id: Self.newId(), kind: .link, text: "https://docs.northwind.example/onboarding", sourceApp: "Safari", copiedAt: now.addingTimeInterval(-120), byteSize: 41, storedAs: CoreText.storedTextBytes(41), pinned: false, sourceMissing: false, favorited: false),
                HistoryClip(id: Self.newId(), kind: .text, text: "Thanks for reaching out! Our team will get back to you within one business day.", sourceApp: "Mail", copiedAt: now.addingTimeInterval(-360), byteSize: 79, storedAs: CoreText.storedTextCharacters(79), pinned: false, sourceMissing: false, favorited: false),
                HistoryClip(id: Self.newId(), kind: .image, text: "Screenshot 10.42.png", sourceApp: "Screenshot", copiedAt: now.addingTimeInterval(-840), byteSize: 1_200_000, storedAs: CoreText.storedCachedCopy(Self.bytes(1_200_000)), pinned: false, sourceMissing: false, favorited: false),
                HistoryClip(id: Self.newId(), kind: .video, text: "Showroom walkthrough.mov", sourceApp: "Finder", copiedAt: now.addingTimeInterval(-3600), byteSize: 1_300_000_000, storedAs: CoreText.storedReference, pinned: false, sourceMissing: false, favorited: false),
                HistoryClip(id: Self.newId(), kind: .code, text: "npm run build", sourceApp: "Terminal", copiedAt: now.addingTimeInterval(-7200), byteSize: 13, storedAs: CoreText.storedTextCharacters(13), pinned: false, sourceMissing: false, favorited: false),
                HistoryClip(id: Self.newId(), kind: .file, text: "Meeting notes.pdf", sourceApp: "Finder", copiedAt: now.addingTimeInterval(-90000), byteSize: nil, storedAs: CoreText.storedReferenceMissing, pinned: false, sourceMissing: true, favorited: false),
            ]
        } else {
            clips = [
                HistoryClip(id: Self.newId(), kind: .text, text: "Can you send me the price list?", sourceApp: nil, copiedAt: Date().addingTimeInterval(-180), byteSize: 31, storedAs: CoreText.storedTextCharacters(31), pinned: false, sourceMissing: false, favorited: false),
            ]
        }
    }
}
