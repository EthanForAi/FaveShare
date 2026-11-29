import AppKit
import ImageIO
import QuickLookThumbnailing
import ServiceManagement
import UniformTypeIdentifiers
import LocalPocketKit

/// Drag-out support: chat apps take the dragged file's name from its path, but assets are stored by hash,
/// so each drag gets a hard link (or copy) named with the original file name (TC23).
enum DragOut {
    static var root: URL { FileManager.default.temporaryDirectory.appendingPathComponent("LocalPocket-Drag", isDirectory: true) }

    /// A file name that is safe on disk and never empty.
    static func sanitize(_ name: String) -> String {
        var s = name.replacingOccurrences(of: "/", with: "-").replacingOccurrences(of: ":", with: "-")
        s = s.trimmingCharacters(in: .whitespacesAndNewlines.union(.controlCharacters))
        while s.hasPrefix(".") { s.removeFirst() }
        if s.isEmpty { s = String(localized: "File") }
        return String(s.prefix(240))
    }

    /// Returns a URL to the same bytes under `filename`. Uses the source itself if it already has that name.
    static func namedFile(for source: URL, filename: String?) throws -> URL {
        let name = sanitize(filename ?? source.lastPathComponent)
        if source.lastPathComponent == name { return source }
        let dir = root.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let dest = dir.appendingPathComponent(name)
        do { try FileManager.default.linkItem(at: source, to: dest) } catch { try FileManager.default.copyItem(at: source, to: dest) }
        return dest
    }

    /// True for files we created for a drag (dropping them back in must not import a duplicate).
    static func isOurs(_ url: URL) -> Bool { url.standardizedFileURL.path.hasPrefix(root.standardizedFileURL.path) }

    /// Removes drag folders older than a day.
    static func cleanup(olderThan age: TimeInterval = 86_400) {
        let fm = FileManager.default
        guard let dirs = try? fm.contentsOfDirectory(at: root, includingPropertiesForKeys: [.creationDateKey]) else { return }
        for d in dirs {
            let created = (try? d.resourceValues(forKeys: [.creationDateKey]).creationDate) ?? .distantPast
            if Date().timeIntervalSince(created) > age { try? fm.removeItem(at: d) }
        }
    }

    /// Item provider for dragging a favorite out of the app.
    static func provider(kind: FavoriteKind, text: String?, fileURL: URL?, filename: String?) -> NSItemProvider? {
        if kind.isTextual {
            guard let text else { return nil }
            if kind == .link, let url = URL(string: text) { return NSItemProvider(object: url as NSURL) }
            return NSItemProvider(object: text as NSString)
        }
        guard let fileURL, let named = try? namedFile(for: fileURL, filename: filename) else { return nil }
        let p = NSItemProvider(contentsOf: named)
        p?.suggestedName = named.lastPathComponent
        return p
    }
}

/// `NSSharingServicePicker` anchored to a view (Mail, Messages, AirDrop, WeChat…).
@MainActor
enum SharePresenter {
    static func share(_ items: [Any], from view: NSView?) {
        guard !items.isEmpty else { return }
        let picker = NSSharingServicePicker(items: items)
        if let view, view.window != nil {
            picker.show(relativeTo: view.bounds, of: view, preferredEdge: .minY)
        } else if let content = NSApp.keyWindow?.contentView {
            let r = NSRect(x: content.bounds.midX, y: content.bounds.midY, width: 1, height: 1)
            picker.show(relativeTo: r, of: content, preferredEdge: .minY)
        }
    }

    /// What to share for a favorite: text, URL or the file (renamed to its original name).
    static func items(for detail: FavoriteDetail) -> [Any] {
        let kind = detail.summary.kind
        if kind.isTextual {
            let body = detail.body ?? detail.summary.title
            if kind == .link, let url = URL(string: body) { return [url] }
            return [body]
        }
        guard let url = detail.fileURL else { return [] }
        return [(try? DragOut.namedFile(for: url, filename: detail.filename)) ?? url]
    }
}

/// Start at login (`SMAppService.mainApp`), needed for background sync.
@MainActor
enum LoginItem {
    enum State: Equatable { case on, off, needsApproval, unavailable }

    static var state: State {
        switch SMAppService.mainApp.status {
        case .enabled: return .on
        case .requiresApproval: return .needsApproval
        case .notRegistered: return .off
        case .notFound: return .unavailable
        @unknown default: return .off
        }
    }

    static func set(_ on: Bool) throws {
        if on { try SMAppService.mainApp.register() } else { try SMAppService.mainApp.unregister() }
    }

    static func openSystemSettings() { SMAppService.openSystemSettingsLoginItems() }
}

/// QuickLook thumbnails for files on this Mac, cached in memory (MAC-08).
@MainActor
final class ThumbnailService {
    static let shared = ThumbnailService()
    private let cache = NSCache<NSURL, NSImage>()
    private var misses = Set<URL>()

    func cached(_ url: URL) -> NSImage? { cache.object(forKey: url as NSURL) }

    func thumbnail(for url: URL, size: CGSize = CGSize(width: 512, height: 512)) async -> NSImage? {
        if let hit = cached(url) { return hit }
        if misses.contains(url) { return nil }
        let scale = NSScreen.main?.backingScaleFactor ?? 2
        let request = QLThumbnailGenerator.Request(fileAt: url, size: size, scale: scale, representationTypes: .thumbnail)
        do {
            let rep = try await QLThumbnailGenerator.shared.generateBestRepresentation(for: request)
            let image = rep.nsImage
            cache.setObject(image, forKey: url as NSURL)
            return image
        } catch {
            misses.insert(url)
            return nil
        }
    }
}

/// Loads small images off the main thread with ImageIO (the core's thumbnails are JPEG files
/// **without an extension**, so the type is sniffed from the content), cached in memory.
/// Thumbnail paths are content-addressed, so a URL never changes its pixels.
@MainActor
final class ImageLoader {
    static let shared = ImageLoader()
    private let cache = NSCache<NSString, NSImage>()
    private var missing = Set<String>()

    init() { cache.countLimit = 600 }

    func cached(_ url: URL, maxPixel: Int = 256) -> NSImage? { cache.object(forKey: key(url, maxPixel)) }

    /// A downsampled image (longest side ≤ `maxPixel`), or nil if the file is missing or not an image.
    func image(at url: URL, maxPixel: Int = 256) async -> NSImage? {
        let k = key(url, maxPixel)
        if let hit = cache.object(forKey: k) { return hit }
        if missing.contains(k as String) { return nil }
        let cg = await Task.detached(priority: .userInitiated) { Self.decode(url, maxPixel: maxPixel) }.value
        guard let cg else {
            // Remember "not an image" only for a file that is there: one still being written (or not
            // downloaded yet) is looked at again next time.
            if FileManager.default.fileExists(atPath: url.path) { missing.insert(k as String) }
            return nil
        }
        let img = NSImage(cgImage: cg, size: NSSize(width: cg.width, height: cg.height))
        cache.setObject(img, forKey: k)
        return img
    }

    private func key(_ url: URL, _ maxPixel: Int) -> NSString { "\(maxPixel)|\(url.path)" as NSString }

    nonisolated static func decode(_ url: URL, maxPixel: Int) -> CGImage? {
        guard let src = CGImageSourceCreateWithURL(url as CFURL, [kCGImageSourceShouldCache: false] as CFDictionary) else { return nil }
        let opts: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: maxPixel,
            kCGImageSourceShouldCacheImmediately: true,
        ]
        return CGImageSourceCreateThumbnailAtIndex(src, 0, opts as CFDictionary)
    }
}
