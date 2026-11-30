import Foundation

// "Send to …" (docs/protocol-send.md): a phone's share sheet sends items straight to one of the
// same person's devices, where they land in History (and on the clipboard).

/// One of my other devices that can receive a send (never a teammate's).
public struct SendTarget: Identifiable, Hashable, Sendable {
    public var id: String
    public var name: String
    public var kind: DeviceKind
    /// Connected now (the app), or found by the extension's Bonjour browse ("Nearby").
    public var online: Bool
    /// Last reached at a known address, nil if never.
    public var lastSeen: Date?
    /// Bonjour instance it was last found under (kit targets only).
    public var instance: String?
    public init(id: String, name: String, kind: DeviceKind, online: Bool, lastSeen: Date? = nil, instance: String? = nil) {
        self.id = id; self.name = name; self.kind = kind; self.online = online; self.lastSeen = lastSeen; self.instance = instance
    }
}

/// One thing to send: `text` for text, links and code; `fileURL` for a file on this device.
public struct SendItem: Hashable, Sendable {
    public var kind: FavoriteKind
    /// File name the other device shows.
    public var name: String?
    public var mime: String?
    public var text: String?
    public var fileURL: URL?
    /// Small JPEG preview (≤ 24 KB), optional.
    public var thumb: Data?
    public init(kind: FavoriteKind, name: String? = nil, mime: String? = nil, text: String? = nil, fileURL: URL? = nil, thumb: Data? = nil) {
        self.kind = kind; self.name = name; self.mime = mime; self.text = text; self.fileURL = fileURL; self.thumb = thumb
    }
}

/// Why the other device said no.
public enum SendRefusal: Sendable, Equatable {
    case historyOff, noSpace, notYourDevice, busy, needsUpdate
}

/// How a send ended. Errors (not reachable, timed out, file gone) are thrown instead.
public enum SendOutcome: Sendable, Equatable {
    /// `stored` items are in the other device's History; `failed` arrived damaged.
    case sent(stored: Int, failed: Int)
    case refused(SendRefusal, neededBytes: Int64)
}

/// Bytes sent of the bytes that have to go; called from a core thread.
public typealias SendProgressHandler = @Sendable (_ done: Int64, _ total: Int64) -> Void

/// The words and rules of "Send to …" shared by the iPhone app, the Share Extension and the Mac
/// (docs/protocol-send.md §8). Localized through the running bundle's String Catalog.
public enum SendText {
    /// Targets as the share card lists them: computers first, then by name (the core's order is
    /// the same; this keeps it for lists built elsewhere).
    public static func ordered(_ targets: [SendTarget]) -> [SendTarget] {
        targets.enumerated().sorted { a, b in
            if a.element.kind.isComputer != b.element.kind.isComputer { return a.element.kind.isComputer }
            return a.offset < b.offset
        }.map(\.element)
    }

    /// Kit targets with "Nearby" set from the Bonjour instances a browse just found.
    public static func markNearby(_ targets: [SendTarget], seenInstances: Set<String>) -> [SendTarget] {
        targets.map { t in
            var t = t
            t.online = t.online || (t.instance.map { seenInstances.contains($0) } ?? false)
            return t
        }
    }

    public static func sending(to name: String) -> String { CoreText.f("Sending to %@…", name) }
    public static func sent(to name: String) -> String { CoreText.f("Sent to %@", name) }
    public static var nearby: String { CoreText.l("Nearby") }
    public static var footnote: String { CoreText.l("Sends straight to that device. It lands in History there.") }
    public static var needsSubscription: String {
        CoreText.l("Sending needs a FaveShare subscription. Open FaveShare to start your free month.")
    }

    /// The message under the row after a send, or nil when everything arrived.
    public static func message(for outcome: SendOutcome, itemCount: Int, target name: String) -> String? {
        switch outcome {
        case .sent(let stored, let failed):
            guard failed > 0 else { return nil }
            return CoreText.f("Sent %1$lld of %2$lld to %3$@. Send the others again.", Int64(stored), Int64(stored + failed), name)
        case .refused(let reason, let needed):
            switch reason {
            case .historyOff: return CoreText.f("Turn on History on %@ to send things there.", name)
            case .noSpace:
                return CoreText.f("%1$@ needs %2$@ more free space.", name, ByteCountFormatter.string(fromByteCount: needed, countStyle: .file))
            case .notYourDevice: return CoreText.f("%@ isn't one of your devices any more.", name)
            case .busy: return CoreText.f("%@ is busy. Try again in a moment.", name)
            case .needsUpdate: return CoreText.f("Update FaveShare on %@ to send things there.", name)
            }
        }
    }

    /// The message for a thrown error: a file that is gone, else "Couldn't reach".
    public static func message(for error: Error, target name: String) -> String {
        if let e = error as? CoreError, e == .sourceMissing { return CoreText.l("Couldn't read one of the items. Try sharing it again.") }
        return CoreText.f("Couldn't reach %@. Check that it's on, FaveShare is open there, and you're on the same Wi-Fi.", name)
    }

    /// "Photo", "Video", "File", "Text" or "Link" (code reads as text).
    public static func itemWord(_ kind: FavoriteKind) -> String {
        switch kind {
        case .image: return CoreText.l("Photo")
        case .video: return CoreText.l("Video")
        case .file: return CoreText.l("File")
        case .text, .code: return CoreText.l("Text")
        case .link: return CoreText.l("Link")
        }
    }

