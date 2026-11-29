import Foundation

/// Locations inside the App Group container shared by the iPhone app and its Share Extension.
///
/// Layout:
/// ```
/// <container>/inbox/<uuid>/manifest.json    written last, marks the item complete
/// <container>/inbox/<uuid>/<payload file>   the shared file (files, images, movies)
/// <container>/collections.json              snapshot of collections for the extension's picker
/// ```
public struct AppGroup: Sendable {
    /// The App Group identifier used by both targets.
    public static let identifier = "group.com.localpocket.shared"

    /// Root of the shared container.
    public let root: URL

    public init(root: URL) { self.root = root }

    /// The real App Group container, or a private fallback directory when the group is not
    /// provisioned (unsigned builds). The fallback is not shared with the extension.
    public static func shared(fileManager: FileManager = .default) -> AppGroup {
        if let url = fileManager.containerURL(forSecurityApplicationGroupIdentifier: identifier) {
            return AppGroup(root: url)
        }
        let base = (try? fileManager.url(for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true))
            ?? fileManager.temporaryDirectory
        return AppGroup(root: base.appendingPathComponent("LocalPocketShared", isDirectory: true))
    }

    /// True when `root` is the real shared container (the extension can see it).
    public static var isProvisioned: Bool {
        FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: identifier) != nil
    }

    public var inboxURL: URL { root.appendingPathComponent("inbox", isDirectory: true) }
    public var collectionsSnapshotURL: URL { root.appendingPathComponent("collections.json") }
}

// MARK: Subscription answer for the Share Extension

/// The iPhone app's last subscription answer, written to the App Group so the Share Extension
/// can trust it. StoreKit isn't reliable inside an extension, and personal installs are unlocked
/// by the app only, so the extension accepts either StoreKit's answer or this one.
public struct SharedEntitlement: Codable, Equatable, Sendable {
    /// Paid features were allowed when the app last checked.
    public var allowed: Bool
    /// When that ends (the subscription's expiry); nil means no end date.
    public var until: Date?

    public init(allowed: Bool, until: Date?) {
        self.allowed = allowed
        self.until = until
    }

    /// True while saving is allowed: allowed, and not past `until`.
    public func allows(at now: Date = Date()) -> Bool {
        guard allowed else { return false }
        if let until { return until > now }
        return true
    }
}

extension AppGroup {
    public var entitlementURL: URL { root.appendingPathComponent("entitlement.json") }

    /// Written by the app whenever its subscription answer changes.
    public func writeEntitlement(_ entitlement: SharedEntitlement) throws {
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        try JSONEncoder().encode(entitlement).write(to: entitlementURL, options: .atomic)
    }

    /// The app's last answer, or nil if it never wrote one.
    public func readEntitlement() -> SharedEntitlement? {
        guard let data = try? Data(contentsOf: entitlementURL) else { return nil }
        return try? JSONDecoder().decode(SharedEntitlement.self, from: data)
    }
}
