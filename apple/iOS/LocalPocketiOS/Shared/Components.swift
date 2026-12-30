import SwiftUI
import UIKit
import LocalPocketKit
import LocalPocketUI

// Small building blocks (see docs/design-direction.md): hairline cards, quiet notes with a
// coloured icon, segmented chips, indigo primary buttons, the upright logo mark, a calm radar.

// MARK: Typography

extension Font {
    /// Display face (San Francisco), scaled with Dynamic Type. Heavy/black map to bold.
    static func lpDisplay(_ style: Font.TextStyle, weight: Font.Weight = .bold) -> Font {
        .system(style, design: .default, weight: weight == .heavy || weight == .black ? .bold : weight)
    }
}

// MARK: Screen header

/// Large title used at the top of each tab.
/// Root screens hide the navigation bar and show this instead, so the look is the same on every iOS.
struct ScreenHeader<Trailing: View>: View {
    let title: LocalizedStringKey
    @ViewBuilder var trailing: Trailing

    var body: some View {
        HStack(alignment: .center, spacing: 8) {
            Text(title)
                .font(.lpDisplay(.largeTitle, weight: .bold))
                .foregroundStyle(LP.ink)
                .lineLimit(1)
                .minimumScaleFactor(0.7)
                .accessibilityAddTraits(.isHeader)
            Spacer(minLength: 8)
            trailing
        }
        .padding(.top, 6)
    }
}

extension ScreenHeader where Trailing == EmptyView {
    init(title: LocalizedStringKey) { self.init(title: title) { EmptyView() } }
}

/// Rounded search field from the prototype.
struct SearchField: View {
    @Binding var text: String
    var prompt: LocalizedStringKey = "Search"
    @FocusState private var focused: Bool

    var body: some View {
        HStack(spacing: 10) {
            field
            // Always-visible way to close the keyboard (the bar above it is not shown everywhere).
            if focused {
                Button("Done") { focused = false }
                    .font(.body.weight(.semibold))
                    .foregroundStyle(LP.primary)
                    .frame(minHeight: 44)
                    .transition(.move(edge: .trailing).combined(with: .opacity))
                    .accessibilityIdentifier("search.done")
            }
        }
        .animation(.easeOut(duration: 0.15), value: focused)
    }

    private var field: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass").foregroundStyle(focused ? LP.primary : LP.muted).accessibilityHidden(true)
            TextField(prompt, text: $text)
                .focused($focused)
                .submitLabel(.search)
                .onSubmit { focused = false }
                .autocorrectionDisabled()
                .foregroundStyle(LP.ink)
                .accessibilityIdentifier("search.field")
            if !text.isEmpty {
                Button { text = "" } label: {
                    Image(systemName: "xmark.circle.fill").foregroundStyle(LP.muted).frame(width: 32, height: 32)
                }
                .accessibilityLabel("Clear search")
            }
        }
        .padding(.horizontal, 12)
        .frame(minHeight: 44)
        .background(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).fill(LP.surface))
        .overlay(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).strokeBorder(focused ? LP.primary : LP.line, lineWidth: focused ? 1.5 : 1))
        .animation(.easeOut(duration: 0.15), value: focused)
    }
}

// MARK: Containers

/// Surface card with a hairline border.
struct Card<Content: View>: View {
    var padding: CGFloat = 16
    @ViewBuilder var content: Content
    var body: some View {
        VStack(alignment: .leading, spacing: 10) { content }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(padding)
            .background(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).fill(LP.surface))
            .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line, lineWidth: LP.hairline))
    }
}

/// Uppercase-free section label above a group of cards ("In your Team", "Storage").
struct SectionLabel: View {
    let title: LocalizedStringKey
    var body: some View {
        Text(title)
            .font(.footnote.weight(.semibold))
            .foregroundStyle(LP.muted)
            .padding(.horizontal, 4)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityAddTraits(.isHeader)
    }
}

