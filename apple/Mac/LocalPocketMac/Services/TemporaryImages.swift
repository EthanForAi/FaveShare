import AppKit
import ImageIO
import UniformTypeIdentifiers

/// Decides whether a copied **image file** should be kept as a temporary copy in History instead of
/// a 0-byte reference.
///
/// Chat apps (WeChat, ChatGPT, Slack, OpenIM…) put a file URL on the pasteboard that points into their own
/// temporary, cache, container or Application Support folders. Those files vanish when the app cleans up, so a reference
/// breaks and the user can't see or star the picture later. Images from such places are recorded
/// as image data (`NewClip.Content.imageData`); the core stores them in `history-cache/` under the
/// existing 500 MB / 7-day rules. Images in the user's own folders (Desktop, Documents, Downloads,
/// Pictures, iCloud Drive, external volumes) stay references (0 bytes copied).
///
/// Everything here is pure path logic plus one bounded file read, so it runs off the main thread.
enum TemporaryImages {
    /// Single images larger than this keep the reference (they would crowd out the 500 MB cache,
    /// and a 50 MB+ picture is rarely a chat thumbnail). Raw pasteboard images use the same cap.
    static let maxCachedBytes: Int64 = 50 * 1024 * 1024

    /// Image types the core's cache knows how to name (`ext_for_mime`). Others are re-encoded as PNG.
    static let cacheableMIMEs: Set<String> = ["image/png", "image/jpeg", "image/gif", "image/heic", "image/webp", "image/tiff", "image/bmp"]

    enum Decision: Equatable {
        /// Record these bytes as image data (temporary copy).
        case cache(Data, mime: String)
        /// Keep the existing file behaviour (bookmark reference, or name only in the App Store build).
        case keepReference
    }

    // MARK: Where a file lives

    /// `/var/…` and `/tmp/…` spelled the way the kernel reports them (`/private/…`), without touching
    /// the file system (stat-ing inside another app's container can raise a privacy prompt).
    static func normalizedPath(_ url: URL) -> String {
        var p = url.standardizedFileURL.path
        for short in ["/var/", "/tmp/"] where p.hasPrefix(short) { p = "/private" + p }
        if p == "/tmp" || p == "/var" { p = "/private" + p }
        return p
    }

