import SwiftUI
import LocalPocketKit
import LocalPocketUI

/// Preview at the top of the detail screen.
/// Text/code: the body. Link: URL with Open. Image: the picture (downsampled) when local.
/// Video: a cover with Play (AVKit) when local. Files: QuickLook when local.
struct PreviewBlock: View {
    let detail: FavoriteDetail
    let onPlay: (URL) -> Void
    let onQuickLook: (URL) -> Void
    @State private var image: UIImage?
    /// The core's thumbnail (images and videos that are not on this iPhone yet).
    @State private var thumb: UIImage?
    @Environment(\.openURL) private var openURL

    var body: some View {
        let s = detail.summary
        switch s.kind {
        case .text, .code:
            Text(detail.body ?? "")
                .font(s.kind == .code ? .callout.monospaced() : .body)
                .foregroundStyle(LP.ink)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(16)
                .background(RoundedRectangle(cornerRadius: 18, style: .continuous).fill(s.kind == .code ? LP.surface2 : LP.surface))
                .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).strokeBorder(LP.line))
        case .link:
            let url = URL(string: detail.body ?? "")
            Card {
                HStack(spacing: 12) {
                    KindTile(.link, size: 44)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(url?.host() ?? (detail.body ?? "")).font(.headline).lineLimit(1)
                        Text(detail.body ?? "").font(.footnote).foregroundStyle(LP.muted).lineLimit(2).textSelection(.enabled)
                    }
                }
                if let url {
                    Button { openURL(url) } label: { Label("Open", systemImage: "safari") }
                        .buttonStyle(PillButtonStyle(prominent: true))
                }
            }
        case .image:
            if let image {
                Image(uiImage: image).resizable().scaledToFit()
                    .frame(maxWidth: .infinity, maxHeight: 320)
                    .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
                    .onTapGesture { if let u = detail.fileURL { onQuickLook(u) } }
                    .accessibilityLabel(Text("Image \(detail.summary.title)"))
                    .accessibilityAddTraits(.isButton)
            } else {
                mediaCover(play: false)
                    .task(id: detail.fileURL) { image = await ImageLoader.thumbnail(detail.fileURL, maxPixel: 1400) }
                    .task(id: detail.summary.thumbnailURL) { thumb = await ImageLoader.coreThumbnail(detail.summary.thumbnailURL, maxPixel: 1024) }
            }
        case .video:
            mediaCover(play: true)
                .task(id: detail.summary.thumbnailURL) { thumb = await ImageLoader.coreThumbnail(detail.summary.thumbnailURL, maxPixel: 1024) }
        case .file:
            Card {
                HStack(spacing: 12) {
                    KindTile(.file, size: 52)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(detail.filename ?? s.title).font(.headline).lineLimit(2)
                        Text([detail.info, Fmt.bytes(s.byteSize)].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · "))
                            .font(.footnote).foregroundStyle(LP.muted)
                    }
                }
                if let u = detail.fileURL {
                    Button { onQuickLook(u) } label: { Label("Preview", systemImage: "eye") }
                        .buttonStyle(PillButtonStyle(prominent: true))
                }
            }
        }
    }

    /// Bold coloured cover from the prototype, with a play button for videos.
    private func mediaCover(play: Bool) -> some View {
        let s = detail.summary
        let local = detail.fileURL
        return ZStack(alignment: .bottomLeading) {
            LinearGradient(colors: [s.kind.tint, s.kind.tint.opacity(0.72)], startPoint: .topLeading, endPoint: .bottomTrailing)
            if let thumb {
                // Color.clear takes exactly the cover's size; the filled image must not grow the ZStack
                // (it pushed the title below the clipped bottom edge).
                Color.clear
                    .overlay(Image(uiImage: thumb).resizable().scaledToFill())
                    .clipped()
                    .overlay(LinearGradient(colors: [.clear, .black.opacity(0.55)], startPoint: .center, endPoint: .bottom))
                    .accessibilityHidden(true)
            }
            RoundedRectangle(cornerRadius: 44, style: .continuous)
                .fill(.white.opacity(0.18))
                .frame(width: 170, height: 170)
                .rotationEffect(.degrees(18))
                .offset(x: 40, y: -60)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing)
            RoundedRectangle(cornerRadius: 22, style: .continuous)
                .fill(.white.opacity(0.12))
                .frame(width: 70, height: 70)
                .rotationEffect(.degrees(-14))
                .offset(x: -30, y: 30)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomTrailing)
            if play {
                Button { if let local { onPlay(local) } } label: {
                    Image(systemName: "play.fill").font(.title2.weight(.bold)).foregroundStyle(.white)
                        .frame(width: 56, height: 56)
                        .background(Circle().fill(.white.opacity(local == nil ? 0.18 : 0.3)))
                }
                .disabled(local == nil)
                .accessibilityLabel(local == nil ? Text("Download to play") : Text("Play"))
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .padding(16)
            }
            VStack(alignment: .leading, spacing: 2) {
                Text((s.title as NSString).deletingPathExtension).font(.lpDisplay(.title2, weight: .heavy)).foregroundStyle(.white)
                    .lineLimit(2)
                Text([detail.info, Fmt.bytes(s.byteSize)].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · "))
                    .font(.subheadline.weight(.medium)).foregroundStyle(.white.opacity(0.9))
            }
            .padding(16)
        }
        .frame(height: 210)
        .clipShape(RoundedRectangle(cornerRadius: 22, style: .continuous))
        .shadow(color: s.kind.tint.opacity(0.35), radius: 14, y: 8)
        .accessibilityElement(children: .contain)
    }
}