/// One quiet line that states the security model ("End-to-end encrypted · No server").
struct TrustFootnote: View {
    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: "lock.shield").accessibilityHidden(true)
            Text("End-to-end encrypted · No server")
        }
        .font(.footnote.weight(.medium))
        .foregroundStyle(LP.muted)
        .accessibilityElement(children: .combine)
    }
}

/// Information strip ("Only on this iPhone", "Off Wi-Fi"…): neutral surface, coloured icon.
struct NoteBanner<Trailing: View>: View {
    let icon: String
    let text: Text
    var tint: Color = LP.sky
    @ViewBuilder var trailing: Trailing

    var body: some View {
        HStack(alignment: .center, spacing: 10) {
            Image(systemName: icon).font(.subheadline.weight(.medium)).foregroundStyle(tint)
                .frame(width: 28, height: 28)
                .background(RoundedRectangle(cornerRadius: 7, style: .continuous).fill(tint.opacity(0.12)))
                .accessibilityHidden(true)
            text.font(.subheadline).foregroundStyle(LP.ink).frame(maxWidth: .infinity, alignment: .leading)
            trailing
        }
        .padding(.horizontal, 12).padding(.vertical, 10)
        .background(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).fill(LP.surface))
        .overlay(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).strokeBorder(LP.line, lineWidth: LP.hairline))
        .accessibilityElement(children: .combine)
    }
}

extension NoteBanner where Trailing == EmptyView {
    init(icon: String, text: Text, tint: Color = LP.sky) {
        self.init(icon: icon, text: text, tint: tint) { EmptyView() }
    }
}

/// Selectable capsule (collection filters, "Save to").
struct Chip: View {
    let title: String
    var color: Color?
    /// Number of favorites, shown after the title when known.
    var count: Int?
    /// A Team collection (shared with every teammate).
    var team: Bool = false
    let selected: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) { ChipLabel(title: title, color: color, count: count, team: team, selected: selected) }
            .buttonStyle(PressScaleStyle())
            .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

/// A chip with its own menu: tap runs `action`, press and hold opens the menu.
/// Use this instead of `.contextMenu` on a `Chip`: a List row has only one context menu, so chips
/// side by side in one row would all open the first chip's menu.
struct MenuChip<Items: View>: View {
    let title: String
    var color: Color?
    var count: Int?
    var team: Bool = false
    let selected: Bool
    let action: () -> Void
    @ViewBuilder let items: () -> Items

