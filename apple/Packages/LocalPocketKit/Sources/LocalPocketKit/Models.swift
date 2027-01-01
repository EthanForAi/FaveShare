import Foundation

// Value types shared by the Mac app, the iPhone app and the core adapters.
// Ids are lowercase hex strings produced by the core.

public enum FavoriteKind: String, Codable, CaseIterable, Sendable {
    case text, link, image, video, file, code

    public var isTextual: Bool { self == .text || self == .link || self == .code }
}

/// Type filter chips shown above lists.
public enum KindFilter: String, CaseIterable, Sendable {
    case all, text, links, images, files

    public func matches(_ k: FavoriteKind) -> Bool {
        switch self {
        case .all: return true
        case .text: return k == .text || k == .code
        case .links: return k == .link
        case .images: return k == .image
        case .files: return k == .file || k == .video
        }
    }
}

/// Where a favorite's file is on this device.
public enum AssetLocalState: String, Codable, Sendable {
    /// Textual favorite; no file.
    case none
    /// Complete and verified on this device.
    case local
    /// Only the record and thumbnail are here (iPhone on-demand).
    case remote
    /// Being downloaded now.
    case downloading
}

/// Delivery state of a favorite to the other group devices, as shown in list badges.
public enum DeliveryState: String, Codable, Sendable {
    /// No group, or the item exists only on this device by design.
    case onlyHere
    /// Every member has acknowledged the latest change.
    case synced
    /// A session is active and the change is being sent.
    case sending
    /// Some member is unreachable (e.g. off Wi-Fi); will send later.
    case waiting
    /// Two devices edited it at the same time; the user must choose.
    case conflict
}

public struct FavoriteQuery: Sendable, Equatable {
    public var text: String
    public var collectionId: String?   // nil = all
    public var kind: KindFilter
    public var offset: Int
    public var limit: Int
    /// Only favorites in no collection ("Unsorted"). Ignored when `collectionId` is set.
    public var unsortedOnly: Bool

    public init(text: String = "", collectionId: String? = nil, kind: KindFilter = .all, offset: Int = 0, limit: Int = 200, unsortedOnly: Bool = false) {
        self.text = text
        self.collectionId = collectionId
        self.kind = kind
        self.offset = offset
        self.limit = limit
        self.unsortedOnly = unsortedOnly
    }
}

public struct FavoriteSummary: Identifiable, Hashable, Sendable {
    public var id: String
    public var kind: FavoriteKind
    public var title: String
    /// Body excerpt for textual kinds, "PDF · 6 pages · 2.4 MB" style info for files.
    public var subtitle: String
    public var collectionId: String?
    public var pinned: Bool
    public var delivery: DeliveryState
    public var localState: AssetLocalState
    public var byteSize: Int64?
    public var thumbnailURL: URL?
    public var updatedAt: Date

    public init(id: String, kind: FavoriteKind, title: String, subtitle: String, collectionId: String?, pinned: Bool,
                delivery: DeliveryState, localState: AssetLocalState, byteSize: Int64?, thumbnailURL: URL?, updatedAt: Date) {
        self.id = id; self.kind = kind; self.title = title; self.subtitle = subtitle; self.collectionId = collectionId
        self.pinned = pinned; self.delivery = delivery; self.localState = localState; self.byteSize = byteSize
        self.thumbnailURL = thumbnailURL; self.updatedAt = updatedAt
    }
}

public struct ConflictVersion: Hashable, Sendable {
    public var deviceName: String
    public var editedAt: Date
    public var text: String
    public init(deviceName: String, editedAt: Date, text: String) {
        self.deviceName = deviceName; self.editedAt = editedAt; self.text = text
    }
}

public struct ConflictInfo: Hashable, Sendable {
    /// Which field conflicts: "title", "body" or "asset".
    public var field: String
    public var a: ConflictVersion
    public var b: ConflictVersion
    public init(field: String, a: ConflictVersion, b: ConflictVersion) { self.field = field; self.a = a; self.b = b }
}

public extension FavoriteDetail {
    /// The titles this shows: its own and both sides of a conflict.
    var shownTitles: [String] { [summary.title] + shown("title") }
    /// The texts this shows, likewise.
    var shownBodies: [String] { [body ?? ""] + shown("body") }
    private func shown(_ field: String) -> [String] { conflict.map { $0.field == field ? [$0.a.text, $0.b.text] : [] } ?? [] }
}

public enum ConflictChoice: Sendable { case a, b, keepBoth }

