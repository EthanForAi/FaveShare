import Foundation
import LocalPocketKit
import LocalPocketCoreFFI

// Conversions between the generated FFI records (`Ffi*`) and LocalPocketKit's models.
// The core returns codes; the wording here mirrors MockCore and the prototype and goes through
// `CoreText` (NSLocalizedString in the app's main bundle), so it arrives already localized in the
// apps and stays plain English in `swift test`. The machine-readable fields (`DeliveryCode`,
// `MemberStatusCode`, kinds, sizes) are still there for apps that word things themselves.

enum Map {
    // MARK: Basics

    static func date(_ ms: Int64) -> Date { Date(timeIntervalSince1970: TimeInterval(ms) / 1000) }

    static func bytes(_ n: UInt64) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(clamping: n), countStyle: .file)
    }

    static func oneLine(_ s: String) -> String {
        s.split(whereSeparator: \.isNewline).map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }.joined(separator: " ")
    }

    static func kind(_ k: FfiFavoriteKind) -> FavoriteKind {
        switch k {
        case .text: return .text
        case .link: return .link
        case .image: return .image
        case .video: return .video
        case .file: return .file
        case .code: return .code
        }
    }

    static func ffiKind(_ k: FavoriteKind) -> FfiFavoriteKind {
        switch k {
        case .text: return .text
        case .link: return .link
        case .image: return .image
        case .video: return .video
        case .file: return .file
        case .code: return .code
        }
    }

    static func kindFilter(_ k: KindFilter) -> FfiKindFilter {
        switch k {
        case .all: return .all
        case .text: return .text
        case .links: return .links
        case .images: return .images
        case .files: return .files
        }
    }

    static func deviceKind(_ k: FfiDeviceKind) -> DeviceKind {
        switch k {
        case .mac: return .mac
        case .iphone: return .iphone
        case .ipad: return .ipad
        case .windows: return .windows
        case .android: return .android
        case .other: return .other
        }
    }

    static func ffiDeviceKind(_ k: DeviceKind) -> FfiDeviceKind {
        switch k {
        case .mac: return .mac
        case .iphone: return .iphone
        case .ipad: return .ipad
        case .windows: return .windows
        case .android: return .android
        case .other: return .other
        }
    }

    static func localState(_ s: FfiLocalState) -> AssetLocalState {
        switch s {
        case .none: return .none
        case .local: return .local
        case .remote: return .remote
        case .downloading: return .downloading
        }
    }

    static func delivery(_ d: FfiDeliveryState) -> DeliveryState {
        switch d {
        case .onlyHere: return .onlyHere
        case .synced: return .synced
        case .sending: return .sending
        case .waiting: return .waiting
        case .conflict: return .conflict
        }
    }

    // MARK: Favorites

    /// "PDF · 6 pages · 2.4 MB", "Image · 2400×1200 · 3.1 MB", or the one-line body excerpt.
    static func subtitle(_ s: FfiFavoriteSummary) -> String {
        let k = kind(s.kind)
        if k.isTextual { return oneLine(s.excerpt ?? "") }
        var parts: [String] = []
        switch k {
        case .image: parts.append(CoreText.kindWord(.image))
        case .video: parts.append(CoreText.kindWord(.video))
        default:
            let ext = (s.filename as NSString?)?.pathExtension ?? ""
            parts.append(ext.isEmpty ? CoreText.kindWord(.file) : ext.uppercased())
        }
        if let info = s.info, !info.isEmpty { parts.append(info) }
        if let size = s.byteSize { parts.append(bytes(size)) }
        return parts.joined(separator: " · ")
    }

    static func summary(_ s: FfiFavoriteSummary) -> FavoriteSummary {
        FavoriteSummary(id: s.id, kind: kind(s.kind), title: s.title, subtitle: subtitle(s), collectionId: s.collectionId,
                        pinned: s.pinned, delivery: delivery(s.delivery), localState: localState(s.localState),
                        byteSize: s.byteSize.map { Int64(clamping: $0) },
                        thumbnailURL: s.thumbnailPath.map { URL(fileURLWithPath: $0) }, updatedAt: date(s.updatedMs))
    }

    /// Code and wording of one "Where it lives" line.
    static func deliveryLine(_ status: FfiDeviceStatus, isThisDevice: Bool, conflict: Bool) -> (DeliveryCode, String, Bool) {
        func line(_ code: DeliveryCode, _ ok: Bool) -> (DeliveryCode, String, Bool) { (code, CoreText.delivery(code), ok) }
        if conflict && !isThisDevice { return line(.differentVersion, false) }
        switch status {
        case .savedHere: return line(.savedHere, true)
        case .downloadsWhenOpened: return line(.downloadsWhenOpened, true)
        case .downloading(let have, let total):
            let pct = total > 0 ? Int(Double(have) / Double(total) * 100) : 0
            return (.downloading, CoreText.delivery(.downloading, percent: pct), false)
        case .upToDate: return line(.upToDate, true)
        case .sending: return line(.sending, false)
        case .waitingForNetwork: return line(.waitingForWiFi, false)
        case .paused: return line(.paused, false)
        case .offline: return line(.offline, false)
        case .updateRequired: return line(.updateRequired, false)
        }
    }

    static func conflict(_ cs: [FfiConflict]) -> ConflictInfo? {
        // One card at a time: body first, then title, then the file.
        let order = ["body": 0, "title": 1, "asset": 2]
        guard let c = cs.min(by: { (order[$0.field] ?? 9) < (order[$1.field] ?? 9) }) else { return nil }
        func v(_ s: FfiConflictSide) -> ConflictVersion { ConflictVersion(deviceName: s.deviceName, editedAt: date(s.editedMs), text: s.text) }
        return ConflictInfo(field: c.field, a: v(c.a), b: v(c.b))
    }

    static func detail(_ d: FfiFavoriteDetail, fileURL: URL?) -> FavoriteDetail {
        let conflict = conflict(d.conflicts)
        let lines = d.deliveryLines.map { l -> DeviceDelivery in
            let (code, text, ok) = deliveryLine(l.status, isThisDevice: l.isThisDevice, conflict: conflict != nil)
            return DeviceDelivery(deviceId: l.deviceId, deviceName: l.name, deviceKind: deviceKind(l.kind),
                                  isThisDevice: l.isThisDevice, status: text, ok: ok, code: code)
        }
        var out = FavoriteDetail(summary: summary(d.summary), body: d.body, notes: d.notes, tags: d.tags,
                                 filename: d.summary.filename, mime: d.summary.mime, info: d.summary.info,
                                 fileURL: fileURL, keepOffline: d.keepOffline, createdAt: date(d.summary.createdMs),
                                 originDeviceName: d.originName, deliveries: lines, conflict: conflict)
        out.team = d.team
        out.addedBy = d.addedBy
        return out
    }

    static func save(_ r: FfiSaveResult) -> SaveResult {
        SaveResult(favoriteId: r.favoriteId, alreadyIn: r.alreadyIn.map { $0.collectionName ?? CoreText.unsorted })
    }

    static func trash(_ t: FfiTrashItem) -> TrashItem {
        TrashItem(id: t.id, kind: kind(t.kind), title: t.title, deletedAt: date(t.deletedMs), daysLeft: Int(t.daysLeft))
    }

    static func collection(_ c: FfiCollection) -> CollectionInfo {
        CollectionInfo(id: c.id, name: c.name, parentId: c.parentId, colorIndex: Int(c.color), count: Int(clamping: c.count),
                       team: c.team)
    }

    // MARK: History

    static func storedAs(_ c: FfiHistoryClip) -> String {
        switch c.storedAs {
        case .text(let n):
            return c.kind == .link ? CoreText.storedTextBytes(Int64(clamping: n)) : CoreText.storedTextCharacters(c.text.count)
        case .reference:
            return c.sourceMissing ? CoreText.storedReferenceMissing : CoreText.storedReference
        case .nameOnly: return CoreText.storedNameOnly
        case .cachedCopy(let n): return CoreText.storedCachedCopy(bytes(n))
        case .expired: return CoreText.storedExpired
        }
    }

    static func clip(_ c: FfiHistoryClip) -> HistoryClip {
        let k = kind(c.kind)
        let text = c.text.isEmpty && !k.isTextual ? (k == .image ? CoreText.kindWord(.image) : CoreText.kindWord(.file)) : c.text
        var nameOnly = false
        if case .nameOnly = c.storedAs { nameOnly = true }
        return HistoryClip(id: c.id, kind: k, text: text, sourceApp: c.sourceApp, copiedAt: date(c.copiedMs),
                           byteSize: c.byteSize.map { Int64(clamping: $0) }, storedAs: storedAs(c), pinned: c.pinned,
                           sourceMissing: c.sourceMissing, favorited: c.favoritedAs != nil, nameOnly: nameOnly,
                           fromDevice: c.fromDeviceName,
                           receivedFile: c.receivedFile.map { ReceivedFile(requested: $0.requested, downloaded: $0.downloaded,
                                                                            expiresAt: date($0.expiresMs)) },
                           mime: c.mime, sent: c.sent, favoriteTeam: c.favoriteTeam)
    }

    /// Counts the per-clip outcomes of `saveClipsToCollection`.
    static func saveClips(_ out: [FfiClipSave]) -> SaveClipsResult {
        var r = SaveClipsResult()
        for o in out {
            switch o.outcome {
            case .saved(let s): r.saved += 1; r.favoriteIds.append(s.favoriteId)
            case .moved(let f): r.moved += 1; r.favoriteIds.append(f)
            case .alreadyThere(let f): r.alreadyThere += 1; r.favoriteIds.append(f)
            case .notDownloaded: r.notDownloaded += 1
            case .sourceMissing, .notFound: r.missing += 1
            case .failed: r.failed += 1
            }
        }
        return r
    }

    static func newClip(_ c: NewClip) -> FfiNewClip {
        let content: FfiClipInput
        switch c.content {
        case .text(let t): content = .text(text: t)
        case .link(let t): content = .link(text: t)
        case .code(let t): content = .code(text: t)
        case .imageData(let d, let mime): content = .image(bytes: d, mime: mime)
        case .file(let url, let bookmark, let nameOnly):
            let size = nameOnly ? nil : ((try? FileManager.default.attributesOfItem(atPath: url.path))?[.size] as? NSNumber)?.uint64Value
            content = .file(path: url.path, bookmark: nameOnly ? nil : bookmark, nameOnly: nameOnly, byteSize: size)
        }
        return FfiNewClip(content: content, sourceApp: c.sourceApp)
    }

    // MARK: Group and sync

    static func memberStatus(_ m: FfiMember) -> String {
        if !m.isThisDevice {
            switch m.status {
            case .savedHere, .downloadsWhenOpened: return m.online ? CoreText.l("Nearby") : CoreText.l("Not nearby")
            default: break
            }
        }
        return CoreText.member(memberStatusCode(m), online: m.online, pendingChanges: Int(clamping: m.pendingChanges))
    }

    static func memberStatusCode(_ m: FfiMember) -> MemberStatusCode {
        if m.isThisDevice { return .thisDevice }
        switch m.status {
        case .upToDate: return .upToDate
        case .sending: return .sending
        case .waitingForNetwork: return .waitingForNetwork
        case .paused: return .paused
        case .offline: return .offline
        case .updateRequired: return .updateRequired
        case .downloading: return .receiving
        case .savedHere, .downloadsWhenOpened: return m.online ? .connected : .offline
        }
    }

    static func syncStatus(_ s: FfiSyncStatus, kind: DeviceKind) -> SyncStatus {
        let phase: SyncPhase
        switch s.phase {
        case .noGroup, .removedFromGroup: phase = .noGroup
        case .paused: phase = .paused
        case .waitingForNetwork: phase = kind.isComputer ? .offline : .waitingForWiFi
        case .offline: phase = .offline
        case .syncing: phase = .syncing
        case .upToDate: phase = .idle
        }
        return SyncStatus(phase: phase, onlinePeers: Int(s.onlinePeers), totalPeers: Int(s.totalPeers),
                          pendingChanges: Int(clamping: s.pendingChanges))
    }

    static func discovery(_ d: FfiDiscoveryInfo) -> DiscoveryInfo {
        DiscoveryInfo(serviceType: d.serviceType, instanceName: d.instanceName, port: d.port, txt: d.txt)
    }

    static func peer(_ p: PeerEndpoint) -> FfiPeer {
        FfiPeer(host: p.host, port: p.port, shortCode: p.shortCode, groupTag: p.groupTag, sharedTag: p.sharedTag, instanceName: p.instanceName,
                kind: p.kind.rawValue, model: p.name, invites: p.acceptsInvites, joinRequests: p.acceptsJoinRequests)
    }

    // MARK: Nearby invites

    static func nearby(_ d: FfiNearbyDevice) -> NearbyDevice {
        NearbyDevice(id: d.id, model: d.model, kind: deviceKind(d.kind), shortCode: d.shortCode, inOtherGroup: d.inOtherGroup,
                     canAskToJoin: d.canAskToJoin)
    }

    static func incomingJoin(_ r: FfiIncomingJoinRequest) -> IncomingJoinRequest {
        IncomingJoinRequest(id: r.id, fromName: r.fromName, fromKind: deviceKind(r.fromKind), number: Int(r.number))
    }

    static func incoming(_ i: FfiIncomingInvite) -> IncomingInvite {
        IncomingInvite(id: i.id, fromName: i.fromName, fromKind: deviceKind(i.fromKind), personName: i.personName,
                       people: i.people, number: Int(i.number), mine: i.mine)
    }

    static func outcome(_ o: FfiInviteOutcome) -> InviteOutcome {
        switch o {
        case .joined: return .joined
        case .declined: return .declined
        case .busy: return .busy
        case .alreadyMember: return .alreadyMember
        case .noAnswer: return .noAnswer
        case .failed: return .failed
        }
    }

    // MARK: Settings and storage

    static func settings(_ s: FfiSettings) -> Settings {
        Settings(historyEnabled: s.historyEnabled, historyRetentionDays: Int(s.historyRetentionDays),
                 historyCacheLimitMB: Int(clamping: s.historyCacheLimitMb), skipConcealed: s.skipConcealed,
                 excludedApps: s.excludedApps, phoneAutoDownloadMB: Int(clamping: s.phoneAutoDownloadMb),
                 checkClipboardOnOpen: s.checkClipboardOnOpen, syncPaused: s.syncPaused,
                 clipboardSync: s.clipboardSync, clipFileMinutes: Int(s.clipFileMinutes),
                 sentToClipboard: s.sentToClipboard, desktopClipToClipboard: s.desktopClipToClipboard)
    }

    static func desktopClip(_ d: FfiDesktopClip) -> DesktopClip {
        DesktopClip(clip: clip(d.clip), action: desktopClipAction(d.action))
    }

    static func desktopClipAction(_ a: FfiDesktopClipAction) -> DesktopClipAction {
        switch a {
        case .text: return .text
        case .ready(let path): return .ready(URL(fileURLWithPath: path))
        case .downloading: return .downloading
        case .tooBig: return .tooBig
        }
    }

    static func ffiSettings(_ s: Settings) -> FfiSettings {
        FfiSettings(historyEnabled: s.historyEnabled, historyRetentionDays: UInt32(clamping: max(0, s.historyRetentionDays)),
                    historyCacheLimitMb: UInt64(clamping: max(0, s.historyCacheLimitMB)), skipConcealed: s.skipConcealed,
                    excludedApps: s.excludedApps, phoneAutoDownloadMb: Int64(s.phoneAutoDownloadMB),
                    checkClipboardOnOpen: s.checkClipboardOnOpen, syncPaused: s.syncPaused,
                    clipboardSync: s.clipboardSync, clipFileMinutes: UInt32(clamping: max(1, s.clipFileMinutes)),
                    sentToClipboard: s.sentToClipboard, desktopClipToClipboard: s.desktopClipToClipboard)
    }

    static func storage(_ r: FfiStorageReport) -> StorageReport {
        StorageReport(favoritesBytes: Int64(clamping: r.favoritesBytes), historyCacheBytes: Int64(clamping: r.historyCacheBytes),
                      historyCacheLimitBytes: Int64(clamping: r.historyCacheLimitBytes), trashBytes: Int64(clamping: r.trashBytes),
                      partialBytes: Int64(clamping: r.partialBytes), databaseBytes: Int64(clamping: r.databaseBytes))
    }

    // MARK: Events

    /// One core event as the apps' events. Thumbnail transfers only refresh lists.
    static func events(_ e: FfiEvent) -> [CoreEvent] {
        switch e {
        case .libraryChanged: return [.libraryChanged]
        case .historyChanged: return [.historyChanged]
        case .membersChanged: return [.membersChanged]
        case .itemArrived(let id, let title, _, let fromName): return [.itemArrived(id: id, title: title, fromDevice: fromName)]
        case .deliveryChanged: return [.libraryChanged, .syncStatusChanged]
        case .peerStatus: return [.syncStatusChanged, .membersChanged]
        case .transferProgress(_, let fav, let thumb, let done, let total, _):
            return thumb ? [] : [.transferProgress(favoriteId: fav, done: Int64(clamping: done), total: Int64(clamping: total))]
        case .transferFinished(_, let fav, let thumb, let ok, _):
            return thumb ? [.libraryChanged] : [.transferFinished(favoriteId: fav, ok: ok), .libraryChanged, .syncStatusChanged]
        case .transferPaused(_, let fav, let reason, let needed):
            let r: TransferPauseReason
            switch reason {
            case .noSpace: r = .noSpace(neededBytes: Int64(clamping: needed))
            case .networkNotAllowed: r = .networkNotAllowed
            case .disconnected: r = .disconnected
            }
            return [.transferPaused(favoriteId: fav, reason: r), .libraryChanged, .syncStatusChanged]
        case .versionMismatch(_, let name, _): return [.versionMismatch(deviceName: name), .syncStatusChanged]
        case .removedFromGroup: return [.removedFromGroup, .membersChanged, .syncStatusChanged]
        case .joinAttemptFailed: return [.membersChanged]
        case .nearbyChanged: return [.nearbyChanged]
        case .inviteReceived(let i): return [.inviteReceived(incoming(i))]
        case .inviteClosed(let id): return [.inviteClosed(id: id)]
        case .inviteAnswered(let id, let o, let name):
            let out = outcome(o)
            return out == .joined ? [.inviteAnswered(id: id, outcome: out, name: name), .membersChanged, .syncStatusChanged, .nearbyChanged]
                                  : [.inviteAnswered(id: id, outcome: out, name: name)]
        case .joinRequestReceived(let r): return [.joinRequestReceived(incomingJoin(r))]
        case .joinRequestClosed(let id):
            // Closed after an Accept too: the asker is in the shared group now.
            return [.joinRequestClosed(id: id), .membersChanged, .syncStatusChanged]
        case .joinRequestAnswered(let id, let o):
            let out = outcome(o)
            return out == .joined ? [.joinRequestAnswered(id: id, outcome: out), .membersChanged, .syncStatusChanged, .libraryChanged, .nearbyChanged]
                                  : [.joinRequestAnswered(id: id, outcome: out)]
        case .sentItemsArrived(let from, let fromName, let clipIds):
            return [.sentItemsArrived(fromDeviceId: from, fromName: fromName, clipIds: clipIds), .historyChanged]
        case .peerInOtherGroup(let address):
            return [.peerInOtherGroup(address: address)]
        }
    }

    // MARK: Send to …

    static func sendTarget(_ t: FfiSendTarget) -> SendTarget {
        SendTarget(id: t.deviceId, name: t.name, kind: deviceKind(t.kind), online: t.online,
                   lastSeen: t.lastSeenMs > 0 ? date(t.lastSeenMs) : nil, instance: t.instance)
    }

    static func sendItem(_ i: SendItem) -> FfiSendItem {
        FfiSendItem(kind: ffiKind(i.kind), name: i.name, mime: i.mime, text: i.text, path: i.fileURL?.path, thumb: i.thumb)
    }

    static func sendOutcome(_ o: FfiSendOutcome) -> SendOutcome {
        switch o {
        case .sent(let stored, let failed): return .sent(stored: Int(stored), failed: Int(failed))
        case .refused(let reason, let needed):
            let r: SendRefusal
            switch reason {
            case .historyOff: r = .historyOff
            case .noSpace: r = .noSpace
            case .notYourDevice: r = .notYourDevice
            case .busy: r = .busy
            case .needsUpdate: r = .needsUpdate
            }
            return .refused(r, neededBytes: Int64(clamping: needed))
        }
    }
}

