import UIKit
import UniformTypeIdentifiers
import LocalPocketKit

/// Something the user pasted with the Paste button, or that was read on app open.
enum PastedContent: Equatable {
    case text(String)
    case link(URL)
    /// A file copied into our temporary folder (image or document from the pasteboard).
    case file(URL)

    var asClip: NewClip {
        switch self {
        case .text(let s): return NewClip(content: TextClassifier.looksLikeCode(s) ? .code(s) : .text(s), sourceApp: nil)
        case .link(let u): return NewClip(content: .link(u.absoluteString), sourceApp: nil)
        case .file(let u):
            if let type = UTType(filenameExtension: u.pathExtension), type.conforms(to: .image),
               let data = try? Data(contentsOf: u, options: .mappedIfSafe) {
                return NewClip(content: .imageData(data, mime: type.preferredMIMEType ?? "image/png"), sourceApp: nil)
            }
            return NewClip(content: .file(url: u, bookmark: nil, nameOnly: false), sourceApp: nil)
        }
    }

    /// Classifies a pasted string as a link or plain text.
    static func from(string s: String) -> PastedContent? {
        let t = s.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !t.isEmpty else { return nil }
        if let u = TextClassifier.link(from: t) { return .link(u) }
        return .text(s)
    }

    /// Loads the first usable item from `PasteButton` providers: file/image, then URL, then text.
    static func load(from providers: [NSItemProvider]) async -> PastedContent? {
        for p in providers {
            if p.hasItemConformingToTypeIdentifier(UTType.image.identifier) || p.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) {
                let type = p.hasItemConformingToTypeIdentifier(UTType.image.identifier) ? UTType.image : UTType.data
                if let url = await copyFile(p, type: type) { return .file(url) }
            }
            if p.canLoadObject(ofClass: URL.self), let u = await loadURL(p), !u.isFileURL { return .link(u) }
            if p.canLoadObject(ofClass: String.self), let s = await loadString(p) { return from(string: s) }
        }
        return nil
    }

    private static func loadURL(_ p: NSItemProvider) async -> URL? {
        await withCheckedContinuation { c in _ = p.loadObject(ofClass: URL.self) { u, _ in c.resume(returning: u) } }
    }

    private static func loadString(_ p: NSItemProvider) async -> String? {
        await withCheckedContinuation { c in _ = p.loadObject(ofClass: String.self) { s, _ in c.resume(returning: s) } }
    }

    /// Streams the provider's file into a temporary folder (no whole-file load).
    static func copyFile(_ p: NSItemProvider, type: UTType) async -> URL? {
        let suggested = p.suggestedName
        return await withCheckedContinuation { c in
            _ = p.loadFileRepresentation(forTypeIdentifier: type.identifier) { url, _ in
                guard let url else { c.resume(returning: nil); return }
                let dir = FileManager.default.temporaryDirectory.appendingPathComponent("paste-\(UUID().uuidString)", isDirectory: true)
                let dest = dir.appendingPathComponent(suggested.map { $0 + "." + url.pathExtension } ?? url.lastPathComponent)
                do {
                    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
                    try FileManager.default.copyItem(at: url, to: dest)
                    c.resume(returning: dest)
                } catch { c.resume(returning: nil) }
            }
        }
    }
}

/// Reads the general pasteboard once when the app opens (PRD §3.2).
///
/// iOS shows "Allow Paste" when an app reads the pasteboard without a user action. To keep that to
/// the minimum this checks, without prompting, that the pasteboard changed since the last read and
/// that it holds text, a URL or an image.
@MainActor
enum ClipboardReader {
    private static let lastChangeKey = "LPLastPasteboardChangeCount"

    static func readIfChanged(_ pb: UIPasteboard = .general, defaults: UserDefaults = .standard) -> NewClip? {
        let count = pb.changeCount
        guard defaults.object(forKey: lastChangeKey) == nil || defaults.integer(forKey: lastChangeKey) != count else { return nil }
        defaults.set(count, forKey: lastChangeKey)
        guard pb.hasStrings || pb.hasURLs || pb.hasImages else { return nil }   // no prompt for these checks
        if pb.hasURLs, let u = pb.url, !u.isFileURL { return NewClip(content: .link(u.absoluteString), sourceApp: nil) }
        if pb.hasStrings, let s = pb.string, let c = PastedContent.from(string: s) { return c.asClip }
        if pb.hasImages, let img = pb.image, let data = img.pngData() {
            return NewClip(content: .imageData(data, mime: "image/png"), sourceApp: nil)
        }
        return nil
    }

    /// Remember the current change count (after we wrote to the pasteboard ourselves).
    static func markOwnWrite(_ pb: UIPasteboard = .general, defaults: UserDefaults = .standard) {
        defaults.set(pb.changeCount, forKey: lastChangeKey)
    }
}