/// Per-device status line in the "Where it lives" card.
public struct DeviceDelivery: Hashable, Sendable, Identifiable {
    public var id: String { deviceId }
    public var deviceId: String
    public var deviceName: String
    public var deviceKind: DeviceKind
    public var isThisDevice: Bool
    /// e.g. "Saved here", "Up to date", "Sending…", "Waiting for Wi-Fi", "Downloads when opened".
    public var status: String
    public var ok: Bool
    /// Machine-readable form of `status`, for localized wording in the apps.
    public var code: DeliveryCode
    public init(deviceId: String, deviceName: String, deviceKind: DeviceKind, isThisDevice: Bool, status: String, ok: Bool, code: DeliveryCode = .other) {
        self.deviceId = deviceId; self.deviceName = deviceName; self.deviceKind = deviceKind
        self.isThisDevice = isThisDevice; self.status = status; self.ok = ok; self.code = code
    }
}

/// Per-device delivery state behind `DeviceDelivery.status`.
public enum DeliveryCode: String, Codable, Sendable {
    case savedHere, upToDate, sending, waitingForWiFi, offline, downloadsWhenOpened, downloading, differentVersion, notPaired, paused, updateRequired, other
}

public struct FavoriteDetail: Hashable, Sendable, Identifiable {
    public var summary: FavoriteSummary
    public var id: String { summary.id }
    /// Text, URL or code for textual kinds.
    public var body: String?
    public var notes: String
    public var tags: [String]
    public var filename: String?
    public var mime: String?
    /// Extra display info such as "2:14" or "2400×1200".
    public var info: String?
    /// Local file URL when `summary.localState == .local`.
    public var fileURL: URL?
    public var keepOffline: Bool
    public var createdAt: Date
    public var originDeviceName: String
    public var deliveries: [DeviceDelivery]
    public var conflict: ConflictInfo?
    /// Shared with the whole team (teams). `false`: only this person's devices have it.
    public var team: Bool = false
    /// Name of the teammate who added it, when it was someone else.
    public var addedBy: String?

    public init(summary: FavoriteSummary, body: String?, notes: String, tags: [String], filename: String?, mime: String?, info: String?,
                fileURL: URL?, keepOffline: Bool, createdAt: Date, originDeviceName: String, deliveries: [DeviceDelivery], conflict: ConflictInfo?) {
        self.summary = summary; self.body = body; self.notes = notes; self.tags = tags; self.filename = filename; self.mime = mime
        self.info = info; self.fileURL = fileURL; self.keepOffline = keepOffline; self.createdAt = createdAt
        self.originDeviceName = originDeviceName; self.deliveries = deliveries; self.conflict = conflict
    }
}

public struct CollectionInfo: Identifiable, Hashable, Sendable {
    public var id: String
    public var name: String
    public var parentId: String?
    /// Index into `LPPalette.collectionColors`.
    public var colorIndex: Int
    public var count: Int
    /// Shared with the whole team: every teammate's devices have it and its favorites.
    public var team: Bool
    public init(id: String, name: String, parentId: String?, colorIndex: Int, count: Int, team: Bool = false) {
        self.id = id; self.name = name; self.parentId = parentId; self.colorIndex = colorIndex; self.count = count; self.team = team
    }
}

public struct TrashItem: Identifiable, Hashable, Sendable {
    public var id: String
    public var kind: FavoriteKind
    public var title: String
    public var deletedAt: Date
    public var daysLeft: Int
    public init(id: String, kind: FavoriteKind, title: String, deletedAt: Date, daysLeft: Int) {
        self.id = id; self.kind = kind; self.title = title; self.deletedAt = deletedAt; self.daysLeft = daysLeft
    }
}

/// Result of saving a file or a history clip.
public struct SaveResult: Hashable, Sendable {
    public var favoriteId: String
    /// Set when the same bytes were already saved; name of a collection that holds them.
    public var alreadyIn: String?
    public init(favoriteId: String, alreadyIn: String?) { self.favoriteId = favoriteId; self.alreadyIn = alreadyIn }
}

/// What "Save to collection…" did with History clips (`saveClips`), counted per outcome.
public struct SaveClipsResult: Hashable, Sendable {
    /// New favorites made in the collection.
    public var saved: Int
    /// Clips that were already favorites elsewhere and moved into the collection.
    public var moved: Int
    /// Clips that were already favorites in that collection (nothing changed).
    public var alreadyThere: Int
    /// Images or files still on another device: download them first.
    public var notDownloaded: Int
    /// The original file is gone, or the clip was removed meanwhile.
    public var missing: Int
    /// Anything else (disk full…).
    public var failed: Int
    /// The favorites now in the collection (saved, moved and already there), in clip order.
    public var favoriteIds: [String]
    public init(saved: Int = 0, moved: Int = 0, alreadyThere: Int = 0, notDownloaded: Int = 0, missing: Int = 0, failed: Int = 0,
                favoriteIds: [String] = []) {
        self.saved = saved; self.moved = moved; self.alreadyThere = alreadyThere
        self.notDownloaded = notDownloaded; self.missing = missing; self.failed = failed; self.favoriteIds = favoriteIds
    }
    /// Clips now in the collection.
    public var inCollection: Int { saved + moved + alreadyThere }
    /// Clips that could not be saved.
    public var notSaved: Int { notDownloaded + missing + failed }
}

