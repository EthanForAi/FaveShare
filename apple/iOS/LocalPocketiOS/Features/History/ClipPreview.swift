import SwiftUI
import UIKit
import UniformTypeIdentifiers
import LocalPocketKit
import LocalPocketUI

/// Files of History items, named so Quick Look can tell what they are.
enum ClipFiles {
    /// `url` itself when it has an extension; otherwise a link to it named after the clip
    /// ("Contract.pdf", or the name plus an extension from the MIME type).
    static func named(_ url: URL, clip: HistoryClip) -> URL {
        if !url.pathExtension.isEmpty { return url }
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("clip-preview", isDirectory: true)
            .appendingPathComponent(clip.id, isDirectory: true)
        let raw = clip.text.replacingOccurrences(of: "/", with: "-").trimmingCharacters(in: .whitespacesAndNewlines)
        var name = raw.isEmpty ? String(localized: "Item") : raw
        if (name as NSString).pathExtension.isEmpty {
            let ext = clip.mime.flatMap { UTType(mimeType: $0)?.preferredFilenameExtension }
                ?? (clip.kind == .video ? "mov" : clip.kind == .image ? "png" : nil)
            guard let ext else { return url }
            name += "." + ext
        }
        let out = dir.appendingPathComponent(name)
        if fm.fileExists(atPath: out.path) { return out }
        try? fm.createDirectory(at: dir, withIntermediateDirectories: true)
        if (try? fm.linkItem(at: url, to: out)) == nil { try? fm.copyItem(at: url, to: out) }
        return fm.fileExists(atPath: out.path) ? out : url
    }
}

/// Previews already drawn, by clip (and whether its file is here).
@MainActor
enum ClipThumbCache {
    private static let cache: NSCache<NSString, UIImage> = {
        let c = NSCache<NSString, UIImage>()
        c.countLimit = 300
        return c
    }()
    static func get(_ key: String) -> UIImage? { cache.object(forKey: key as NSString) }
    static func set(_ image: UIImage, _ key: String) { cache.setObject(image, forKey: key as NSString) }
}

/// The picture at the start of a History row: a preview for images, videos and files (sent by
/// the device that copied it, or drawn from the file here), else the kind's icon.
struct ClipThumb: View {
    @Environment(AppModel.self) private var model
    let clip: HistoryClip
    var size: CGFloat = 48
    @State private var image: UIImage?

    var body: some View {
        ZStack {
            if let image {
                Image(uiImage: image)
                    .resizable()
                    .scaledToFill()
                    .frame(width: size, height: size)
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(LP.line))
                    .transition(.opacity)
                if clip.kind == .video {
                    Image(systemName: "play.circle.fill")
                        .font(.system(size: size * 0.42))
                        .symbolRenderingMode(.palette)
                        .foregroundStyle(.white, .black.opacity(0.45))
                }
            } else {
                KindTile(clip.kind, size: size)
            }
        }
        .frame(width: size, height: size)
        .task(id: Self.taskKey(clip, historyVersion: model.historyVersion, hasImage: image != nil)) { await load() }
        .accessibilityHidden(true)
    }

    static func hereLocally(_ clip: HistoryClip) -> Bool { clip.receivedFile.map(\.downloaded) ?? true }
    /// Cache key: the clip, and whether its file is here (a download draws it again from the file if needed).
    static func cacheKey(_ clip: HistoryClip) -> String { "\(clip.id)|\(hereLocally(clip))" }
    /// Identity of the loading task: the cache key, plus History's version while there is no picture
    /// yet, so a preview that reaches this iPhone after its clip is picked up on the next change.
    static func taskKey(_ clip: HistoryClip, historyVersion: Int, hasImage: Bool) -> String {
        hasImage ? cacheKey(clip) : "\(cacheKey(clip))|v\(historyVersion)"
    }

    /// The picture from the given sources: the sender's preview first, then the file if it is here.
    static func picture(for clip: HistoryClip, preview: () async -> Data?, file: () async -> URL?,
                        render: (URL) async -> UIImage?) async -> UIImage? {
        guard !clip.kind.isTextual else { return nil }
        if let d = await preview(), let img = UIImage(data: d) { return img }
        guard hereLocally(clip), let url = await file() else { return nil }
        return await render(ClipFiles.named(url, clip: clip))
    }

    private func load() async {
        let key = Self.cacheKey(clip)
        if let cached = ClipThumbCache.get(key) { image = cached; return }
        let core = model.core, id = clip.id, px = size * 3
        let img = await Self.picture(for: clip,
                                     preview: { await core.clipThumbnail(id: id) },
                                     file: { if case .file(let u) = (try? await core.clipContent(id: id)) ?? .unavailable { return u }; return nil },
                                     render: { url in await ClipThumbnails.cgImage(for: url, pixels: px).map { UIImage(cgImage: $0) } })
        guard let img else { return }
        ClipThumbCache.set(img, key)
        withAnimation(.easeOut(duration: 0.2)) { image = img }
    }
}
