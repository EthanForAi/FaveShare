import AppKit
import QuickLookThumbnailing
import LocalPocketKit

/// Thumbnails for History clips (images, videos, PDFs and other files QuickLook can draw).
///
/// The file comes from `core.clipContent(id:)`: the cached copy in `history-cache/`, or the original
/// through its (security-scoped) bookmark, which RustCore resolves. Images are decoded with ImageIO,
/// everything else goes through `QLThumbnailGenerator`; both run off the main thread. Results (and
/// misses) are cached in memory by clip id, which never changes its content.
@MainActor
final class HistoryThumbnails {
    static let shared = HistoryThumbnails()

    /// Longest side in pixels for list rows (40 pt tiles at 2×, with room for cropping).
    static let rowPixels = 120
    /// Longest side for the selected-clip preview in the right column.
    static let previewPixels = 1200

    private let cache = NSCache<NSString, NSImage>()
    private var misses = Set<String>()
    private var inflight: [String: Task<NSImage?, Never>] = [:]

    init() { cache.countLimit = 400 }

    /// Whether a clip can have a thumbnail at all (no file behind text, name-only or missing clips).
    static func applies(to clip: HistoryClip) -> Bool {
        !clip.kind.isTextual && !clip.nameOnly && !clip.sourceMissing
    }

    func cached(_ clip: HistoryClip, maxPixel: Int) -> NSImage? {
        cache.object(forKey: key(clip.id, maxPixel))
    }

    /// The thumbnail, or nil when the clip has none (the caller shows the KindTile).
    func thumbnail(for clip: HistoryClip, core: any LocalPocketCore, maxPixel: Int) async -> NSImage? {
        guard Self.applies(to: clip) else { return nil }
        let k = key(clip.id, maxPixel)
        if let hit = cache.object(forKey: k) { return hit }
        if misses.contains(k as String) { return nil }
        if let running = inflight[k as String] { return await running.value }
        let kind = clip.kind
        let id = clip.id
        let task = Task<NSImage?, Never> {
            guard case .file(let url)? = try? await core.clipContent(id: id) else { return nil }
            return await Self.render(url: url, kind: kind, maxPixel: maxPixel)
        }
        inflight[k as String] = task
        let image = await task.value
        inflight[k as String] = nil
        if let image { cache.setObject(image, forKey: k) } else { misses.insert(k as String) }
        return image
    }

    private func key(_ id: String, _ px: Int) -> NSString { "\(px)|\(id)" as NSString }

    private static func render(url: URL, kind: FavoriteKind, maxPixel: Int) async -> NSImage? {
        if kind == .image {
            let cg = await Task.detached(priority: .userInitiated) { () -> CGImage? in
                let scoped = url.startAccessingSecurityScopedResource()
                defer { if scoped { url.stopAccessingSecurityScopedResource() } }
                return ImageLoader.decode(url, maxPixel: maxPixel)
            }.value
            if let cg { return NSImage(cgImage: cg, size: NSSize(width: cg.width, height: cg.height)) }
            // Not a decodable image: show the type tile rather than QuickLook's generic document icon.
            return nil
        }
        // Videos, PDFs and documents (and images ImageIO can't read): QuickLook, real thumbnails only.
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let side = CGFloat(maxPixel) / 2
        let request = QLThumbnailGenerator.Request(fileAt: url, size: CGSize(width: side, height: side), scale: 2,
                                                   representationTypes: .thumbnail)
        return try? await QLThumbnailGenerator.shared.generateBestRepresentation(for: request).nsImage
    }
}