// MARK: History

public struct HistoryClip: Identifiable, Hashable, Sendable {
    public var id: String
    public var kind: FavoriteKind
    /// Text, URL, or the file name for files.
    public var text: String
    public var sourceApp: String?
    public var copiedAt: Date
    public var byteSize: Int64?
    /// "Text · 41 bytes", "Reference only · 0 bytes copied", "Temporary copy · 1.2 MB"…
    public var storedAs: String
    public var pinned: Bool
    /// The original file was moved or deleted; it cannot be saved.
    public var sourceMissing: Bool
    /// Saved as a favorite that is still in Favorites (off again once that favorite is deleted,
    /// here or on another device; on again when it is restored).
    public var favorited: Bool
    /// Only the file name was recorded (Mac App Store build): drag the file in to save it.
    public var nameOnly: Bool
    /// Copied on another of your devices (its name), not here.
    public var fromDevice: String?
    /// An image or file from another of your devices: download on tap, deleted later.
    public var receivedFile: ReceivedFile?
    /// MIME type of an image or file, when known (names the file for previews).
    public var mime: String?
    /// Sent here on purpose from another of your devices ("Send to …"): kept like any History
    /// item, already downloaded, no expiry.
    public var sent: Bool
    /// Its favorite is in a Team collection: turning the star off removes it for the team.
    public var favoriteTeam: Bool
    public init(id: String, kind: FavoriteKind, text: String, sourceApp: String?, copiedAt: Date, byteSize: Int64?, storedAs: String,
                pinned: Bool, sourceMissing: Bool, favorited: Bool, nameOnly: Bool = false, fromDevice: String? = nil,
                receivedFile: ReceivedFile? = nil, mime: String? = nil, sent: Bool = false, favoriteTeam: Bool = false) {
        self.mime = mime
        self.sent = sent
        self.favoriteTeam = favoriteTeam
        self.id = id; self.kind = kind; self.text = text; self.sourceApp = sourceApp; self.copiedAt = copiedAt; self.byteSize = byteSize
        self.storedAs = storedAs; self.pinned = pinned; self.sourceMissing = sourceMissing; self.favorited = favorited; self.nameOnly = nameOnly
        self.fromDevice = fromDevice; self.receivedFile = receivedFile
    }
}

/// What a phone does with the clip just copied on one of my computers (`desktopClipForClipboard`).
public enum DesktopClipAction: Hashable, Sendable {
    /// Text, link or code: put `clip.text` on the clipboard now.
    case text
    /// The file is here under its real name: put it on the clipboard as its type.
    case ready(URL)
    /// Downloading now; ask again when History changes.
    case downloading
    /// Too big to fetch on its own: say so (Download in History), then mark it applied.
    case tooBig
}

/// The clip to put on this phone's clipboard on open, and what to do with it.
public struct DesktopClip: Hashable, Sendable {
    public var clip: HistoryClip
    public var action: DesktopClipAction
    public init(clip: HistoryClip, action: DesktopClipAction) { self.clip = clip; self.action = action }
}

/// A clipboard image or file copied on another of your devices.
public struct ReceivedFile: Hashable, Sendable {
    /// You tapped to download it.
    public var requested: Bool
    /// It is on this device.
    public var downloaded: Bool
    /// When it is deleted here (or can no longer be downloaded).
    public var expiresAt: Date
    public init(requested: Bool, downloaded: Bool, expiresAt: Date) {
        self.requested = requested; self.downloaded = downloaded; self.expiresAt = expiresAt
    }
}

/// A one-time invite a device shows as a QR code and as text (valid minutes, once).
public struct Invite: Hashable, Sendable {
    /// `XXXX-XXXX`.
    public var code: String
    /// The joiner becomes another of your devices; otherwise a new person (family).
    public var myDevice: Bool
    public var expiresAt: Date
    /// Port this device listens on (for the QR code).
    public var port: UInt16?
    public init(code: String, myDevice: Bool, expiresAt: Date, port: UInt16?) {
        self.code = code; self.myDevice = myDevice; self.expiresAt = expiresAt; self.port = port
    }