/// Forwards the core's progress callback to a Swift closure.
final class SendProgressBridge: FfiSendProgress, @unchecked Sendable {
    let handler: SendProgressHandler
    init(_ handler: @escaping SendProgressHandler) { self.handler = handler }
    func progress(done: UInt64, total: UInt64) { handler(Int64(clamping: done), Int64(clamping: total)) }
}

/// Sends from a kit without a running core (the iPhone Share Extension).
public final class KitSender: @unchecked Sendable {
    private let sender: FfiKitSender
    /// Throws `.corrupt` for anything that isn't a kit.
    public init(kit: Data) throws {
        do { sender = try FfiKitSender(kit: kit) } catch let e as FfiError { throw CoreError(e) }
    }
    public var deviceId: String { sender.deviceId() }
    public var deviceName: String { sender.deviceName() }
    /// Computers first; `online` is false until a Bonjour browse marks them (`SendText.markNearby`).
    public func targets() -> [SendTarget] { sender.targets().map(Map.sendTarget) }
    /// `extraEndpoints`: "host:port" strings a Bonjour browse found just now.
    public func send(to targetId: String, extraEndpoints: [String], items: [SendItem], progress: SendProgressHandler?) async throws -> SendOutcome {
        let p = progress.map { SendProgressBridge($0) }
        let out = try await ffi { try await sender.send(targetDeviceId: targetId, extraEndpoints: extraEndpoints,
                                                         items: items.map(Map.sendItem), progress: p) }
        return Map.sendOutcome(out)
    }
}

