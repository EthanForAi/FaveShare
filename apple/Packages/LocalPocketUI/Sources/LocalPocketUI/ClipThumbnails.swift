import Foundation
import QuickLookThumbnailing
import LocalPocketKit
#if canImport(UIKit)
import UIKit
#else
import AppKit
#endif

/// Small previews of image, video and file clips.
///
/// The device that copied an item makes a JPEG (at most 24 KB) and gives it to the core, which
/// sends it to this person's other devices with the clipboard offer, so their History shows the
/// picture before anything is downloaded. Items with a file here are drawn from the file.
public enum ClipThumbnails {
    /// Pixel size of the longest side of a preview.
    public static let pixels: CGFloat = 240
    static let maxBytes = 24 * 1024

    /// Makes and stores the preview of a freshly recorded image or file clip. Text needs none.
    public static func attach(clipId: String, core: any LocalPocketCore) async {
        guard case .file(let url) = (try? await core.clipContent(id: clipId)) ?? .unavailable else { return }
        guard let jpeg = await jpeg(for: url) else { return }
        try? await core.setClipThumbnail(id: clipId, jpeg: jpeg)
    }

    /// A small JPEG of the file (Quick Look draws images, videos, PDFs and documents).
    public static func jpeg(for url: URL) async -> Data? {
        guard let cg = await cgImage(for: url) else { return nil }
        for quality in [0.7, 0.5, 0.35, 0.2] {
            if let d = encode(cg, quality: quality), d.count <= maxBytes { return d }
        }
        return nil
    }

    /// The Quick Look thumbnail of a file, as a `CGImage`.
    public static func cgImage(for url: URL, pixels: CGFloat = pixels) async -> CGImage? {
        let req = QLThumbnailGenerator.Request(fileAt: url, size: CGSize(width: pixels, height: pixels), scale: 1,
                                               representationTypes: .thumbnail)
        return try? await QLThumbnailGenerator.shared.generateBestRepresentation(for: req).cgImage
    }

    private static func encode(_ cg: CGImage, quality: Double) -> Data? {
        #if canImport(UIKit)
        return UIImage(cgImage: cg).jpegData(compressionQuality: quality)
        #else
        return NSBitmapImageRep(cgImage: cg).representation(using: .jpeg, properties: [.compressionFactor: quality])
        #endif
    }
}