    /// `faveshare://join?h=<host>&p=<port>&c=<code>&k=<mine|family>`: what the QR code holds.
    public func url(host: String) -> URL? {
        guard let port else { return nil }
        var c = URLComponents()
        c.scheme = "faveshare"
        c.host = "join"
        c.queryItems = [URLQueryItem(name: "h", value: host), URLQueryItem(name: "p", value: String(port)),
                        URLQueryItem(name: "c", value: code), URLQueryItem(name: "k", value: myDevice ? "mine" : "family")]
        return c.url
    }
}

/// What a scanned FaveShare QR code says.
public struct ScannedInvite: Hashable, Sendable {
    public var host: String
    public var port: UInt16
    public var code: String
    public var myDevice: Bool
    public init(host: String, port: UInt16, code: String, myDevice: Bool) {
        self.host = host; self.port = port; self.code = code; self.myDevice = myDevice
    }

    /// Parses `faveshare://join?...` (nil for anything else).
    public init?(string: String) {
        guard let c = URLComponents(string: string), c.scheme == "faveshare", c.host == "join" else { return nil }
        let q = Dictionary((c.queryItems ?? []).map { ($0.name, $0.value ?? "") }, uniquingKeysWith: { a, _ in a })
        guard let h = q["h"], !h.isEmpty, let p = q["p"].flatMap({ UInt16($0) }), p > 0, let code = q["c"], code.count >= 8 else { return nil }
        self.init(host: h, port: p, code: code, myDevice: q["k"] == "mine")
    }

    public var endpoint: PeerEndpoint {
        PeerEndpoint(host: host, port: port, name: host, kind: .other, shortCode: nil, groupTag: nil)
    }
}

/// What a history clip holds, for copying it again.
public enum ClipContent: Sendable, Equatable {
    case text(String)
    /// A file on disk (original reference or cached copy).
    case file(URL)
    /// The content is gone (source moved, cache expired, or name-only reference).
    case unavailable
}

/// One file of a clipboard batch (`filesForClipboard`, docs/batch-clipboard.md).
public struct ClipboardFile: Sendable, Equatable {
    public var clipId: String
    /// The file to put on the clipboard (its real name, in the batch's own folder).
    public var url: URL
    /// False when only the stored file (no name) could be given.
    public var named: Bool
    public init(clipId: String, url: URL, named: Bool) { self.clipId = clipId; self.url = url; self.named = named }
}

/// Counts for the sidebar, computed by the core without listing rows.
public struct LibraryCounts: Hashable, Sendable {
    public var all: Int
    public var unsorted: Int
    public var byCollection: [String: Int]
    public var history: Int
    public var trash: Int
    public init(all: Int, unsorted: Int, byCollection: [String: Int], history: Int, trash: Int) {
        self.all = all; self.unsorted = unsorted; self.byCollection = byCollection; self.history = history; self.trash = trash
    }
}

/// A clip captured by the platform clipboard monitor.
public struct NewClip: Sendable {
    public enum Content: Sendable {
        case text(String)
        case link(String)
        case code(String)
        /// Image bytes with no file behind them (screenshot); cached under the size cap.
        case imageData(Data, mime: String)
        /// A file reference. `bookmark` is a security-scoped bookmark when available.
        case file(url: URL, bookmark: Data?, nameOnly: Bool)
    }
    public var content: Content
    public var sourceApp: String?
    public init(content: Content, sourceApp: String?) { self.content = content; self.sourceApp = sourceApp }
}

// MARK: Group & sync

public enum DeviceKind: String, Codable, Sendable {
    case mac, iphone, ipad, windows, android, other
}

extension DeviceKind {
    /// Phones and tablets (iPhone, iPad, Android): phone profile, on-demand large files, Wi-Fi only.
    public var isPhone: Bool { self == .iphone || self == .ipad || self == .android }
    /// Desktop computers (Mac, Windows PC): desktop profile, full copies.
    public var isComputer: Bool { self == .mac || self == .windows }
}

/// Machine-readable state of another member, so the apps can word (and localize) the member line.
public enum MemberStatusCode: String, Codable, Sendable {
    case thisDevice
    /// Nothing waiting for it (`online` says whether it is nearby now).
    case upToDate
    /// Changes are on their way (`pendingChanges`).
    case sending
    /// This device is off Wi-Fi/Ethernet; it catches up later.
    case waitingForNetwork
    case paused
    /// Not nearby; it catches up when it is back.
    case offline
    case updateRequired
    /// A file is coming from it.
    case receiving
    /// Connected, no delivery state known.
    case connected
}

