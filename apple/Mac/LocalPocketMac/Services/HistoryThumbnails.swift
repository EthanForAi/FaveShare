import AppKit
import QuickLookThumbnailing
import LocalPocketKit
import LocalPocketUI

/// Thumbnails for History clips (images, videos, PDFs and other files QuickLook can draw).
///
/// Two sources:
/// - the small preview (`core.clipThumbnail`, a JPEG of at most 240 px) that the device which copied
///   the item made. It comes with a clip from my other devices before its file is downloaded, so it
///   is the only picture of a clip that is not here yet; list rows use it first, since it is enough
///   for a 40 pt tile and far cheaper than decoding a 30 MB photo.
/// - the file from `core.clipContent(id:)`: the cached copy in `history-cache/`, a downloaded file, or
///   the original through its (security-scoped) bookmark, which RustCore resolves. Images are decoded
///   with ImageIO, everything else goes through `QLThumbnailGenerator`; both run off the main thread.
///   The large preview in the right column uses it first.
///
/// Results are cached in memory by clip id, size and whether the file is here, so a clip that
/// finishes downloading is drawn again. A miss is remembered only once the file is here: before
/// that, the preview or the file may still arrive.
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

    /// The clip's file is on this Mac (always, except a clip from my other devices not downloaded yet).
    static func isHere(_ clip: HistoryClip) -> Bool { clip.receivedFile?.downloaded ?? true }

    /// Identity of a view's loading task: it loads again when the file arrives or goes missing.
    static func taskKey(_ clip: HistoryClip) -> String { "\(clip.id)|\(clip.sourceMissing)|\(isHere(clip))" }

    func cached(_ clip: HistoryClip, maxPixel: Int) -> NSImage? {
        cache.object(forKey: key(clip, maxPixel))
    }

    /// The thumbnail, or nil when the clip has none (the caller shows the KindTile).
    func thumbnail(for clip: HistoryClip, core: any LocalPocketCore, maxPixel: Int) async -> NSImage? {
        let id = clip.id
        return await thumbnail(for: clip, maxPixel: maxPixel,
                               file: {
                                   guard case .file(let url)? = try? await core.clipContent(id: id) else { return nil }
                                   return url
                               },
                               preview: { await core.clipThumbnail(id: id) })
    }

    /// The thumbnail from the given sources (tests pass their own).
    func thumbnail(for clip: HistoryClip, maxPixel: Int,
                   file: @escaping @Sendable () async -> URL?,
                   preview: @escaping @Sendable () async -> Data?) async -> NSImage? {
        guard Self.applies(to: clip) else { return nil }
        let k = key(clip, maxPixel)
        if let hit = cache.object(forKey: k) { return hit }
        if misses.contains(k as String) { return nil }
        if let running = inflight[k as String] { return await running.value }
        let kind = clip.kind
        let here = Self.isHere(clip)
        // The preview is enough for list rows; the large view wants the file when it is here.
        let previewFirst = !here || maxPixel <= Int(ClipThumbnails.pixels)
        let task = Task<NSImage?, Never> {
            func fromPreview() async -> NSImage? { await preview().flatMap(Self.image(preview:)) }
            func fromFile() async -> NSImage? {
                guard here, let url = await file() else { return nil }
                return await Self.render(url: url, kind: kind, maxPixel: maxPixel)
            }
            if previewFirst { if let i = await fromPreview() { return i }; return await fromFile() }
            if let i = await fromFile() { return i }
            return await fromPreview()
        }
        inflight[k as String] = task
        let image = await task.value
        inflight[k as String] = nil
        if let image { cache.setObject(image, forKey: k) } else if here { misses.insert(k as String) }
        return image
    }

    private func key(_ clip: HistoryClip, _ px: Int) -> NSString { "\(px)|\(clip.id)|\(Self.isHere(clip))" as NSString }

    /// A preview JPEG as an image sized in pixels, or nil when it doesn't decode.
    nonisolated static func image(preview data: Data) -> NSImage? {
        guard let src = CGImageSourceCreateWithData(data as CFData, nil),
              let cg = CGImageSourceCreateImageAtIndex(src, 0, nil) else { return nil }
        return NSImage(cgImage: cg, size: NSSize(width: cg.width, height: cg.height))
    }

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
