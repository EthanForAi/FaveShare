import UIKit
import UniformTypeIdentifiers
import LocalPocketKit

/// Items another of my devices sent here ("Send to …", docs/protocol-send.md §8), while the app
/// is open: the clipboard rule on `UIPasteboard`, marked as FaveShare's own write so the next
/// "check the clipboard on open" doesn't record them again as a new History clip, and kept on this
/// iPhone so Universal Clipboard doesn't hand them back to the device that sent them.
@MainActor
enum SentItemsClipboard {
    /// Puts `clips` (oldest first) on `pb` by the §8 rule. Returns whether something was written.
    @discardableResult
    static func apply(_ clips: [HistoryClip], core: any LocalPocketCore, to pb: UIPasteboard = .general,
                      defaults: UserDefaults = .standard) async -> Bool {
        var wrote = false
        switch SentClipboardPlan.make(clips) {
        case .text(let t, let link):
            wrote = writeText(t, link: link, to: pb)
        case .picture(let id):
            if let c = clips.first(where: { $0.id == id }), let url = await file(id, core) {
                wrote = PasteboardFile.write(url, kind: .image, filename: c.text, mime: c.mime, to: pb, localOnly: true)
            }
        case .files(let ids):
            var urls: [(URL, HistoryClip)] = []
            for id in ids {
                if let c = clips.first(where: { $0.id == id }), let url = await file(id, core) { urls.append((url, c)) }
            }
            if urls.count == 1 {
                wrote = PasteboardFile.write(urls[0].0, kind: urls[0].1.kind, filename: urls[0].1.text, mime: urls[0].1.mime, to: pb, localOnly: true)
            } else if !urls.isEmpty {
                let providers = urls.compactMap { url, c in
                    NSItemProvider(contentsOf: (try? ShareService.namedCopy(of: url, filename: c.text)) ?? url)
                }
                if !providers.isEmpty {
                    pb.setItemProviders(providers, localOnly: true, expirationDate: nil)
                    wrote = true
                }
            }
        case .nothing:
            break
        }
        if wrote { ClipboardReader.markOwnWrite(pb, defaults: defaults) }
        return wrote
    }

    /// A text, or a link as a URL (with its text too, for apps that paste only strings). Stays on
    /// this iPhone, like the files (`PasteboardFile`).
    static func writeText(_ t: String, link: Bool, to pb: UIPasteboard) -> Bool {
        var item: [String: Any] = [UTType.utf8PlainText.identifier: t]
        if link, let u = URL(string: t) { item[UTType.url.identifier] = u }
        pb.setItems([item], options: [.localOnly: true])
        return true
    }

    private static func file(_ id: String, _ core: any LocalPocketCore) async -> URL? {
        if case .file(let url)? = try? await core.clipContent(id: id) { return url }
        return nil
    }
}

/// What I just copied on one of my computers, put on this phone's clipboard when FaveShare opens.
/// The core picks the clip (newest, from my computer, not applied yet, newer than anything copied
/// or sent here); this only writes it, the same way "Send to …" does, as FaveShare's own write that
/// stays on this iPhone.
@MainActor
enum DesktopClipClipboard {
    /// Writes a `.text` or `.ready` clip to `pb`. Returns whether something was written.
    @discardableResult
    static func write(_ d: DesktopClip, to pb: UIPasteboard = .general, defaults: UserDefaults = .standard) -> Bool {
        var wrote = false
        switch d.action {
        case .text:
            wrote = SentItemsClipboard.writeText(d.clip.text, link: d.clip.kind == .link, to: pb)
        case .ready(let url):
            wrote = PasteboardFile.write(url, kind: d.clip.kind, filename: d.clip.text, mime: d.clip.mime, to: pb, localOnly: true)
        case .downloading, .tooBig:
            break
        }
        if wrote { ClipboardReader.markOwnWrite(pb, defaults: defaults) }
        return wrote
    }
}