public struct DeviceInfo: Identifiable, Hashable, Sendable {
    public var id: String
    public var name: String
    public var kind: DeviceKind
    public var isThisDevice: Bool
    public var online: Bool
    /// "Nearby · up to date", "Off Wi-Fi · catches up when it is back", "Receiving School play.mp4 · 62%"…
    /// English fallback; prefer `statusCode` for display.
    public var status: String
    public var favoriteCount: Int?
    /// Code for `status` (nil: only the text is known, e.g. MockCore).
    public var statusCode: MemberStatusCode?
    /// Changes of this device still waiting for that member.
    public var pendingChanges: Int
    /// The person this device belongs to (teams); equal ids are the same person.
    public var personId: String?
    /// That person's name, if they set one.
    public var personName: String?
    public init(id: String, name: String, kind: DeviceKind, isThisDevice: Bool, online: Bool, status: String, favoriteCount: Int?,
                statusCode: MemberStatusCode? = nil, pendingChanges: Int = 0, personId: String? = nil, personName: String? = nil) {
        self.id = id; self.name = name; self.kind = kind; self.isThisDevice = isThisDevice; self.online = online
        self.status = status; self.favoriteCount = favoriteCount; self.statusCode = statusCode; self.pendingChanges = pendingChanges
        self.personId = personId; self.personName = personName
    }
}

public struct GroupState: Hashable, Sendable {
    public var hasGroup: Bool
    public var members: [DeviceInfo]
    /// A device was removed and the password has not been changed since.
    public var passwordChangeRecommended: Bool
    /// This device was removed from its group by another member.
    public var removedFromGroup: Bool
    /// Short code this device shows during setup, so the user can pick it on the new device.
    public var shortCode: String?
    /// This device's person (teams).
    public var myPersonId: String?
    /// This person's name as teammates see it.
    public var myPersonName: String?
    /// More than one person in the group: favorites stay "Only me" unless in a Team collection.
    public var isTeam: Bool
    /// Made by a nearby invite: the password is random and nobody needs it (nothing to show or
    /// change); it changes by itself after someone leaves or is removed.
    public var autoPassword: Bool
    /// In a shared group (other people, Team collections). My devices stay linked either way.
    public var inShared: Bool
    public init(hasGroup: Bool, members: [DeviceInfo], passwordChangeRecommended: Bool, removedFromGroup: Bool, shortCode: String? = nil,
                myPersonId: String? = nil, myPersonName: String? = nil, isTeam: Bool = false, autoPassword: Bool = false,
                inShared: Bool = false) {
        self.hasGroup = hasGroup; self.members = members
        self.passwordChangeRecommended = passwordChangeRecommended; self.removedFromGroup = removedFromGroup; self.shortCode = shortCode
        self.myPersonId = myPersonId; self.myPersonName = myPersonName; self.isTeam = isTeam; self.autoPassword = autoPassword
        self.inShared = inShared
    }

    /// Members grouped by person, this person first (teams). Devices without a person id form
    /// one group with this device.
    public var people: [PersonGroup] {
        var order: [String] = []
        var byPerson: [String: [DeviceInfo]] = [:]
        let mine = myPersonId ?? ""
        for m in members {
            let p = m.personId ?? mine
            if byPerson[p] == nil { order.append(p) }
            byPerson[p, default: []].append(m)
        }
        order.sort { a, b in a == mine ? true : (b == mine ? false : a < b) }
        return order.map { p in
            let devices = byPerson[p] ?? []
            return PersonGroup(id: p, name: devices.compactMap(\.personName).first ?? (p == mine ? myPersonName : nil),
                               isMe: p == mine, devices: devices)
        }
    }
}

/// One person and their devices (teams).
public struct PersonGroup: Identifiable, Hashable, Sendable {
    public var id: String
    public var name: String?
    public var isMe: Bool
    public var devices: [DeviceInfo]
    public init(id: String, name: String?, isMe: Bool, devices: [DeviceInfo]) {
        self.id = id; self.name = name; self.isMe = isMe; self.devices = devices
    }
}

/// What a joining device becomes (teams).
public enum JoinAs: Hashable, Sendable {
    /// A new person in the team, with the name teammates will see.
    case newPerson(name: String?)
    /// Another of my devices: the code my other device shows under Devices › Add my device.
    case myDevice(code: String)
}

