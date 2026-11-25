import Foundation
import CoreGraphics
import ImageIO
import UniformTypeIdentifiers
import QuickLookThumbnailing
import LocalPocketCoreFFI

/// Makes ~512 px JPEG thumbnails for files saved on this device and hands them to the core
/// (`setThumbnail`), which syncs them like any other asset. Only the device that saved a file
/// makes its thumbnail (architecture §14), so this runs for favorites whose origin is this device.
///
/// QuickLook (`QLThumbnailGenerator`, both platforms) is tried first; images fall back to ImageIO.
/// Work runs at utility priority, one favorite at a time; failures are skipped silently (the
/// favorite simply shows its kind icon).
final class ThumbnailService: @unchecked Sendable {
    static let maxPixels: CGFloat = 512

    private let node: LocalPocketNode
    private let workDir: URL
    private let lock = NSLock()
    private var inFlight: Set<String> = []
    private var tasks: [UUID: Task<Void, Never>] = [:]

    init(node: LocalPocketNode, dataDirectory: URL) {
        self.node = node
        self.workDir = dataDirectory.appendingPathComponent("thumb-work", isDirectory: true)
        try? FileManager.default.removeItem(at: workDir)
    }

    /// Generate a thumbnail for one favorite in the background.
    func schedule(favoriteId: String) {
        let claimed = lock.withLock { inFlight.insert(favoriteId).inserted }
        guard claimed else { return }
        track { [self] in
            _ = await generate(favoriteId: favoriteId)
            _ = lock.withLock { inFlight.remove(favoriteId) }
        }
    }

    /// Thumbnails for favorites saved here that lack one (e.g. after an app update).
    func scheduleBackfill(limit: UInt32 = 200) {
        track { [self] in
            guard let jobs = try? await node.thumbnailJobs(limit: limit) else { return }
            for job in jobs {
                let claimed = lock.withLock { inFlight.insert(job.favoriteId).inserted }
                guard claimed else { continue }
                _ = await make(favoriteId: job.favoriteId, path: job.filePath, filename: job.filename, mime: job.mime)
                _ = lock.withLock { inFlight.remove(job.favoriteId) }
            }
        }
    }

    /// Waits until every scheduled thumbnail is done (tests).
    func waitIdle() async {
        while true {
            let pending = lock.withLock { Array(tasks.values) }
            if pending.isEmpty { return }
            for t in pending { await t.value }
        }
    }

    private func track(_ work: @escaping @Sendable () async -> Void) {
        let id = UUID()
        let task = Task.detached(priority: .utility) { [weak self] in
            await work()
            _ = self?.lock.withLock { self?.tasks.removeValue(forKey: id) }
        }
        lock.withLock { tasks[id] = task }
    }

    /// Generates and stores the thumbnail of one favorite. Returns true when one was stored.
    @discardableResult
    func generate(favoriteId: String) async -> Bool {
        guard let d = try? await node.favorite(id: favoriteId) else { return false }
        let s = d.summary
        guard s.originIsThisDevice, !s.hasThumbnail, s.kind != .text, s.kind != .link, s.kind != .code,
              let path = d.filePath else { return false }
        return await make(favoriteId: favoriteId, path: path, filename: s.filename, mime: s.mime)
    }

    private func make(favoriteId: String, path: String, filename: String?, mime: String?) async -> Bool {
        // The asset file has no name; QuickLook needs the extension to pick a generator.
        let fm = FileManager.default
        let dir = workDir.appendingPathComponent(UUID().uuidString, isDirectory: true)
        defer { try? fm.removeItem(at: dir) }
        var name = NamedFiles.sanitize(filename, fallback: "file")
        if (name as NSString).pathExtension.isEmpty, let mime, let ext = UTType(mimeType: mime)?.preferredFilenameExtension {
            name += ".\(ext)"
        }
        let url = dir.appendingPathComponent(name)
        do {
            try fm.createDirectory(at: dir, withIntermediateDirectories: true)
            try fm.linkItem(at: URL(fileURLWithPath: path), to: url)
        } catch {
            return false
        }
        guard let image = await Self.quickLook(url) ?? Self.imageIO(url), let jpeg = Self.jpeg(image) else { return false }
        return (try? await node.setThumbnail(id: favoriteId, jpeg: jpeg)) != nil
    }

    static func quickLook(_ url: URL, timeout: Duration = .seconds(15)) async -> CGImage? {
        let request = QLThumbnailGenerator.Request(fileAt: url, size: CGSize(width: maxPixels, height: maxPixels),
                                                   scale: 1, representationTypes: .thumbnail)
        return await withTaskGroup(of: CGImage?.self) { group in
            group.addTask {
                (try? await QLThumbnailGenerator.shared.generateBestRepresentation(for: request))?.cgImage
            }
            group.addTask {
                try? await Task.sleep(for: timeout)
                QLThumbnailGenerator.shared.cancel(request)
                return nil
            }
            let first = await group.next() ?? nil
            group.cancelAll()
            return first
        }
    }

    static func imageIO(_ url: URL) -> CGImage? {
        guard let src = CGImageSourceCreateWithURL(url as CFURL, nil) else { return nil }
        let opts: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: Int(maxPixels),
        ]
        return CGImageSourceCreateThumbnailAtIndex(src, 0, opts as CFDictionary)
    }

    static func jpeg(_ image: CGImage, quality: Double = 0.8) -> Data? {
        // Scale down if a generator returned something larger than asked.
        var img = image
        let longest = CGFloat(max(image.width, image.height))
        if longest > maxPixels, let scaled = scale(image, by: maxPixels / longest) { img = scaled }
        let data = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(data, UTType.jpeg.identifier as CFString, 1, nil) else { return nil }
        CGImageDestinationAddImage(dest, img, [kCGImageDestinationLossyCompressionQuality: quality] as CFDictionary)
        return CGImageDestinationFinalize(dest) ? data as Data : nil
    }

    private static func scale(_ image: CGImage, by f: CGFloat) -> CGImage? {
        let w = max(1, Int(CGFloat(image.width) * f)), h = max(1, Int(CGFloat(image.height) * f))
        guard let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: 0,
                                  space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue) else { return nil }
        ctx.interpolationQuality = .high
        ctx.draw(image, in: CGRect(x: 0, y: 0, width: w, height: h))
        return ctx.makeImage()
    }
}
