import Foundation

/// File bookmarks for clipboard history (architecture §5.6, §9.3).
///
/// The Direct-download Mac build records a bookmark for each copied Finder file; starring or
/// copying the clip later resolves it, so a file that was renamed or moved is still found.
public enum Bookmarks {
    /// A bookmark for `url` (security-scoped on macOS when possible), or nil.
    public static func make(for url: URL) -> Data? {
        #if os(macOS)
        if let d = try? url.bookmarkData(options: [.withSecurityScope], includingResourceValuesForKeys: nil, relativeTo: nil) {
            return d
        }
        #endif
        return try? url.bookmarkData(options: [], includingResourceValuesForKeys: nil, relativeTo: nil)
    }

    /// Keeps the security scope of a resolved bookmark open for the rest of this run, once per
    /// file, so the sandboxed Mac build can copy, open and reveal it (and hand it to other apps).
    /// A no-op outside the sandbox and on iOS.
    public static func keepAccess(_ url: URL) {
        #if os(macOS)
        let first = accessLock.withLock { accessed.insert(url.standardizedFileURL.path).inserted }
        if first { _ = url.startAccessingSecurityScopedResource() }
        #endif
    }

    #if os(macOS)
    private static let accessLock = NSLock()
    nonisolated(unsafe) private static var accessed: Set<String> = []
    #endif

    /// The file a bookmark points to, if it still resolves to an existing file.
    public static func resolve(_ data: Data) -> URL? {
        #if os(macOS)
        let attempts: [URL.BookmarkResolutionOptions] = [[.withSecurityScope, .withoutUI], [.withoutUI]]
        #else
        let attempts: [URL.BookmarkResolutionOptions] = [[.withoutUI]]
        #endif
        for options in attempts {
            var stale = false
            if let url = try? URL(resolvingBookmarkData: data, options: options, relativeTo: nil, bookmarkDataIsStale: &stale) {
                // A stale bookmark still resolved; the file may simply have moved.
                return FileManager.default.fileExists(atPath: url.path) ? url : nil
            }
        }
        return nil
    }
}

/// Gives asset files (stored by hash, without a name) their original file name, so QuickLook,
/// drag-out and the share sheet see the right name and type. Uses hard links inside the data
/// directory (same volume, no copy); falls back to the raw asset path.
struct NamedFiles {
    let root: URL

    init(dataDirectory: URL) {
        root = dataDirectory.appendingPathComponent("named", isDirectory: true)
    }

    static func sanitize(_ name: String?, fallback: String) -> String {
        var n = (name ?? "").replacingOccurrences(of: "/", with: "-").replacingOccurrences(of: ":", with: "-")
        n = n.trimmingCharacters(in: .whitespacesAndNewlines)
        while n.hasPrefix(".") { n.removeFirst() }
        if n.isEmpty { n = fallback }
        return shortened(n)
    }

    /// At most 200 characters and 255 UTF-8 bytes (the APFS name limit), keeping a short
    /// extension so the shortened name still opens as the same type.
    static func shortened(_ n: String) -> String {
        let maxCharacters = 200, maxBytes = 255
        if n.count <= maxCharacters && n.utf8.count <= maxBytes { return n }
        let ext = (n as NSString).pathExtension
        let suffix = !ext.isEmpty && ext.count <= 16 && ext.utf8.count <= 64 ? "." + ext : ""
        let whole = suffix.isEmpty ? Substring(n) : n.dropLast(suffix.count)
        var base = whole.prefix(maxCharacters - suffix.count)
        while !base.isEmpty && base.utf8.count + suffix.utf8.count > maxBytes { base.removeLast() }
        if base.isEmpty {
            // One huge character (a long combining sequence): cut it by scalars instead.
            var scalars = String.UnicodeScalarView(), bytes = suffix.utf8.count
            for s in whole.unicodeScalars {
                bytes += String(s).utf8.count
                if bytes > maxBytes { break }
                scalars.append(s)
            }
            base = Substring(String(scalars))
        }
        return String(base) + suffix
    }

    /// A path named `filename` that refers to the same bytes as `assetPath`.
    func url(favoriteId: String, assetPath: String, filename: String?) -> URL {
        let asset = URL(fileURLWithPath: assetPath)
        let name = Self.sanitize(filename, fallback: favoriteId)
        let dir = root.appendingPathComponent(favoriteId, isDirectory: true)
        let target = dir.appendingPathComponent(name)
        let fm = FileManager.default
        if Self.sameFile(assetPath, target.path) { return target }
        // Callers can ask at the same moment (the detail view loading while Copy or a drag asks
        // for the file). Each links under a name of its own and renames it into place, which
        // replaces atomically: none deletes another's folder half-way and falls back to the raw
        // asset, which other apps get as a hash-named file without an extension.
        let tmp = dir.appendingPathComponent(".\(UUID().uuidString).tmp")
        defer { try? fm.removeItem(at: tmp) }   // left behind when the rename found the same file
        do {
            try fm.createDirectory(at: dir, withIntermediateDirectories: true)
            try fm.linkItem(at: asset, to: tmp)
            guard rename(tmp.path, target.path) == 0 else { throw CocoaError(.fileWriteUnknown) }
        } catch {
            if !Self.sameFile(assetPath, target.path) { return asset }
        }
        // Links under an older name of this favorite (renamed since).
        for other in (try? fm.contentsOfDirectory(atPath: dir.path)) ?? [] where other != name && !other.hasPrefix(".") {
            try? fm.removeItem(at: dir.appendingPathComponent(other))
        }
        return target
    }

    /// Both paths exist and are the same file (one is a hard link to the other).
    static func sameFile(_ a: String, _ b: String) -> Bool {
        let fm = FileManager.default
        guard let x = try? fm.attributesOfItem(atPath: a), let y = try? fm.attributesOfItem(atPath: b),
              let ix = x[.systemFileNumber] as? NSNumber, let iy = y[.systemFileNumber] as? NSNumber else { return false }
        return ix == iy && (x[.systemNumber] as? NSNumber) == (y[.systemNumber] as? NSNumber)
    }

    /// Removes links older than `age` (they keep deleted assets' bytes alive otherwise).
    func clean(olderThan age: TimeInterval) {
        let fm = FileManager.default
        guard let dirs = try? fm.contentsOfDirectory(at: root, includingPropertiesForKeys: [.contentModificationDateKey]) else { return }
        let limit = Date().addingTimeInterval(-age)
        for d in dirs {
            let m = (try? d.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate) ?? .distantPast
            if m < limit { try? fm.removeItem(at: d) }
        }
    }
}
