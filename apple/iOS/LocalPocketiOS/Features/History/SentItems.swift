import UIKit
import UniformTypeIdentifiers
import LocalPocketKit

/// Items another of my devices sent here ("Send to …", docs/protocol-send.md §8), while the app
/// is open: the clipboard rule on `UIPasteboard`, marked as FaveShare's own write so the next
/// "check the clipboard on open" doesn't record them again as a new History clip.
@MainActor
enum SentItemsClipboard {
    /// Puts `clips` (oldest first) on `pb` by the §8 rule. Returns whether something was written.
    @discardableResult
    static func apply(_ clips: [HistoryClip], core: any LocalPocketCore, to pb: UIPasteboard = .general,
                      defaults: UserDefaults = .standard) async -> Bool {
        var wrote = false
        switch SentClipboardPlan.make(clips) {
        case .text(let t, let link):
            if link, let u = URL(string: t) { pb.url = u; pb.string = t } else { pb.string = t }
            wrote = true
        case .picture(let id):
            if let c = clips.first(where: { $0.id == id }), let url = await file(id, core) {
                wrote = PasteboardFile.write(url, kind: .image, filename: c.text, mime: c.mime, to: pb)
            }
        case .files(let ids):
            var urls: [(URL, HistoryClip)] = []
            for id in ids {
                if let c = clips.first(where: { $0.id == id }), let url = await file(id, core) { urls.append((url, c)) }
            }
            if urls.count == 1 {
                wrote = PasteboardFile.write(urls[0].0, kind: urls[0].1.kind, filename: urls[0].1.text, mime: urls[0].1.mime, to: pb)
            } else if !urls.isEmpty {
                let providers = urls.compactMap { url, c in
                    NSItemProvider(contentsOf: (try? ShareService.namedCopy(of: url, filename: c.text)) ?? url)
                }
                if !providers.isEmpty {
                    pb.setItemProviders(providers, localOnly: false, expirationDate: nil)
                    wrote = true
                }
            }
        case .nothing:
            break
        }
        if wrote { ClipboardReader.markOwnWrite(pb, defaults: defaults) }
        return wrote
    }

    private static func file(_ id: String, _ core: any LocalPocketCore) async -> URL? {
        if case .file(let url)? = try? await core.clipContent(id: id) { return url }
        return nil
    }
}
