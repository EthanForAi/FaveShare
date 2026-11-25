import SwiftUI
import LocalPocketKit

// Design tokens taken from the web prototype (prototype/localpocket-prototype.html).
// Lively, fresh, playful: violet primary, sunny yellow for "save/star", mint for "synced".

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
    public static let bg = Color(light: 0xF3F1FB, dark: 0x131026)
    public static let surface = Color(light: 0xFFFFFF, dark: 0x1D1936)
    public static let surface2 = Color(light: 0xF8F6FF, dark: 0x19152F)
    public static let line = Color(light: 0xE3DEF6, dark: 0x332D58)
    public static let ink = Color(light: 0x1F1A3D, dark: 0xF2EFFF)
    public static let muted = Color(light: 0x655F8A, dark: 0xA9A2D0)
    // Accents
    public static let primary = Color(light: 0x5B43E8, dark: 0x9483FF)
    public static let onPrimary = Color(light: 0xFFFFFF, dark: 0x141028)
    public static let sun = Color(light: 0xFFC531, dark: 0xFFCF4D)
    public static let onSun = Color(light: 0x3B2A00, dark: 0x3B2A00)
    public static let mint = Color(light: 0x0E9F7B, dark: 0x3DD9B0)
    public static let coral = Color(light: 0xE8504A, dark: 0xFF8078)
    public static let sky = Color(light: 0x2B86DB, dark: 0x62B4FF)
    public static let grape = Color(light: 0x9146D8, dark: 0xC08BFF)
    public static let tang = Color(light: 0xD97A14, dark: 0xFFA54D)
    public static let danger = Color(light: 0xC93434, dark: 0xFF7A7A)

    /// Collection colours, indexed by `CollectionInfo.colorIndex`.
    public static let collectionColors: [Color] = [coral, mint, sky, grape, tang, primary]
    public static func collectionColor(_ i: Int) -> Color { collectionColors[((i % collectionColors.count) + collectionColors.count) % collectionColors.count] }

    // Type: rounded display face for headings, system for body.
    public static func display(_ size: CGFloat, _ weight: Font.Weight = .heavy) -> Font { .system(size: size, weight: weight, design: .rounded) }
    public static let body = Font.system(size: 14)
    public static let small = Font.system(size: 12, weight: .medium)

    // Shape
    public static let radiusS: CGFloat = 10
    public static let radiusM: CGFloat = 14
    public static let radiusL: CGFloat = 20

    // Motion
    public static let spring = Animation.spring(response: 0.35, dampingFraction: 0.72)
    public static let pop = Animation.spring(response: 0.3, dampingFraction: 0.5)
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
        RoundedRectangle(cornerRadius: size * 0.32, style: .continuous)
            .fill(kind.tint.opacity(0.17))
            .overlay(Image(systemName: kind.symbol).font(.system(size: size * 0.4, weight: .semibold)).foregroundStyle(kind.tint))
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
            Image(systemName: icon).font(.system(size: 10, weight: .bold))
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
            Circle().fill(tint).frame(width: 7, height: 7)
            Text(text).font(LP.small.weight(.semibold))
        }
        .padding(.horizontal, 10).padding(.vertical, 4)
        .background(Capsule().fill(tint.opacity(0.15)))
    }
}
