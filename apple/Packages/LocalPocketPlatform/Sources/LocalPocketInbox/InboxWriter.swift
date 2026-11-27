import Foundation

/// Writes shared items into `inbox/<uuid>/`. Used by the Share Extension.
///
/// Files are copied with `FileManager.copyItem` (copyfile/clonefile: streamed, never loaded into
/// memory) under `NSFileCoordinator`. The manifest is written last with an atomic rename, so a
/// folder without `manifest.json` is incomplete and the ingestor leaves it alone.
public struct InboxWriter: Sendable {
    public let group: AppGroup

    public init(group: AppGroup) { self.group = group }

    public enum WriteError: Error, Equatable {
        case emptyText
        case sourceUnreadable
    }

    /// Saves a text note.
    @discardableResult
    public func writeText(_ text: String, title: String? = nil, collectionId: String?, sourceApp: String? = nil) throws -> URL {
        guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw WriteError.emptyText }
        let dir = try makeItemFolder()
        return try finish(dir, InboxManifest(type: .text, title: title, text: text, collectionId: collectionId, sourceApp: sourceApp))
    }

    /// Saves a web link.
    @discardableResult
    public func writeLink(_ url: URL, title: String? = nil, collectionId: String?, sourceApp: String? = nil) throws -> URL {
        let dir = try makeItemFolder()
        return try finish(dir, InboxManifest(type: .link, title: title, url: url.absoluteString, collectionId: collectionId, sourceApp: sourceApp))
    }

    /// Copies a file (image, movie or any document) into the inbox.
    /// - Parameter source: a readable file URL; for item-provider files, call this inside the provider's callback.
    @discardableResult
    public func writeFile(copying source: URL, type: InboxItemType, originalFilename: String? = nil, title: String? = nil,
                          collectionId: String?, sourceApp: String? = nil) throws -> URL {
        let name = Self.sanitizedFilename(originalFilename ?? source.lastPathComponent)
        let dir = try makeItemFolder()
        let dest = dir.appendingPathComponent(name)
        var coordError: NSError?
        var copyError: Error?
        let scoped = source.startAccessingSecurityScopedResource()
        defer { if scoped { source.stopAccessingSecurityScopedResource() } }
        NSFileCoordinator(filePresenter: nil).coordinate(readingItemAt: source, options: [.withoutChanges], error: &coordError) { readURL in
            do { try FileManager.default.copyItem(at: readURL, to: dest) } catch { copyError = error }
        }
        if let e = coordError ?? copyError {
            try? FileManager.default.removeItem(at: dir)
            throw e
        }
        let manifest = InboxManifest(type: type.hasFile ? type : .file, payloadFile: name, originalFilename: originalFilename ?? source.lastPathComponent,
                                     title: title, collectionId: collectionId, sourceApp: sourceApp)
        return try finish(dir, manifest)
    }

    // MARK: Helpers

    private func makeItemFolder() throws -> URL {
        let dir = group.inboxURL.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }

    private func finish(_ dir: URL, _ manifest: InboxManifest) throws -> URL {
        do {
            try manifest.encoded().write(to: dir.appendingPathComponent(InboxManifest.fileName), options: .atomic)
        } catch {
            try? FileManager.default.removeItem(at: dir)
            throw error
        }
        return dir
    }

    /// A safe single path component: no separators, no leading dot, at most 200 characters (and
    /// at most 255 UTF-16 units, the file system's limit for one name). Sanitizing a result again
    /// returns it unchanged: the ingestor sanitizes the manifest's `payloadFile` once more and has to
    /// arrive at the name the payload was written under.
    public static func sanitizedFilename(_ raw: String) -> String {
        var s = raw.replacingOccurrences(of: "/", with: "-").replacingOccurrences(of: ":", with: "-")
        let edges = CharacterSet.whitespacesAndNewlines.union(.controlCharacters)
        // Trim and drop leading dots until neither applies (". notes.txt" must not keep a leading space).
        while true {
            let cleaned = String(s.trimmingCharacters(in: edges).drop(while: { $0 == "." }))
            if cleaned == s { break }
            s = cleaned
        }
        // Compared without case: on a case-insensitive volume "MANIFEST.JSON" is the manifest's own name.
        if s.lowercased() == InboxManifest.fileName { s = "shared-" + s }
        if s.count > 200 || s.utf16.count > 255 {
            var ext = (s as NSString).pathExtension
            if ext.count > 20 || ext.utf16.count > 60 { ext = "" }   // not a real extension: cut the whole name
            var stem = String((ext.isEmpty ? s : (s as NSString).deletingPathExtension).prefix(190))
            // Emoji sequences and decomposed Hangul take several UTF-16 units per character.
            let extUnits = ext.isEmpty ? 0 : ext.utf16.count + 1
            while stem.utf16.count + extUnits > 255, !stem.isEmpty { stem.removeLast() }
            if ext.isEmpty { stem = stem.trimmingCharacters(in: edges) }   // the cut may land on a space
            s = ext.isEmpty ? stem : stem + "." + ext
        }
        // Fallback name, translated by the host app's (Share Extension's) String Catalog.
        return s.isEmpty ? NSLocalizedString("Shared file", bundle: .main, comment: "Name for a shared file without a name") : s
    }
}

/// Darwin notification that tells a running main app the inbox has new items.
public enum InboxSignal {
    public static let name = "com.localpocket.shared.inbox-changed"

    /// Post from the extension after writing an item.
    public static func post() {
        CFNotificationCenterPostNotification(CFNotificationCenterGetDarwinNotifyCenter(), CFNotificationName(name as CFString), nil, nil, true)
    }

    /// Calls `handler` (on an arbitrary thread) whenever the signal is posted. Keep the observer alive.
    public final class Observer: @unchecked Sendable {
        private let handler: @Sendable () -> Void

        public init(handler: @escaping @Sendable () -> Void) {
            self.handler = handler
            let me = Unmanaged.passUnretained(self).toOpaque()
            CFNotificationCenterAddObserver(CFNotificationCenterGetDarwinNotifyCenter(), me, { _, observer, _, _, _ in
                guard let observer else { return }
                Unmanaged<Observer>.fromOpaque(observer).takeUnretainedValue().handler()
            }, InboxSignal.name as CFString, nil, .deliverImmediately)
        }

        deinit {
            CFNotificationCenterRemoveEveryObserver(CFNotificationCenterGetDarwinNotifyCenter(), Unmanaged.passUnretained(self).toOpaque())
        }
    }
}
