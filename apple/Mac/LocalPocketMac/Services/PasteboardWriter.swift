import AppKit
import UniformTypeIdentifiers
import LocalPocketKit

/// Writes favorites to the pasteboard and marks every write so History ignores it (no copy loops).
@MainActor
enum PasteboardWriter {
    /// `changeCount` right after our last write, per pasteboard name.
    private static var lastOwnChange: [NSPasteboard.Name: Int] = [:]

    /// `changeCount` right after our last write of a batch of received files, per pasteboard name.
    private static var lastOwnBatchChange: [NSPasteboard.Name: Int] = [:]

    /// When the user last copied something through FaveShare (Copy, ⌘C), per pasteboard name
    /// (Unix ms). Writes FaveShare makes by itself (items sent here, a copy from my phone) don't
    /// count. Such a copy is a change made here, like one in another app: an older copy from my
    /// phone must not replace it (`ClipboardMonitor.localChangeMs`).
    private static var lastUserWrite: [NSPasteboard.Name: Int64] = [:]

    /// Unix ms of the user's last copy through FaveShare on `pb`, 0 if none.
    static func lastUserWriteMs(_ pb: NSPasteboard) -> Int64 { lastUserWrite[pb.name] ?? 0 }

    /// True when the pasteboard still holds what FaveShare wrote last.
    static func holdsOwnWrite(_ pb: NSPasteboard) -> Bool { lastOwnChange[pb.name] == pb.changeCount }
    /// True when the pasteboard still holds a batch FaveShare wrote last (`write(…, batch: true)`):
    /// the app reports that count to the core itself (docs/batch-clipboard.md).
    static func holdsOwnBatchWrite(_ pb: NSPasteboard) -> Bool { lastOwnBatchChange[pb.name] == pb.changeCount }

    /// What to put on the pasteboard.
    enum Content: Equatable {
        case text(String)
        case link(String)
        case file(URL, kind: FavoriteKind)
    }

    static func content(for detail: FavoriteDetail) -> Content? {
        let kind = detail.summary.kind
        if kind.isTextual {
            let body = detail.body ?? detail.summary.title
            return kind == .link ? .link(body) : .text(body)
        }
        if let url = detail.fileURL { return .file(url, kind: kind) }
        return nil
    }

    /// Replaces the pasteboard contents. Returns false if nothing could be written.
    /// `imageData: false` writes pictures as files only (a batch of files sent here: apps that
    /// prefer image data would take the first picture and drop the rest, and 20 photos with
    /// their TIFF copies would sit in memory; docs/batch-clipboard.md §3).
    /// `batch: true` for a batch of received files from the core (`filesForClipboard`), whose
    /// change count the caller reports with `clipboardWritten`; every other write is a change
    /// that ends the batch. `user: false` for writes FaveShare makes by itself (items sent here,
    /// a copy from my phone); every other write is the user's copy (`lastUserWriteMs`).
    @discardableResult
    static func write(_ contents: [Content], to pb: NSPasteboard = .general, imageData: Bool = true, batch: Bool = false, user: Bool = true) -> Bool {
        guard !contents.isEmpty else { return false }
        pb.clearContents()
        var items: [NSPasteboardItem] = []
        for c in contents {
            let item = NSPasteboardItem()
            switch c {
            case .text(let s):
                item.setString(s, forType: .string)
            case .link(let s):
                item.setString(s, forType: .string)
                if let url = URL(string: s) { item.setString(url.absoluteString, forType: .URL) }
            case .file(let url, let kind):
                // File URL for Finder, Mail, Slack, WeChat… plus the picture itself for apps that only take images.
                item.setString(url.absoluteString, forType: .fileURL)
                if kind == .image, imageData, let data = try? Data(contentsOf: url, options: .mappedIfSafe),
                   let type = UTType(filenameExtension: url.pathExtension), type.conforms(to: .image) {
                    item.setData(data, forType: NSPasteboard.PasteboardType(type.identifier))
                    if type != .png, type != .tiff, let tiff = NSImage(data: data)?.tiffRepresentation {
                        item.setData(tiff, forType: .tiff)
                    }
                }
            }
            item.setData(Data(), forType: ClipboardReader.ownWriteType)
            items.append(item)
        }
        let ok = pb.writeObjects(items)
        lastOwnChange[pb.name] = pb.changeCount
        if user, ok { lastUserWrite[pb.name] = Int64((Date().timeIntervalSince1970 * 1000).rounded()) }
        lastOwnBatchChange[pb.name] = batch ? pb.changeCount : nil
        return ok
    }
}