/// A FaveShare instance found on the local network (from Bonjour) or typed by the user.
public struct PeerEndpoint: Identifiable, Hashable, Sendable {
    public var id: String { "\(host):\(port)" }
    public var host: String
    public var port: UInt16
    /// Display name, e.g. "MacBook".
    public var name: String
    public var kind: DeviceKind
    /// Short code shown on both devices so the user can pick the right one.
    public var shortCode: String?
    /// Rotating group tag from the TXT record, if the device is in a group.
    public var groupTag: String?
    /// Bonjour service instance name, if found by browsing.
    public var instanceName: String?
    /// Rotating shared-group tag (TXT `s`), if the device is in a shared group.
    public var sharedTag: String?
    /// TXT `i=1`: this device accepts nearby invites (FaveShare 1.1 and later).
    public var acceptsInvites: Bool
    /// TXT `j=1`: this device is in a group and takes "Ask to join" requests (1.2 and later).
    public var acceptsJoinRequests: Bool
    public init(host: String, port: UInt16, name: String, kind: DeviceKind, shortCode: String?, groupTag: String?, instanceName: String? = nil,
                acceptsInvites: Bool = false, sharedTag: String? = nil, acceptsJoinRequests: Bool = false) {
        self.host = host; self.port = port; self.name = name; self.kind = kind; self.shortCode = shortCode; self.groupTag = groupTag
        self.instanceName = instanceName; self.acceptsInvites = acceptsInvites; self.sharedTag = sharedTag
        self.acceptsJoinRequests = acceptsJoinRequests
    }
}

/// A device on this network that can be invited into this device's group.
public struct NearbyDevice: Identifiable, Hashable, Sendable {
    /// Pass to `invite(nearbyId:)`.
    public var id: String
    /// What it advertises ("iPhone 17"). The user's own device name never goes on the network.
    public var model: String
    public var kind: DeviceKind
    /// Four digits that device shows on its Devices screen, to tell two alike devices apart.
    public var shortCode: String?
    /// It is in another group (it would leave that one to join).
    public var inOtherGroup: Bool
    /// It is in a group and takes "Ask to join" requests.
    public var canAskToJoin: Bool
    public init(id: String, model: String, kind: DeviceKind, shortCode: String?, inOtherGroup: Bool, canAskToJoin: Bool = false) {
        self.id = id; self.model = model; self.kind = kind; self.shortCode = shortCode; self.inOtherGroup = inOtherGroup
        self.canAskToJoin = canAskToJoin
    }
}

/// An "Ask to join" request this device sent; the answer arrives as `CoreEvent.joinRequestAnswered`.
public struct OutgoingJoinRequest: Hashable, Sendable {
    public var id: UInt64
    /// 0–99; both screens show it as two digits.
    public var number: Int
    public init(id: UInt64, number: Int) { self.id = id; self.number = number }
    public var numberText: String { String(format: "%02d", number) }
}

/// Someone nearby asks to join this device's shared group.
public struct IncomingJoinRequest: Identifiable, Hashable, Sendable {
    public var id: UInt64
    /// The name they typed, else their device model ("iPhone 17").
    public var fromName: String
    public var fromKind: DeviceKind
    /// Must match the number on the asking device (0–99, shown as two digits).
    public var number: Int
    public init(id: UInt64, fromName: String, fromKind: DeviceKind, number: Int) {
        self.id = id; self.fromName = fromName; self.fromKind = fromKind; self.number = number
    }
    public var numberText: String { String(format: "%02d", number) }
}

/// An invitation this device sent; the answer arrives as `CoreEvent.inviteAnswered`.
public struct OutgoingInvite: Hashable, Sendable {
    public var id: UInt64
    /// 0–99; both screens show it as two digits.
    public var number: Int
    public init(id: UInt64, number: Int) { self.id = id; self.number = number }
    public var numberText: String { String(format: "%02d", number) }
}

/// An invitation waiting for an answer on this device.
public struct IncomingInvite: Identifiable, Hashable, Sendable {
    public var id: UInt64
    /// The inviting device's name ("Wen's Mac").
    public var fromName: String
    public var fromKind: DeviceKind
    /// The inviting person's name, if set.
    public var personName: String?
    /// Named people in that group, the inviter first.
    public var people: [String]
    /// Must match the number on the inviting device.
    public var number: Int
    /// "Add my device": accepting makes this another of the inviter's own devices (all favorites
    /// shared both ways, Only me included); else a new person in the shared group.
    public var mine: Bool
    public init(id: UInt64, fromName: String, fromKind: DeviceKind, personName: String?, people: [String], number: Int, mine: Bool = false) {
        self.id = id; self.fromName = fromName; self.fromKind = fromKind; self.personName = personName; self.people = people; self.number = number
        self.mine = mine
    }
    public var numberText: String { String(format: "%02d", number) }
}

