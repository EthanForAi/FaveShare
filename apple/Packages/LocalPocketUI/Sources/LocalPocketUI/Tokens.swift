import SwiftUI
import LocalPocketKit

// Design tokens. See docs/design-direction.md: quiet neutral surfaces, one indigo accent,
// status colours that only carry meaning, San Francisco (not Rounded), hairlines over shadows.

public extension Color {
    /// A colour that adapts to light and dark appearance.
    init(light: UInt32, dark: UInt32) {
        #if os(macOS)
        self.init(nsColor: NSColor(name: nil) { ap in
            ap.bestMatch(from: [.darkAqua, .vibrantDark]) != nil ? NSColor(hex: dark) : NSColor(hex: light)
        })
        #else
        self.init(uiColor: UIColor { $0.userInterfaceStyle == .dark ? UIColor(hex: dark) : UIColor(hex: light) })
        #endif
    }
}

#if os(macOS)
import AppKit
extension NSColor {
    convenience init(hex: UInt32) {
        self.init(srgbRed: CGFloat((hex >> 16) & 0xff) / 255, green: CGFloat((hex >> 8) & 0xff) / 255, blue: CGFloat(hex & 0xff) / 255, alpha: 1)
    }
}
#else
import UIKit
extension UIColor {
    convenience init(hex: UInt32) {
        self.init(red: CGFloat((hex >> 16) & 0xff) / 255, green: CGFloat((hex >> 8) & 0xff) / 255, blue: CGFloat(hex & 0xff) / 255, alpha: 1)
    }
}
#endif

public enum LP {
    // Surfaces and text
    public static let bg = Color(light: 0xF4F5F7, dark: 0x0C0E13)
    public static let surface = Color(light: 0xFFFFFF, dark: 0x161A22)
    public static let surface2 = Color(light: 0xF0F2F5, dark: 0x1C212B)
    public static let line = Color(light: 0xE1E4EA, dark: 0x2A303C)
    public static let ink = Color(light: 0x0E1525, dark: 0xECEFF4)
    public static let muted = Color(light: 0x5A6475, dark: 0x9AA3B2)
    // Accent: the only brand colour (actions, selection, links).
    public static let primary = Color(light: 0x3347D1, dark: 0x8C9BFF)
    public static let onPrimary = Color(light: 0xFFFFFF, dark: 0x0B0E1A)
    /// Accent wash for selected rows, chips and icon backgrounds.
    public static let primarySoft = Color(light: 0xE9ECFB, dark: 0x22284A)
    /// Accent for text on an `ink` background (toasts).
    public static let primaryOnInk = Color(light: 0xA5B1FF, dark: 0x3347D1)
    // Star (only the star glyph and its wash; never a button fill).
    public static let sun = Color(light: 0xB27800, dark: 0xF2B640)
    public static let onSun = Color(light: 0xFFFFFF, dark: 0x1F1600)
    // Status: the names stay for the existing call sites; the meaning is semantic.
    /// Success: synced, verified, online.
    public static let mint = Color(light: 0x167A4E, dark: 0x4CC98F)
    /// Conflict / attention.
    public static let coral = Color(light: 0xC2385A, dark: 0xFF8BA3)
    /// Information.
    public static let sky = Color(light: 0x2361C4, dark: 0x74AAFF)
    public static let grape = Color(light: 0x7446C4, dark: 0xB797FF)
    /// Warning: waiting, off Wi-Fi.
    public static let tang = Color(light: 0x9E5A00, dark: 0xF0A847)
    public static let danger = Color(light: 0xC4283A, dark: 0xFF7A85)
    public static let success = mint
    public static let warning = tang

    /// Collection colours, indexed by `CollectionInfo.colorIndex`.
    public static let collectionColors: [Color] = [coral, mint, sky, grape, tang, primary]
    public static func collectionColor(_ i: Int) -> Color { collectionColors[((i % collectionColors.count) + collectionColors.count) % collectionColors.count] }

    // Type: San Francisco for everything. `display` keeps its signature; weights come down a step.
    public static func display(_ size: CGFloat, _ weight: Font.Weight = .bold) -> Font {
        .system(size: size, weight: weight == .heavy || weight == .black ? .bold : weight)
    }
    public static let body = Font.system(size: 13)
    public static let small = Font.system(size: 12, weight: .medium)

    // Spacing (4-pt grid)
    public enum space {
        public static let xs: CGFloat = 4
        public static let s: CGFloat = 8
        public static let m: CGFloat = 12
        public static let l: CGFloat = 16
        public static let xl: CGFloat = 20
        public static let xxl: CGFloat = 24
        public static let xxxl: CGFloat = 32
    }

    // Shape
    public static let radiusS: CGFloat = 6
    public static let radiusM: CGFloat = 10
    public static let radiusL: CGFloat = 14
    /// Hairline width for borders and separators.
    public static let hairline: CGFloat = 1

