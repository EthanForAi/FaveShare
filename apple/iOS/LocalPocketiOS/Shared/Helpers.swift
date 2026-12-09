import SwiftUI
import UIKit
import ImageIO
import UniformTypeIdentifiers
import LocalPocketKit
import LocalPocketUI

/// Downsampled image loading with ImageIO, so a 48 MP photo never decodes at full size.
enum ImageLoader {
    static func thumbnail(_ url: URL?, maxPixel: CGFloat) async -> UIImage? {
        guard let url else { return nil }
        return await Task.detached(priority: .utility) {
            guard let src = CGImageSourceCreateWithURL(url as CFURL, nil) else { return nil }
            let opts: [CFString: Any] = [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceShouldCacheImmediately: true,
                kCGImageSourceThumbnailMaxPixelSize: max(32, maxPixel),
            ]
            guard let cg = CGImageSourceCreateThumbnailAtIndex(src, 0, opts as CFDictionary) else { return nil }
            return UIImage(cgImage: cg)
        }.value
    }
}

extension ImageLoader {
    /// A core thumbnail: a small JPEG stored by hash **without a file extension**, so it is read by
    /// content (`UIImage(contentsOfFile:)` sniffs the format) rather than by type-from-extension.
    static func coreThumbnail(_ url: URL?, maxPixel: CGFloat) async -> UIImage? {
        guard let url else { return nil }
        return await Task.detached(priority: .utility) {
            guard let img = UIImage(contentsOfFile: url.path) else { return nil }
            let target = CGSize(width: maxPixel, height: maxPixel)
            if img.size.width <= target.width && img.size.height <= target.height { return img }
            return await img.byPreparingThumbnail(ofSize: aspectFill(img.size, in: target)) ?? img
        }.value
    }

    /// Smallest size with the same aspect that covers `box` (rows crop the thumbnail to a square).
    private static func aspectFill(_ s: CGSize, in box: CGSize) -> CGSize {
        let k = min(1, max(box.width / max(1, s.width), box.height / max(1, s.height)))
        return CGSize(width: (s.width * k).rounded(), height: (s.height * k).rounded())
    }
}

enum Fmt {
    static func bytes(_ n: Int64?) -> String {
        guard let n else { return "" }
        return ByteCountFormatter.string(fromByteCount: n, countStyle: .file)
    }

    static func relative(_ d: Date) -> String {
        if abs(d.timeIntervalSinceNow) < 60 { return String(localized: "Just now") }
        let f = RelativeDateTimeFormatter()
        f.unitsStyle = .short
        return f.localizedString(for: d, relativeTo: Date())
    }

    /// Localized member line (Devices) from `DeviceInfo.statusCode`; the core's English text only
    /// when no code is known.
    static func memberLine(_ m: DeviceInfo) -> String {
        switch m.statusCode {
        case .upToDate?: return m.online ? String(localized: "Nearby · up to date") : String(localized: "Up to date")
        case .sending?:
            return m.pendingChanges > 0 ? String(localized: "Nearby · sending \(m.pendingChanges) changes") : String(localized: "Nearby · sending…")
        case .waitingForNetwork?: return String(localized: "Off Wi-Fi · catches up when it is back")
        case .paused?: return String(localized: "Sync paused")
        case .offline?: return String(localized: "Not nearby · catches up when it is back")
        case .updateRequired?: return String(localized: "Needs a FaveShare update")
        case .receiving?: return String(localized: "Receiving…")
        case .connected?: return String(localized: "Nearby")
        case .thisDevice?, nil: return m.status
        }
    }

    static func day(_ d: Date) -> String {
        if Calendar.current.isDateInToday(d) { return String(localized: "Today") + " " + d.formatted(date: .omitted, time: .shortened) }
        return d.formatted(date: .abbreviated, time: .omitted)
    }
}

