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
                .background(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).fill(s.kind == .code ? LP.surface2 : LP.surface))
                .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line))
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
                    Button { ActivityLog.ui("Tapped Open"); openURL(url) } label: { Label("Open", systemImage: "safari") }
                        .buttonStyle(PillButtonStyle(prominent: true))
                }
            }
        case .image:
            if let image {
                Image(uiImage: image).resizable().scaledToFit()
                    .frame(maxWidth: .infinity, maxHeight: 320)
                    .clipShape(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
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
                    Button { ActivityLog.ui("Tapped Preview"); onQuickLook(u) } label: { Label("Preview", systemImage: "eye") }
                        .buttonStyle(PillButtonStyle(prominent: true))
                }
            }
        }
    }

    /// Cover for images and videos: the thumbnail when there is one, otherwise a quiet surface with
    /// the type tile; a play button for videos.
    private func mediaCover(play: Bool) -> some View {
        let s = detail.summary
        let local = detail.fileURL
        return ZStack(alignment: .bottomLeading) {
            LP.surface2
            if thumb == nil {
                KindTile(s.kind, size: 52)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .offset(y: -20)
                    .accessibilityHidden(true)
            }
            if let thumb {
                // Color.clear takes exactly the cover's size; the filled image must not grow the ZStack
                // (it pushed the title below the clipped bottom edge).
                Color.clear
                    .overlay(Image(uiImage: thumb).resizable().scaledToFill())
                    .clipped()
                    .overlay(LinearGradient(colors: [.clear, .black.opacity(0.55)], startPoint: .center, endPoint: .bottom))
                    .accessibilityHidden(true)
            }
            if play {
                Button { if let local { onPlay(local) } } label: {
                    Image(systemName: "play.fill").font(.title3.weight(.semibold)).foregroundStyle(.white)
                        .frame(width: 52, height: 52)
                        .background(Circle().fill(.black.opacity(local == nil ? 0.25 : 0.45)))
                        .overlay(Circle().strokeBorder(.white.opacity(0.35), lineWidth: 1))
                }
                .disabled(local == nil)
                .accessibilityLabel(local == nil ? Text("Download to play") : Text("Play"))
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .padding(16)
            }
            VStack(alignment: .leading, spacing: 2) {
                Text((s.title as NSString).deletingPathExtension).font(.lpDisplay(.title3, weight: .semibold))
                    .foregroundStyle(thumb == nil ? LP.ink : .white)
                    .lineLimit(2)
                Text([detail.info, Fmt.bytes(s.byteSize)].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · "))
                    .font(.subheadline).foregroundStyle(thumb == nil ? LP.muted : .white.opacity(0.9))
            }
            .padding(16)
        }
        .frame(height: 210)
        .clipShape(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
        .accessibilityElement(children: .contain)
    }
}