    private static let temporaryRoot: String = {
        var t = normalizedPath(URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true))
        if !t.hasSuffix("/") { t += "/" }
        return t
    }()

    /// True for temporary, cache and app-private places: `NSTemporaryDirectory()`, `/private/var/folders/`,
    /// `/tmp`, any `…/Library/Caches/…`, any `…/Library/Application Support/…` (where non-sandboxed
    /// and Electron chat apps such as OpenIM keep received pictures), and any file inside another
    /// app's sandbox container (`…/Library/Containers/<app>/…`) or group container
    /// (`…/Library/Group Containers/…`).
    static func isTemporary(_ url: URL) -> Bool {
        guard url.isFileURL else { return false }
        let p = normalizedPath(url)
        if p.hasPrefix(temporaryRoot) || p.hasPrefix("/private/var/folders/") || p.hasPrefix("/private/tmp/") { return true }
        if p.contains("/Library/Caches/") { return true }
        if p.contains("/Library/Application Support/") { return true }
        if p.contains("/Library/Group Containers/") { return true }
        if let range = p.range(of: "/Library/Containers/") {
            // Our own container (App Store build) is not "another app's" storage.
            let rest = p[range.upperBound...]
            let owner = rest.split(separator: "/").first.map(String.init) ?? ""
            return owner != Bundle.main.bundleIdentifier
        }
        return false
    }

    /// Inside another app's sandbox container or group container (privacy-protected on macOS 14+).
    static func isOtherAppContainer(_ url: URL) -> Bool {
        let p = normalizedPath(url)
        return p.contains("/Library/Containers/") || p.contains("/Library/Group Containers/")
    }

    /// The file name says it is an image (the bytes are checked again before caching).
    static func looksLikeImage(_ url: URL) -> Bool {
        guard let type = UTType(filenameExtension: url.pathExtension.lowercased()) else { return false }
        return type.conforms(to: .image)
    }

    /// An image file in a temporary place: a candidate for a temporary copy.
    static func isTemporaryImage(_ url: URL) -> Bool { looksLikeImage(url) && isTemporary(url) }

    // MARK: Decision

    /// What to record for a copied file.
    ///
    /// - `pasteboardImage`: image data the pasteboard carried next to the URL (only passed for a
    ///   single-file copy). It is used when the file can't be read (sandbox) and, for files inside
    ///   another app's container, in preference to reading that app's private folder.
    static func decide(for url: URL, pasteboardImage: (data: Data, mime: String)?) -> Decision {
        guard isTemporaryImage(url) else { return .keepReference }
        // Read the file itself first: the image a pasteboard carries next to a file URL is often
        // just the file's icon (Finder and browsers add one), which once showed up as the picture.
        switch readFile(url) {
        case .ok(let data):
            if let img = normalized(data) { return .cache(img.data, mime: img.mime) }
            return .keepReference
        case .tooBig:
            return .keepReference
        case .unreadable:
            if let p = pasteboardImage, Int64(p.data.count) <= maxCachedBytes, !looksLikeFileIcon(p.data),
               let img = normalized(p.data) {
                return .cache(img.data, mime: img.mime)
            }
            return .keepReference
        }
    }

    private enum Read { case ok(Data), tooBig, unreadable }

    private static func readFile(_ url: URL) -> Read {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        guard let values = try? url.resourceValues(forKeys: [.fileSizeKey, .isRegularFileKey]),
              values.isRegularFile == true else { return .unreadable }
        if Int64(values.fileSize ?? 0) > maxCachedBytes { return .tooBig }
        guard let data = try? Data(contentsOf: url), !data.isEmpty else { return .unreadable }
        if Int64(data.count) > maxCachedBytes { return .tooBig }
        return .ok(data)
    }

    /// File icons are square at a standard icon size (16…1024 px); real pictures rarely are.
    static func looksLikeFileIcon(_ data: Data) -> Bool {
        guard let src = CGImageSourceCreateWithData(data as CFData, nil), CGImageSourceGetCount(src) > 0,
              let props = CGImageSourceCopyPropertiesAtIndex(src, 0, nil) as? [CFString: Any],
              let w = props[kCGImagePropertyPixelWidth] as? Int, let h = props[kCGImagePropertyPixelHeight] as? Int else { return false }
        if CGImageSourceGetCount(src) > 1 { return true }   // multi-size TIFF icon
        return w == h && [16, 32, 64, 128, 256, 512, 1024].contains(w)
    }

    /// Checks the bytes really are an image and returns them with their MIME type. Types the core
    /// can't name are re-encoded as PNG. Nil when the bytes are not a decodable image.
    static func normalized(_ data: Data) -> (data: Data, mime: String)? {
        guard let src = CGImageSourceCreateWithData(data as CFData, nil), CGImageSourceGetCount(src) > 0,
              let uti = CGImageSourceGetType(src) as String? else { return nil }
        if let mime = UTType(uti)?.preferredMIMEType, cacheableMIMEs.contains(mime) { return (data, mime) }
        guard let cg = CGImageSourceCreateImageAtIndex(src, 0, nil) else { return nil }
        let out = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(out, UTType.png.identifier as CFString, 1, nil) else { return nil }
        CGImageDestinationAddImage(dest, cg, nil)
        guard CGImageDestinationFinalize(dest) else { return nil }
        return (out as Data, "image/png")
    }

    // MARK: Source app

    /// Bundle ids Finder or FaveShare might be "blamed" for when the real source is another app.
    static func shouldAttributeToOwner(frontmostBundleId: String?) -> Bool {
        guard let id = frontmostBundleId else { return true }
        return id == "com.apple.finder" || id == Bundle.main.bundleIdentifier
    }

    /// Bundle ids that a path names: the container folder (`Containers/<id>`), the group container
    /// without its team prefix (`Group Containers/<TEAMID>.<id>`, `group.<id>`), and reverse-DNS
    /// folder names in temp/cache paths. Pure string logic; nothing is read from disk.
    static func candidateBundleIds(in url: URL) -> [String] {
        let comps = normalizedPath(url).split(separator: "/").map(String.init)
        var out: [String] = []
        for (i, c) in comps.enumerated() where i + 1 < comps.count && i > 0 && comps[i - 1] == "Library" {
            if c == "Containers" { out.append(comps[i + 1]) }
            if c == "Group Containers" {
                var g = comps[i + 1]
                if g.hasPrefix("group.") { g.removeFirst("group.".count) }
                if let dot = g.firstIndex(of: "."), g.distance(from: g.startIndex, to: dot) == 10,
                   g[..<dot].allSatisfy({ $0.isUppercase || $0.isNumber }) {
                    g = String(g[g.index(after: dot)...])
                }
                out.append(g)
            }
        }
        for c in comps where looksLikeBundleId(c) && !out.contains(c) { out.append(c) }
        return out
    }

    private static func looksLikeBundleId(_ s: String) -> Bool {
        let parts = s.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count >= 3, s.count <= 155 else { return false }
        return parts.allSatisfy { p in !p.isEmpty && p.allSatisfy { $0.isLetter || $0.isNumber || $0 == "-" || $0 == "_" } }
            && parts[0].allSatisfy(\.isLetter)
    }

    private static let nameCache = NSCache<NSString, NSString>()

    /// The display name of the app whose folder holds `url` ("WeChat", "ChatGPT"), if one is installed.
    static func owningAppName(for url: URL) -> String? {
        for id in candidateBundleIds(in: url) where id != Bundle.main.bundleIdentifier && id != "com.apple.finder" {
            if let hit = nameCache.object(forKey: id as NSString) { return hit.length == 0 ? nil : hit as String }
            var name = ""
            if let appURL = NSWorkspace.shared.urlForApplication(withBundleIdentifier: id) {
                let b = Bundle(url: appURL)
                name = (b?.localizedInfoDictionary?["CFBundleDisplayName"] as? String)
                    ?? (b?.infoDictionary?["CFBundleDisplayName"] as? String)
                    ?? (b?.localizedInfoDictionary?["CFBundleName"] as? String)
                    ?? (b?.infoDictionary?["CFBundleName"] as? String)
                    ?? appURL.deletingPathExtension().lastPathComponent
            }
            nameCache.setObject(name as NSString, forKey: id as NSString)
            if !name.isEmpty { return name }
        }
        return nil
    }
}
