import SwiftUI
import UIKit
import ImageIO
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

/// Group password strength (architecture §8.2: at least 10 characters; the UI shows strength).
enum PasswordStrength: Int, Comparable {
    case tooShort, weak, fair, strong

    static func < (a: Self, b: Self) -> Bool { a.rawValue < b.rawValue }

    static func evaluate(_ pw: String) -> PasswordStrength {
        guard pw.count >= 10 else { return .tooShort }
        var classes = 0
        if pw.rangeOfCharacter(from: .lowercaseLetters) != nil { classes += 1 }
        if pw.rangeOfCharacter(from: .uppercaseLetters) != nil { classes += 1 }
        if pw.rangeOfCharacter(from: .decimalDigits) != nil { classes += 1 }
        if pw.rangeOfCharacter(from: CharacterSet.alphanumerics.inverted) != nil { classes += 1 }
        let unique = Set(pw).count
        if unique < 5 { return .weak }
        let score = pw.count + classes * 3 + min(unique, 12)
        if score >= 32 { return .strong }
        if score >= 24 { return .fair }
        return .weak
    }

    var label: LocalizedStringKey {
        switch self {
        case .tooShort: return "Use at least 10 characters"
        case .weak: return "Weak"
        case .fair: return "Good"
        case .strong: return "Strong"
        }
    }

    var fraction: Double { [0.12, 0.38, 0.7, 1][rawValue] }
    var tint: Color { [LP.danger, LP.tang, LP.sky, LP.mint][rawValue] }
}

/// Presents the system share sheet from the top-most view controller.
@MainActor
enum ShareService {
    static func present(_ items: [Any]) {
        guard let top = topViewController() else { return }
        let vc = UIActivityViewController(activityItems: items, applicationActivities: nil)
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
