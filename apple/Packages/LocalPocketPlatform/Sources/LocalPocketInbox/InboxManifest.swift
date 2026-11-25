import Foundation

/// What the Share Extension saved. Written as `manifest.json` next to the payload.
public enum InboxItemType: String, Codable, Sendable, CaseIterable {
    case text, link, image, movie, file

    /// Whether the item carries a payload file in its folder.
    public var hasFile: Bool { self == .image || self == .movie || self == .file }
}

/// `manifest.json` in `inbox/<uuid>/`. Small, versioned, tolerant of unknown fields.
public struct InboxManifest: Codable, Sendable, Equatable {
    public static let fileName = "manifest.json"
    public static let currentVersion = 1

    public var version: Int
    public var type: InboxItemType
    /// Name of the payload file inside the item folder (files only).
    public var payloadFile: String?
    /// File name as it was in the source app.
    public var originalFilename: String?
    /// Optional title (e.g. a web page title).
    public var title: String?
    /// Body for `.text`.
    public var text: String?
    /// URL string for `.link`.
    public var url: String?
    /// Target collection, nil = Unsorted.
    public var collectionId: String?
    /// Bundle id or name of the app the share came from, when known.
    public var sourceApp: String?
    public var createdAt: Date

    public init(type: InboxItemType, payloadFile: String? = nil, originalFilename: String? = nil, title: String? = nil,
                text: String? = nil, url: String? = nil, collectionId: String? = nil, sourceApp: String? = nil, createdAt: Date = Date()) {
        self.version = Self.currentVersion
        self.type = type; self.payloadFile = payloadFile; self.originalFilename = originalFilename; self.title = title
        self.text = text; self.url = url; self.collectionId = collectionId; self.sourceApp = sourceApp; self.createdAt = createdAt
    }

    public static func decode(_ data: Data) throws -> InboxManifest {
        let d = JSONDecoder()
        d.dateDecodingStrategy = .iso8601
        return try d.decode(InboxManifest.self, from: data)
    }

    public func encoded() throws -> Data {
        let e = JSONEncoder()
        e.dateEncodingStrategy = .iso8601
        e.outputFormatting = [.sortedKeys]
        return try e.encode(self)
    }
}

/// Collections as the main app last saw them, so the extension can offer a picker without the core.
public struct CollectionsSnapshot: Codable, Sendable, Equatable {
    public struct Entry: Codable, Sendable, Equatable, Identifiable {
        public var id: String
        public var name: String
        public var colorIndex: Int
        public init(id: String, name: String, colorIndex: Int) { self.id = id; self.name = name; self.colorIndex = colorIndex }
    }
    public var collections: [Entry]
    public init(collections: [Entry]) { self.collections = collections }

    public static func load(from group: AppGroup) -> CollectionsSnapshot {
        guard let data = try? Data(contentsOf: group.collectionsSnapshotURL),
              let s = try? JSONDecoder().decode(CollectionsSnapshot.self, from: data) else { return CollectionsSnapshot(collections: []) }
        return s
    }

    public func save(to group: AppGroup) throws {
        try FileManager.default.createDirectory(at: group.root, withIntermediateDirectories: true)
        try JSONEncoder().encode(self).write(to: group.collectionsSnapshotURL, options: .atomic)
    }
}