    /// The toast on the receiving device.
    public static func arrivalToast(kinds: [FavoriteKind], from name: String, copied: Bool) -> String {
        if kinds.count == 1 {
            return copied ? CoreText.f("%1$@ from %2$@ · copied, ready to paste", itemWord(kinds[0]), name)
                          : CoreText.f("%1$@ from %2$@ is in History", itemWord(kinds[0]), name)
        }
        return copied ? CoreText.f("%1$lld items from %2$@ · copied, ready to paste", Int64(kinds.count), name)
                      : CoreText.f("%1$lld items from %2$@ are in History", Int64(kinds.count), name)
    }
}

/// What to put on the clipboard for items that were just sent here (§8 clipboard rule).
public enum SentClipboardPlan: Equatable, Sendable {
    /// Only text items: their texts joined with a newline; `link` when it is a single link.
    case text(String, link: Bool)
    /// Exactly one picture and nothing else: the picture (image data and its file).
    case picture(clipId: String)
    /// Otherwise: all the files (text items are left out; they are in History).
    case files(clipIds: [String])
    case nothing

    /// `clips` in the order they arrived (oldest first).
    public static func make(_ clips: [HistoryClip]) -> SentClipboardPlan {
        guard !clips.isEmpty else { return .nothing }
        if clips.allSatisfy({ $0.kind.isTextual }) {
            let link = clips.count == 1 && clips[0].kind == .link
            return .text(clips.map(\.text).joined(separator: "\n"), link: link)
        }
        if clips.count == 1, clips[0].kind == .image { return .picture(clipId: clips[0].id) }
        let files = clips.filter { !$0.kind.isTextual }.map(\.id)
        return files.isEmpty ? .nothing : .files(clipIds: files)
    }

    /// The clips of `ids` from a History listing, in the order of `ids`.
    public static func clips(_ ids: [String], in history: [HistoryClip]) -> [HistoryClip] {
        let by = Dictionary(history.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
        return ids.compactMap { by[$0] }
    }
}

// MARK: The send kit in the Keychain (iPhone app → Share Extension)

/// Where the iPhone app keeps the kit for its Share Extension.
public protocol SendKitStore: AnyObject, Sendable {
    func read() -> Data?
    /// Replaces the kit; nil deletes it.
    func write(_ kit: Data?)
}

#if canImport(Security)
import Security

/// The Keychain item `faveshare.send-kit` (service `com.localpocket.core`), in the App Group's
/// access group so only the app and its extension can read it, readable after the first unlock
/// and never synced or backed up to another device.
public final class KeychainSendKitStore: SendKitStore, @unchecked Sendable {
    public static let service = "com.localpocket.core"
    public static let account = "faveshare.send-kit"
    public static let appGroup = "group.com.localpocket.shared"
    let accessGroup: String?

    /// `accessGroup`: the App Group (nil in tests and on the Mac: the app's default group).
    public init(accessGroup: String? = KeychainSendKitStore.appGroup) {
        self.accessGroup = accessGroup
    }

    private var base: [String: Any] {
        var q: [String: Any] = [kSecClass as String: kSecClassGenericPassword,
                                kSecAttrService as String: Self.service,
                                kSecAttrAccount as String: Self.account,
                                kSecUseDataProtectionKeychain as String: true]
        if let accessGroup { q[kSecAttrAccessGroup as String] = accessGroup }
        return q
    }

    public func read() -> Data? {
        var q = base
        q[kSecReturnData as String] = true
        q[kSecMatchLimit as String] = kSecMatchLimitOne
        var out: CFTypeRef?
        guard SecItemCopyMatching(q as CFDictionary, &out) == errSecSuccess else { return nil }
        return out as? Data
    }

    public func write(_ kit: Data?) {
        guard let kit else {
            SecItemDelete(base as CFDictionary)
            return
        }
        let attrs: [String: Any] = [kSecValueData as String: kit,
                                    kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly]
        let status = SecItemUpdate(base as CFDictionary, attrs as CFDictionary)
        if status == errSecItemNotFound {
            var add = base
            attrs.forEach { add[$0.key] = $0.value }
            SecItemAdd(add as CFDictionary, nil)
        }
    }
}
#endif

/// A kit store in memory (tests, previews).
public final class MemorySendKitStore: SendKitStore, @unchecked Sendable {
    private let lock = NSLock()
    private var kit: Data?
    public private(set) var writes = 0
    public init(_ kit: Data? = nil) { self.kit = kit }
    public func read() -> Data? { lock.withLock { kit } }
    public func write(_ kit: Data?) { lock.withLock { self.kit = kit; writes += 1 } }
}

/// Keeps the kit in the store fresh: writes it when it changed, at most every `minInterval`
/// unless forced, and deletes it when the core has none (left the group, removed).
public actor SendKitRefresher {
    let core: any LocalPocketCore
    let store: any SendKitStore
    let minInterval: TimeInterval
    private var lastRun: Date?

    public init(core: any LocalPocketCore, store: any SendKitStore, minInterval: TimeInterval = 15) {
        self.core = core; self.store = store; self.minInterval = minInterval
    }

    /// Returns true when it asked the core (false: throttled).
    @discardableResult
    public func refresh(force: Bool = false, now: Date = Date()) async -> Bool {
        if !force, let last = lastRun, now.timeIntervalSince(last) < minInterval { return false }
        lastRun = now
        let made: Data?
        do { made = try await core.sendKit() } catch { return true }   // keep the last kit on a passing error
        guard let kit = made else {
            if store.read() != nil { store.write(nil) }
            return true
        }
        if store.read() != kit { store.write(kit) }
        return true
    }
}