// MARK: Errors

extension CoreError {
    /// The user-facing category of a core error (PRD §14 wording lives in `CoreError`).
    init(_ e: FfiError) {
        switch e {
        case .NoSpace(let needed): self = .noSpace(neededBytes: Int64(clamping: needed))
        case .SourceMissing: self = .sourceMissing
        case .NotFound: self = .notFound
        case .Corrupt: self = .corrupt
        case .WrongPassword(let left): self = .wrongPassword(attemptsLeft: left.map { Int($0) })
        case .WrongDeviceCode: self = .wrongDeviceCode
        case .TooManyAttempts(let s): self = .tooManyAttempts(retryAfterSeconds: Int(clamping: s))
        case .VersionMismatch: self = .versionMismatch
        case .NotMember: self = .notMember
        case .NoGroup: self = .noGroup
        case .NetworkNotAllowed: self = .networkNotAllowed
        case .Closed: self = .other(CoreText.l("The connection closed. Try again."))
        case .Timeout: self = .other(CoreText.l("The other device didn't answer in time. Try again."))
        case .Invalid(let detail): self = .invalid(CoreError.friendly(detail))
        case .Io(let d), .Db(let d), .Protocol(let d), .Crypto(let d), .Internal(let d): self = .other(d)
        }
    }

    /// Wording for the `Invalid` details the core produces for user input.
    static func friendly(_ detail: String) -> String {
        let d = detail.lowercased()
        if d.contains("password must have at least") { return CoreText.l("Use at least 10 characters.") }
        if d.contains("empty favorite") { return CoreText.l("Write something first.") }
        if d.contains("already in a group") { return CoreText.l("This device is already in a sync group.") }
        if d.contains("empty collection name") { return CoreText.l("Give the collection a name.") }
        if d.contains("empty device name") { return CoreText.l("Give this device a name.") }
        return detail
    }
}

/// Runs an FFI call and rethrows `FfiError` as `CoreError`.
@inline(__always)
func ffi<T>(_ body: () async throws -> T) async throws -> T {
    do { return try await body() } catch let e as FfiError { throw CoreError(e) }
}