    // Motion: short and critically damped (no overshoot).
    public static let spring = Animation.spring(response: 0.3, dampingFraction: 0.9)
    public static let pop = Animation.spring(response: 0.25, dampingFraction: 0.85)
}

public extension FavoriteKind {
    /// Accent colour for the type tile.
    var tint: Color {
        switch self {
        case .text: return LP.sky
        case .link: return LP.primary
        case .image: return LP.coral
        case .video: return LP.grape
        case .file: return LP.tang
        case .code: return LP.mint
        }
    }
    /// SF Symbol for the type tile.
    var symbol: String {
        switch self {
        case .text: return "text.alignleft"
        case .link: return "link"
        case .image: return "photo"
        case .video: return "play.fill"
        case .file: return "doc"
        case .code: return "chevron.left.forwardslash.chevron.right"
        }
    }
    /// Localized type name (looked up in the app's string catalog).
    var label: String {
        switch self {
        case .text: return NSLocalizedString("Text", comment: "Favorite type")
        case .link: return NSLocalizedString("Link", comment: "Favorite type")
        case .image: return NSLocalizedString("Image", comment: "Favorite type")
        case .video: return NSLocalizedString("Video", comment: "Favorite type")
        case .file: return NSLocalizedString("File", comment: "Favorite type")
        case .code: return NSLocalizedString("Code", comment: "Favorite type")
        }
    }
}

/// Rounded square tile with the item's type icon.
public struct KindTile: View {
    let kind: FavoriteKind
    let size: CGFloat
    public init(_ kind: FavoriteKind, size: CGFloat = 40) { self.kind = kind; self.size = size }
    public var body: some View {
        RoundedRectangle(cornerRadius: size * 0.24, style: .continuous)
            .fill(kind.tint.opacity(0.10))
            .overlay(RoundedRectangle(cornerRadius: size * 0.24, style: .continuous).strokeBorder(kind.tint.opacity(0.16), lineWidth: LP.hairline))
            .overlay(Image(systemName: kind.symbol).font(.system(size: size * 0.38, weight: .medium)).foregroundStyle(kind.tint))
            .frame(width: size, height: size)
            .accessibilityLabel(kind.label)
    }
}

/// Small coloured status label used in rows ("Synced", "Sending…", "Waiting", "Pick a version").
public struct DeliveryBadge: View {
    let state: DeliveryState
    let localState: AssetLocalState
    let byteSize: Int64?
    public init(_ state: DeliveryState, localState: AssetLocalState = .none, byteSize: Int64? = nil) {
        self.state = state; self.localState = localState; self.byteSize = byteSize
    }
    public var body: some View {
        HStack(spacing: 4) {
            Image(systemName: icon).font(.system(size: 10, weight: .semibold))
            Text(text)
        }
        .font(LP.small)
        .foregroundStyle(color)
        .accessibilityElement(children: .combine)
    }
    private var text: String {
        if localState == .remote, state == .synced, let b = byteSize { return ByteCountFormatter.string(fromByteCount: b, countStyle: .file) }
        switch state {
        case .onlyHere: return NSLocalizedString("Only here", comment: "Delivery badge")
        case .synced: return NSLocalizedString("Synced", comment: "Delivery badge")
        case .sending: return NSLocalizedString("Sending…", comment: "Delivery badge")
        case .waiting: return NSLocalizedString("Waiting", comment: "Delivery badge")
        case .conflict: return NSLocalizedString("Pick a version", comment: "Delivery badge")
        }
    }
    private var icon: String {
        if localState == .remote, state == .synced { return "arrow.down.circle" }
        switch state {
        case .onlyHere: return "iphone.and.arrow.forward"
        case .synced: return "checkmark"
        case .sending: return "arrow.up.circle"
        case .waiting: return "wifi.exclamationmark"
        case .conflict: return "exclamationmark.triangle.fill"
        }
    }
    private var color: Color {
        if localState == .remote, state == .synced { return LP.muted }
        switch state {
        case .onlyHere: return LP.muted
        case .synced: return LP.mint
        case .sending: return LP.primary
        case .waiting: return LP.tang
        case .conflict: return LP.coral
        }
    }
}

/// Pill with a coloured dot ("iPhone nearby", "Off Wi-Fi").
public struct StatusPill: View {
    let text: String
    let tint: Color
    public init(_ text: String, tint: Color = LP.mint) { self.text = text; self.tint = tint }
    public var body: some View {
        HStack(spacing: 6) {
            Circle().fill(tint).frame(width: 6, height: 6)
            Text(text).font(LP.small.weight(.medium)).foregroundStyle(LP.ink)
        }
        .padding(.horizontal, 9).padding(.vertical, 4)
        .background(Capsule().fill(LP.surface2))
        .overlay(Capsule().strokeBorder(LP.line, lineWidth: LP.hairline))
    }
}
