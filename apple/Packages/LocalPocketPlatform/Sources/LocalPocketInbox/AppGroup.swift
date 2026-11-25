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
