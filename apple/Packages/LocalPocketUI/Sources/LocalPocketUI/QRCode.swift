import CoreImage
import CoreImage.CIFilterBuiltins
#if canImport(AppKit)
import AppKit
public typealias QRPlatformImage = NSImage
#else
import UIKit
public typealias QRPlatformImage = UIImage
#endif

/// QR codes for FaveShare invites (`faveshare://join?...`), drawn crisp at the requested size.
public enum QRCode {
    public static func image(for text: String, size: CGFloat) -> QRPlatformImage? {
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(text.utf8)
        filter.correctionLevel = "M"
        guard let output = filter.outputImage else { return nil }
        let scale = max(1, (size * 3) / output.extent.width)
        let scaled = output.transformed(by: CGAffineTransform(scaleX: scale, y: scale))
        let context = CIContext()
        guard let cg = context.createCGImage(scaled, from: scaled.extent) else { return nil }
        #if canImport(AppKit)
        return NSImage(cgImage: cg, size: NSSize(width: size, height: size))
        #else
        return UIImage(cgImage: cg, scale: 3, orientation: .up)
        #endif
    }
}