/// Classifies pasted or shared text.
enum TextClassifier {
    /// http(s) URL with a host, or a bare domain like "northwind.example/pricing" (normalised to https).
    static func link(from raw: String) -> URL? {
        let s = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !s.isEmpty, !s.contains(" "), !s.contains("\n") else { return nil }
        if let u = URL(string: s), let scheme = u.scheme?.lowercased(), ["http", "https"].contains(scheme), u.host?.isEmpty == false { return u }
        if s.range(of: #"^([A-Za-z0-9-]+\.)+[A-Za-z]{2,}(/\S*)?$"#, options: .regularExpression) != nil,
           let u = URL(string: "https://" + s), u.host?.contains(".") == true { return u }
        return nil
    }

    /// Short snippets that look like shell commands or code.
    static func looksLikeCode(_ s: String) -> Bool {
        let markers = ["&&", "$ ", "npm ", "git ", "func ", "=>", "();", "{ ", "</"]
        return s.count < 400 && markers.contains { s.contains($0) }
    }
}

/// The group password the core still needs internally. Nobody types or sees it: devices join
/// only through invitations and "Ask to join".
enum GroupSecret {
    /// 32 random characters (about 190 bits).
    static func random() -> String {
        let chars = Array("abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789")
        var rng = SystemRandomNumberGenerator()
        return String((0..<32).map { _ in chars.randomElement(using: &rng)! })
    }
}

/// Presents the system share sheet from the top-most view controller.
@MainActor
enum ShareService {
    static func present(_ items: [Any]) {
        guard let top = topViewController() else { return }
        removeOldOutgoing()
        let vc = UIActivityViewController(activityItems: items.map { outgoing($0) }, applicationActivities: nil)
        vc.popoverPresentationController?.sourceView = top.view
        vc.popoverPresentationController?.sourceRect = CGRect(x: top.view.bounds.midX, y: top.view.bounds.maxY - 80, width: 1, height: 1)
        top.present(vc, animated: true)
    }

    static func topViewController() -> UIViewController? {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
            .first { $0.activationState == .foregroundActive } ?? UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        var top = scene?.windows.first { $0.isKeyWindow }?.rootViewController ?? scene?.windows.first?.rootViewController
        while let next = top?.presentedViewController { top = next }
        return top
    }

    /// Files handed to the share sheet, one folder each. Not the folder `namedCopy` uses: those
    /// can still be on the clipboard.
    nonisolated static var outgoingRoot: URL {
        FileManager.default.temporaryDirectory.appendingPathComponent("share-out", isDirectory: true)
    }

    /// What the share sheet gets for `item`: a file becomes a file of its own in this app's
    /// temporary folder, under the same name; anything else (text, web links) is unchanged.
    ///
    /// The receiving app's extension is handed this very path, not a copy. FaveShare's named files
    /// are hard links to assets in the App Group, and the system can resolve a file with two names
    /// to the other one (the asset: a hash, no extension), which the extension may not read.
    /// `copyItem` clones on APFS, so a large video takes no time or extra space.
    nonisolated static func outgoing(_ item: Any, root: URL = outgoingRoot) -> Any {
        guard let url = item as? URL, url.isFileURL else { return item }
        let fm = FileManager.default
        let dir = root.appendingPathComponent(UUID().uuidString, isDirectory: true)
        let dest = dir.appendingPathComponent(url.lastPathComponent)
        do {
            try fm.createDirectory(at: dir, withIntermediateDirectories: true)
            try fm.copyItem(at: url, to: dest)
            return dest
        } catch {
            try? fm.removeItem(at: dir)
            ActivityLog.info("share", "Couldn't copy a file for the share sheet; sharing the original")
            return url
        }
    }

    /// Removes shared files older than `age`, so they don't outlive an expired clip for long. An
    /// hour leaves the receiving app time to finish reading.
    nonisolated static func removeOldOutgoing(olderThan age: TimeInterval = 3600, root: URL = outgoingRoot, now: Date = Date()) {
        let fm = FileManager.default
        for dir in (try? fm.contentsOfDirectory(at: root, includingPropertiesForKeys: [.creationDateKey])) ?? [] {
            let made = (try? dir.resourceValues(forKeys: [.creationDateKey]).creationDate) ?? .distantPast
            if now.timeIntervalSince(made) > age { try? fm.removeItem(at: dir) }
        }
    }