/// How an invitation this device sent ended.
public enum InviteOutcome: String, Sendable, Equatable {
    case joined, declined, busy, alreadyMember, noAnswer, failed
}

/// What the platform must advertise over Bonjour for this device.
public struct DiscoveryInfo: Hashable, Sendable {
    public var serviceType: String      // "_localpocket._tcp"
    public var instanceName: String
    public var port: UInt16
    public var txt: [String: String]
    public init(serviceType: String, instanceName: String, port: UInt16, txt: [String: String]) {
        self.serviceType = serviceType; self.instanceName = instanceName; self.port = port; self.txt = txt
    }
}

public enum SyncPhase: String, Sendable {
    case noGroup, paused, offline, waitingForWiFi, idle, syncing
}

public struct SyncStatus: Hashable, Sendable {
    public var phase: SyncPhase
    public var onlinePeers: Int
    public var totalPeers: Int
    /// Local changes not yet acknowledged by every member.
    public var pendingChanges: Int
    public init(phase: SyncPhase, onlinePeers: Int, totalPeers: Int, pendingChanges: Int) {
        self.phase = phase; self.onlinePeers = onlinePeers; self.totalPeers = totalPeers; self.pendingChanges = pendingChanges
    }
}

public struct StorageReport: Hashable, Sendable {
    public var favoritesBytes: Int64
    public var historyCacheBytes: Int64
    public var historyCacheLimitBytes: Int64
    public var trashBytes: Int64
    public var partialBytes: Int64
    public var databaseBytes: Int64
    public init(favoritesBytes: Int64, historyCacheBytes: Int64, historyCacheLimitBytes: Int64, trashBytes: Int64, partialBytes: Int64, databaseBytes: Int64) {
        self.favoritesBytes = favoritesBytes; self.historyCacheBytes = historyCacheBytes; self.historyCacheLimitBytes = historyCacheLimitBytes
        self.trashBytes = trashBytes; self.partialBytes = partialBytes; self.databaseBytes = databaseBytes
    }
}

public struct DuplicateGroup: Identifiable, Hashable, Sendable {
    public var id: String
    public var favoriteIds: [String]
    public var title: String
    public init(id: String, favoriteIds: [String], title: String) { self.id = id; self.favoriteIds = favoriteIds; self.title = title }
}

public struct Settings: Hashable, Sendable {
    public var historyEnabled: Bool
    public var historyRetentionDays: Int          // 1 (default), 7, 30, 90, 0 = forever
    public var historyCacheLimitMB: Int           // 200, 500, 1024, 2048
    public var skipConcealed: Bool                // password managers
    public var excludedApps: [String]             // bundle ids
    public var phoneAutoDownloadMB: Int           // 0 = never, 5, 20, 100, -1 = always (default)
    public var checkClipboardOnOpen: Bool         // iPhone
    public var syncPaused: Bool
    /// Share copied text, images and files with your other devices (never teammates).
    public var clipboardSync: Bool
    /// Minutes a received image or file stays: 10, 30, 60.
    public var clipFileMinutes: Int
    /// Put items sent from your other devices ("Send to …") on the clipboard.
    public var sentToClipboard: Bool
    /// iPhone: on opening the app, put what I just copied on one of my computers on this phone's
    /// clipboard (the core decides which clip, `desktopClipForClipboard`).
    public var desktopClipToClipboard: Bool
    public init(historyEnabled: Bool = true, historyRetentionDays: Int = 1, historyCacheLimitMB: Int = 500, skipConcealed: Bool = true,
                excludedApps: [String] = [], phoneAutoDownloadMB: Int = -1, checkClipboardOnOpen: Bool = true, syncPaused: Bool = false,
                clipboardSync: Bool = true, clipFileMinutes: Int = 30, sentToClipboard: Bool = true,
                desktopClipToClipboard: Bool = true) {
        self.sentToClipboard = sentToClipboard
        self.desktopClipToClipboard = desktopClipToClipboard
        self.historyEnabled = historyEnabled; self.historyRetentionDays = historyRetentionDays; self.historyCacheLimitMB = historyCacheLimitMB
        self.skipConcealed = skipConcealed; self.excludedApps = excludedApps; self.phoneAutoDownloadMB = phoneAutoDownloadMB
        self.checkClipboardOnOpen = checkClipboardOnOpen; self.syncPaused = syncPaused
        self.clipboardSync = clipboardSync; self.clipFileMinutes = clipFileMinutes
    }
}

// MARK: Events and errors

