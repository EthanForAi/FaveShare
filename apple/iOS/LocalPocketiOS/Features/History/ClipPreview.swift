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
        .task(id: key) { await load() }
        .accessibilityHidden(true)
    }

    private var hereLocally: Bool { clip.receivedFile.map(\.downloaded) ?? true }
    private var key: String { "\(clip.id)|\(hereLocally)" }

    private func load() async {
        guard !clip.kind.isTextual else { return }
        if let cached = ClipThumbCache.get(key) { image = cached; return }
        var img: UIImage?
        if let d = await model.core.clipThumbnail(id: clip.id) { img = UIImage(data: d) }
        if img == nil, hereLocally, case .file(let url) = (try? await model.core.clipContent(id: clip.id)) ?? .unavailable,
           let cg = await ClipThumbnails.cgImage(for: ClipFiles.named(url, clip: clip), pixels: size * 3) {
            img = UIImage(cgImage: cg)
        }
        guard let img else { return }
        ClipThumbCache.set(img, key)
        withAnimation(.easeOut(duration: 0.2)) { image = img }
    }
}