    /// A copy of the asset named with its original file name, so the receiving app shows the right
    /// name (asset store files are named by hash). Hard link when possible, otherwise a copy.
    nonisolated static func namedCopy(of url: URL, filename: String?) throws -> URL {
        guard let filename, !filename.isEmpty, filename != url.lastPathComponent else { return url }
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("share-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let safe = filename.replacingOccurrences(of: "/", with: "-")
        let dest = dir.appendingPathComponent(safe)
        do { try FileManager.default.linkItem(at: url, to: dest) } catch { try FileManager.default.copyItem(at: url, to: dest) }
        return dest
    }
}

/// Puts a saved file on the clipboard so other apps paste the thing itself. Videos and images go on
/// as their bytes under their real type (what Photos does), because chat apps such as WeChat read a
/// file-URL item as text and paste a sandbox path. Other files keep an item provider, which Files
/// and Mail can take.
///
/// `localOnly: true` for what FaveShare puts on the clipboard by itself (a copy from my computer,
/// items sent here): it stays on this iPhone. Universal Clipboard would hand it back to the Mac it
/// came from, where it replaced the original copy and was recorded a second time, as a nameless
/// "Image". What the user copies with Copy still reaches their other devices.
@MainActor
enum PasteboardFile {
    @discardableResult
    static func write(_ url: URL, kind: FavoriteKind, filename: String? = nil, mime: String? = nil,
                      to pb: UIPasteboard = .general, localOnly: Bool = false) -> Bool {
        if kind == .video || kind == .image,
           let data = try? Data(contentsOf: url, options: .mappedIfSafe), !data.isEmpty {
            let type = contentType(url: url, filename: filename, mime: mime, kind: kind, data: data)
            var item: [String: Any] = [type.identifier: data]
            if kind == .image, type != .png, type != .jpeg, let img = UIImage(data: data), let jpeg = img.jpegData(compressionQuality: 0.92) {
                item[UTType.jpeg.identifier] = jpeg   // HEIC and others: add a form every app reads
            }
            if kind == .video, type == .mpeg4Movie || type == .quickTimeMovie {
                // Offer both forms. Photos copies iPhone videos as QuickTime; WeCom takes only that and
                // pastes anything else as a file path, while others look for MP4. Both are the same
                // ISO media container, so the bytes read fine either way.
                item[UTType.quickTimeMovie.identifier] = data
                item[UTType.mpeg4Movie.identifier] = data
            }
            pb.setItems([item], options: localOnly ? [.localOnly: true] : [:])
            return true
        }
        guard FileManager.default.fileExists(atPath: url.path) else { return false }
        let named = (try? ShareService.namedCopy(of: url, filename: filename)) ?? url
        guard let provider = NSItemProvider(contentsOf: named) else { return false }
        pb.setItemProviders([provider], localOnly: localOnly, expirationDate: nil)
        return true
    }

    /// Asset files are stored under a hash name, so the type comes from the original name or MIME type
    /// first, then from the bytes.
    static func contentType(url: URL, filename: String?, mime: String?, kind: FavoriteKind, data: Data) -> UTType {
        for ext in [filename.map { ($0 as NSString).pathExtension }, url.pathExtension] {
            if let ext, !ext.isEmpty, let t = UTType(filenameExtension: ext), t.conforms(to: kind == .video ? .movie : .image) { return t }
        }
        if let mime, let t = UTType(mimeType: mime), t.conforms(to: kind == .video ? .movie : .image) { return t }
        if kind == .video {
            // ISO media: bytes 4..<8 are "ftyp", then the brand; "qt  " is QuickTime.
            if data.count >= 12, data[data.startIndex + 4 ..< data.startIndex + 8] == Data("ftyp".utf8) {
                return data[data.startIndex + 8 ..< data.startIndex + 12] == Data("qt  ".utf8) ? .quickTimeMovie : .mpeg4Movie
            }
            return .mpeg4Movie
        }
        if let src = CGImageSourceCreateWithData(data as CFData, nil), let id = CGImageSourceGetType(src) as String?, let t = UTType(id) { return t }
        return .png
    }
}

/// Opens the app's page in the Settings app (Local Network, language).
@MainActor
func openAppSettings() {
    if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
}

// MARK: Keyboard

extension UIApplication {
    /// Closes the keyboard, whichever field has it.
    @MainActor func hideKeyboard() {
        sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
    }
}

/// Every screen you type on can close the keyboard: a Done button above it, scrolling, or a
/// tap on empty space (on small iPhones the keyboard otherwise covers the buttons).
struct KeyboardDismissal: ViewModifier {
    func body(content: Content) -> some View {
        content
            .scrollDismissesKeyboard(.interactively)
            .toolbar {
                ToolbarItemGroup(placement: .keyboard) {
                    Spacer()
                    Button("Done") { UIApplication.shared.hideKeyboard() }
                        .fontWeight(.semibold)
                        .accessibilityIdentifier("keyboard.done")
                }
            }
    }
}

extension View {
    /// Done button above the keyboard, and scrolling closes it. Apply once per screen.
    func keyboardDismissal() -> some View { modifier(KeyboardDismissal()) }

    /// A tap on empty space behind this view closes the keyboard (fields and buttons still work).
    func tapToHideKeyboard() -> some View {
        background(Color.clear.contentShape(Rectangle()).onTapGesture { UIApplication.shared.hideKeyboard() })
    }
}

extension View {
    /// Logs "Showed <name>" in the activity log when this screen or sheet appears.
    func logScreen(_ name: String) -> some View {
        onAppear { ActivityLog.screen(name) }
    }
}