public enum CoreEvent: Sendable, Equatable {
    case libraryChanged
    case historyChanged
    case membersChanged
    case syncStatusChanged
    /// A favorite made on another device arrived here.
    case itemArrived(id: String, title: String, fromDevice: String)
    case transferProgress(favoriteId: String?, done: Int64, total: Int64)
    case transferFinished(favoriteId: String?, ok: Bool)
    /// An incoming transfer stopped and will resume later (the partial file is kept).
    case transferPaused(favoriteId: String?, reason: TransferPauseReason)
    case versionMismatch(deviceName: String)
    case removedFromGroup
    /// The devices that can be invited changed.
    case nearbyChanged
    /// Another device invites this one: show it and answer with `answerInvite`.
    case inviteReceived(IncomingInvite)
    /// The invitation on this device is gone (answered, withdrawn or timed out).
    case inviteClosed(id: UInt64)
    /// An invitation this device sent was answered. `name`: the device's name if it joined.
    case inviteAnswered(id: UInt64, outcome: InviteOutcome, name: String)
    /// Someone nearby asks to join this device's shared group: answer with `answerJoinRequest`.
    case joinRequestReceived(IncomingJoinRequest)
    /// A request shown here was withdrawn or timed out.
    case joinRequestClosed(id: UInt64)
    /// How an "Ask to join" request this device sent ended.
    case joinRequestAnswered(id: UInt64, outcome: InviteOutcome)
    /// Another of my devices sent these items here ("Send to …"); they are in History
    /// (`clipIds`, oldest first). Put them on the clipboard when `Settings.sentToClipboard`.
    case sentItemsArrived(fromDeviceId: String, fromName: String, clipIds: [String])
    /// The device at `address` ("host:port", entered by hand) answered but is in another group,
    /// so it never syncs from there: say so and point to "Add my device". Once per address.
    case peerInOtherGroup(address: String)
}

public extension CoreEvent {
    /// The host of a "host:port" address as the user typed it ("[fe80::1]:7" → "fe80::1").
    static func host(ofAddress address: String) -> String {
        if address.hasPrefix("["), let end = address.firstIndex(of: "]") {
            return String(address[address.index(after: address.startIndex)..<end])
        }
        if let colon = address.lastIndex(of: ":"), address.filter({ $0 == ":" }).count == 1 {
            return String(address[..<colon])
        }
        return address
    }
}

public enum TransferPauseReason: Sendable, Equatable {
    /// Free up `neededBytes` to continue.
    case noSpace(neededBytes: Int64)
    /// Waiting for Wi-Fi, or sync is paused.
    case networkNotAllowed
    /// The other device went away; resumes when it is back.
    case disconnected
}

public enum CoreError: Error, Equatable, Sendable, LocalizedError {
    case noSpace(neededBytes: Int64)
    case sourceMissing
    case notFound
    case corrupt
    case wrongPassword(attemptsLeft: Int?)
    /// "Another of my devices" with a code the chosen device didn't show (or it expired).
    case wrongDeviceCode
    case tooManyAttempts(retryAfterSeconds: Int)
    case versionMismatch
    case notMember
    case noGroup
    case networkNotAllowed
    case invalid(String)
    case other(String)

    /// User-facing wording (PRD §14), localized through the app's String Catalog (`CoreText`).
    public var errorDescription: String? {
        switch self {
        case .noSpace(let n):
            return CoreText.f("Not enough free space. Free up %@ and try again.", ByteCountFormatter.string(fromByteCount: n, countStyle: .file))
        case .sourceMissing: return CoreText.l("The original file is missing, so it can't be saved. Find the file and copy it again.")
        case .notFound: return CoreText.l("This item no longer exists.")
        case .corrupt: return CoreText.l("The file didn't pass its integrity check. It will be downloaded again.")
        case .wrongPassword(let left):
            if let left { return CoreText.f("That password didn't work. %lld tries left before a short wait.", Int64(left)) }
            return CoreText.l("That password didn't work.")
        case .wrongDeviceCode:
            return CoreText.l("That code didn't match. On your other device, open Devices, tap Add my device and type the code it shows.")
        case .tooManyAttempts(let s): return CoreText.f("Too many tries. Wait %lld minutes, then try again.", Int64(max(1, s / 60)))
        case .versionMismatch: return CoreText.l("Update FaveShare on all your devices to keep syncing.")
        case .notMember: return CoreText.l("This device isn't in your sync group.")
        case .noGroup: return CoreText.l("Set up your sync group first.")
        case .networkNotAllowed: return CoreText.l("Sync waits for Wi-Fi. Nothing uses mobile data.")
        case .invalid(let m): return m
        case .other(let m): return m
        }
    }
}