    var body: some View {
        Menu(content: items) {
            ChipLabel(title: title, color: color, count: count, team: team, selected: selected)
        } primaryAction: { action() }
            .menuStyle(.button)
            .buttonStyle(PressScaleStyle())
            .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

/// How a chip looks, shared by `Chip` and `MenuChip`.
private struct ChipLabel: View {
    let title: String
    let color: Color?
    let count: Int?
    let team: Bool
    let selected: Bool

    var body: some View {
        HStack(spacing: 6) {
            if let color { Circle().fill(color).frame(width: 8, height: 8) }
            Text(title).font(.subheadline.weight(selected ? .semibold : .medium)).lineLimit(1)
            if team {
                Image(systemName: "person.2.fill").font(.caption2)
                    .foregroundStyle(selected ? LP.primary.opacity(0.8) : LP.muted)
                    .accessibilityLabel(Text("Shared with your team"))
            }
            if let count {
                Text(count, format: .number).font(.footnote.weight(.semibold)).monospacedDigit()
                    .foregroundStyle(selected ? LP.primary.opacity(0.8) : LP.muted)
                    .contentTransition(.numericText())
            }
        }
        .padding(.horizontal, 12)
        .frame(minHeight: 34)
        .foregroundStyle(selected ? LP.primary : LP.ink)
        .background(RoundedRectangle(cornerRadius: 9, style: .continuous).fill(selected ? LP.primarySoft : LP.surface))
        .overlay(RoundedRectangle(cornerRadius: 9, style: .continuous).strokeBorder(selected ? LP.primary.opacity(0.45) : LP.line, lineWidth: LP.hairline))
        .contentShape(RoundedRectangle(cornerRadius: 9))
        .frame(minHeight: 44)
    }
}

// MARK: Buttons

/// Full-width button for primary actions (`sun` is kept for call sites and looks like primary).
struct BigButtonStyle: ButtonStyle {
    enum Kind { case primary, ghost, danger, sun }
    var kind: Kind = .primary
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        let shape = RoundedRectangle(cornerRadius: 12, style: .continuous)
        configuration.label
            .font(.body.weight(.semibold))
            .frame(maxWidth: .infinity, minHeight: 50)
            .padding(.horizontal, 16)
            .foregroundStyle(foreground)
            .background(shape.fill(background))
            .overlay {
                if kind == .ghost { shape.strokeBorder(LP.line, lineWidth: LP.hairline) }
            }
            .overlay { if configuration.isPressed { shape.fill(Color.black.opacity(0.08)) } }
            .opacity(enabled ? 1 : 0.5)
            .animation(.easeOut(duration: 0.12), value: configuration.isPressed)
    }

    private var background: Color {
        switch kind {
        case .primary: return LP.primary
        case .ghost: return LP.surface
        case .danger: return LP.danger
        case .sun: return LP.primary
        }
    }
    private var foreground: Color {
        switch kind {
        case .primary: return LP.onPrimary
        case .ghost: return LP.ink
        case .danger: return .white
        case .sun: return LP.onPrimary
        }
    }
}

/// Compact button ("Sync now", "Keep this one").
struct PillButtonStyle: ButtonStyle {
    var prominent = false
    func makeBody(configuration: Configuration) -> some View {
        let shape = RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous)
        configuration.label
            .font(.subheadline.weight(.semibold))
            .padding(.horizontal, 14)
            .frame(minHeight: 44)
            .foregroundStyle(prominent ? LP.onPrimary : LP.ink)
            .background(shape.fill(prominent ? LP.primary : LP.surface))
            .overlay { if !prominent { shape.strokeBorder(LP.line, lineWidth: LP.hairline) } }
            .overlay { if configuration.isPressed { shape.fill(Color.black.opacity(0.08)) } }
            .animation(.easeOut(duration: 0.12), value: configuration.isPressed)
    }
}

/// Subtle press feedback for custom rows (a small dim, no bounce).
struct PressScaleStyle: ButtonStyle {
    var scale: CGFloat = 0.99
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .scaleEffect(configuration.isPressed ? scale : 1)
            .opacity(configuration.isPressed ? 0.75 : 1)
            .animation(.easeOut(duration: 0.12), value: configuration.isPressed)
    }
}

// MARK: Brand

/// The pocket glyph from the prototype logo.
struct PocketShape: Shape {
    func path(in r: CGRect) -> Path {
        var p = Path()
        let w = r.width, h = r.height
        p.move(to: CGPoint(x: r.minX + w * 0.2, y: r.minY + h * 0.2))
        p.addLine(to: CGPoint(x: r.minX + w * 0.8, y: r.minY + h * 0.2))
        p.addLine(to: CGPoint(x: r.minX + w * 0.8, y: r.minY + h * 0.5))
        p.addArc(center: CGPoint(x: r.midX, y: r.minY + h * 0.5), radius: w * 0.3, startAngle: .degrees(0), endAngle: .degrees(180), clockwise: false)
        p.closeSubpath()
        p.move(to: CGPoint(x: r.minX + w * 0.38, y: r.minY + h * 0.42))
        p.addLine(to: CGPoint(x: r.midX, y: r.minY + h * 0.54))
        p.addLine(to: CGPoint(x: r.minX + w * 0.62, y: r.minY + h * 0.42))
        return p
    }
}

/// Upright indigo tile with the pocket glyph (the brand mark).
struct LogoMark: View {
    var size: CGFloat = 64
    var body: some View {
        ZStack {
            RoundedRectangle(cornerRadius: size * 0.26, style: .continuous)
                .fill(LinearGradient(colors: [LP.primary, LP.primary.opacity(0.86)], startPoint: .top, endPoint: .bottom))
            RoundedRectangle(cornerRadius: size * 0.26, style: .continuous).strokeBorder(.white.opacity(0.12), lineWidth: 1)
            PocketShape().stroke(LP.onPrimary, style: StrokeStyle(lineWidth: size * 0.06, lineCap: .round, lineJoin: .round))
                .padding(size * 0.1)
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}

/// Pulsing circle used while looking for devices.
struct Radar: View {
    var icon = "wifi"
    var tint: Color = LP.primary
    var animating = true
    @State private var pulse = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        ZStack {
            Circle().strokeBorder(tint.opacity(0.35), lineWidth: 1)
                .scaleEffect(pulse ? 1.5 : 1)
                .opacity(pulse ? 0 : 1)
            Circle().fill(tint.opacity(0.10))
            Circle().strokeBorder(tint.opacity(0.22), lineWidth: 1)
            Image(systemName: icon).font(.title2.weight(.medium)).foregroundStyle(tint)
        }
        .frame(width: 64, height: 64)
        .onAppear {
            guard animating, !reduceMotion else { return }
            withAnimation(.easeOut(duration: 1.8).repeatForever(autoreverses: false)) { pulse = true }
        }
        .accessibilityHidden(true)
    }
}

/// Thin rounded progress bar.
struct ProgressBar: View {
    let value: Double
    var tint: Color = LP.primary
    var body: some View {
        GeometryReader { g in
            ZStack(alignment: .leading) {
                Capsule().fill(LP.line)
                Capsule().fill(tint).frame(width: max(8, g.size.width * min(1, max(0, value))))
            }
        }
        .frame(height: 6)
        .animation(.easeOut(duration: 0.25), value: value)
        .accessibilityElement()
        .accessibilityValue(Text("\(Int(value * 100)) percent"))
    }
}

/// Coloured rounded square with a device icon.
struct DeviceTile: View {
    let kind: DeviceKind
    var tint: Color = LP.primary
    var body: some View {
        RoundedRectangle(cornerRadius: 10, style: .continuous)
            .fill(LP.surface2)
            .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(LP.line, lineWidth: LP.hairline))
            .overlay(Image(systemName: kind.symbol).font(.title3.weight(.regular)).foregroundStyle(tint))
            .frame(width: 44, height: 44)
            .accessibilityHidden(true)
    }
}

extension DeviceKind {
    var symbol: String {
        switch self {
        case .mac: return "laptopcomputer"
        case .iphone: return "iphone"
        case .ipad: return "ipad"
        case .windows: return "pc"
        case .android: return "smartphone"
        case .other: return "desktopcomputer"
        }
    }

    /// "Mac", "PC", "Android phone"… for phrases like "your Mac".
    var displayName: String {
        switch self {
        case .mac: return String(localized: "Mac")
        case .iphone: return String(localized: "iPhone")
        case .ipad: return String(localized: "iPad")
        case .windows: return String(localized: "PC")
        case .android: return String(localized: "Android phone")
        case .other: return String(localized: "device")
        }
    }
}

/// Wording that names the other group devices by kind, so a PC or an Android phone is not called a Mac.
enum PeerWording {
    /// The single kind all other devices share; nil with no other device or with mixed kinds.
    static func sharedKind(_ members: [DeviceInfo]) -> DeviceKind? {
        let kinds = Set(members.filter { !$0.isThisDevice }.map(\.kind))
        return kinds.count == 1 ? kinds.first : nil
    }

    private static func hasOthers(_ members: [DeviceInfo]) -> Bool { members.contains { !$0.isThisDevice } }

    /// Sync pill when every other device is away.
    static func awayLabel(_ members: [DeviceInfo]) -> String {
        guard hasOthers(members) else { return String(localized: "Mac away") }
        guard let kind = sharedKind(members) else { return String(localized: "Devices away") }
        if kind == .mac { return String(localized: "Mac away") }
        return String(localized: "\(kind.displayName) away")
    }

    /// Body of the delete confirmation. `members`: this person's devices only (never a teammate's).
    static func deleteMessage(_ members: [DeviceInfo]) -> String {
        guard hasOthers(members) else { return String(localized: "It is in Recently Deleted for 30 days.") }
        guard let kind = sharedKind(members) else { return String(localized: "It leaves all your devices. You can restore it for 30 days.") }
        if kind == .mac { return String(localized: "It leaves your iPhone and your Mac. You can restore it for 30 days.") }
        return String(localized: "It leaves your iPhone and your \(kind.displayName). You can restore it for 30 days.")
    }

    /// The delete button: "Delete" with no other device of mine, "Delete on both" with one,
    /// "Delete on all devices" with more. `members`: this person's devices only.
    static func deleteButton(_ members: [DeviceInfo]) -> String {
        switch members.filter({ !$0.isThisDevice }).count {
        case 0: return String(localized: "Delete")
        case 1: return String(localized: "Delete on both")
        default: return String(localized: "Delete on all devices")
        }
    }
}

/// Star toggle with a small bounce when it turns on.
struct StarButton: View {
    let on: Bool
    var disabled = false
    /// Accessibility label when on (History: "Remove from Favorites"); default "In Favorites".
    var onLabel: String? = nil
    let action: () -> Void
    @State private var burst = 0

    var body: some View {
        Button {
            if !on { burst += 1 }
            action()
        } label: {
            Image(systemName: on ? "star.fill" : "star")
                .font(.title3.weight(.regular))
                .foregroundStyle(on ? LP.sun : LP.muted)
                .symbolEffect(.bounce.byLayer, value: burst)
                .frame(width: 44, height: 44)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .opacity(disabled ? 0.4 : 1)
        .animation(LP.pop, value: on)
        .accessibilityLabel(on ? (onLabel.map { Text($0) } ?? Text("In Favorites")) : Text("Save to Favorites"))
    }
}

/// Thumbnail when available, otherwise the type tile.
struct ItemThumb: View {
    let kind: FavoriteKind
    let url: URL?
    var size: CGFloat = 44
    @State private var image: UIImage?

    var body: some View {
        Group {
            if let image {
                Image(uiImage: image).resizable().scaledToFill()
                    .frame(width: size, height: size)
                    .clipShape(RoundedRectangle(cornerRadius: size * 0.24, style: .continuous))
                    .accessibilityLabel(kind.label)
            } else {
                KindTile(kind, size: size)
            }
        }
        .task(id: url) { image = await ImageLoader.coreThumbnail(url, maxPixel: size * 3) }
    }
}

// MARK: Delete confirmation

/// Bottom sheet that confirms a delete that affects every group device.
struct DeleteConfirmSheet: View {
    let title: String
    var members: [DeviceInfo] = []
    let onDelete: () -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Delete “\(title)”?").font(.lpDisplay(.title3, weight: .semibold)).lineLimit(2)
            Text(PeerWording.deleteMessage(members))
                .font(.subheadline).foregroundStyle(LP.muted)
            Spacer(minLength: 0)
            Button(PeerWording.deleteButton(members)) { dismiss(); onDelete() }
                .buttonStyle(BigButtonStyle(kind: .danger))
                .accessibilityIdentifier("delete.confirm")
            Button("Cancel") { dismiss() }.buttonStyle(BigButtonStyle(kind: .ghost))
        }
        .padding(20)
        .presentationDetents([.height(290)])
        .presentationCornerRadius(20)
        .presentationBackground(LP.surface)
    }
}
