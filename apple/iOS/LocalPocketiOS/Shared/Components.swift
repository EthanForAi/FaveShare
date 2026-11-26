import SwiftUI
import UIKit
import LocalPocketKit
import LocalPocketUI

// Small building blocks that follow the prototype: soft cards, tinted notes, chips, big rounded
// buttons, a playful logo mark, a radar pulse, a star with a burst.

// MARK: Typography

extension Font {
    /// Rounded heavy display face, scaled with Dynamic Type.
    static func lpDisplay(_ style: Font.TextStyle, weight: Font.Weight = .heavy) -> Font {
        .system(style, design: .rounded, weight: weight)
    }
}

// MARK: Screen header

/// Big rounded title used at the top of each tab (the prototype's heavy display headings).
/// Root screens hide the navigation bar and show this instead, so the look is the same on every iOS.
struct ScreenHeader<Trailing: View>: View {
    let title: LocalizedStringKey
    @ViewBuilder var trailing: Trailing

    var body: some View {
        HStack(alignment: .center, spacing: 8) {
            Text(title)
                .font(.lpDisplay(.largeTitle, weight: .heavy))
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
        .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(LP.surface))
        .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(focused ? LP.primary : LP.line, lineWidth: 1.5))
        .animation(.easeOut(duration: 0.15), value: focused)
    }
}

// MARK: Containers

/// White rounded card with a hairline border.
struct Card<Content: View>: View {
    var padding: CGFloat = 14
    @ViewBuilder var content: Content
    var body: some View {
        VStack(alignment: .leading, spacing: 10) { content }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(padding)
            .background(RoundedRectangle(cornerRadius: 18, style: .continuous).fill(LP.surface))
            .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
    }
}

/// Tinted information strip ("Only on this iPhone", "Off Wi-Fi"…).
struct NoteBanner<Trailing: View>: View {
    let icon: String
    let text: Text
    var tint: Color = LP.sky
    @ViewBuilder var trailing: Trailing

    var body: some View {
        HStack(alignment: .center, spacing: 10) {
            Image(systemName: icon).font(.subheadline.weight(.semibold)).foregroundStyle(tint)
                .accessibilityHidden(true)
            text.font(.subheadline).foregroundStyle(LP.ink).frame(maxWidth: .infinity, alignment: .leading)
            trailing
        }
        .padding(.horizontal, 12).padding(.vertical, 10)
        .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(tint.opacity(0.13)))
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
        Button(action: action) {
            HStack(spacing: 6) {
                if let color { Circle().fill(color).frame(width: 8, height: 8) }
                Text(title).font(.subheadline.weight(.semibold)).lineLimit(1)
                if team {
                    Image(systemName: "person.2.fill").font(.caption2)
                        .foregroundStyle(selected ? LP.bg.opacity(0.75) : LP.mint)
                        .accessibilityLabel(Text("Shared with your team"))
                }
                if let count {
                    Text(count, format: .number).font(.footnote.weight(.semibold)).monospacedDigit()
                        .foregroundStyle(selected ? LP.bg.opacity(0.75) : LP.muted)
                        .contentTransition(.numericText())
                }
            }
            .padding(.horizontal, 14)
            .frame(minHeight: 36)
            .foregroundStyle(selected ? LP.bg : LP.ink)
            .background(Capsule().fill(selected ? LP.ink : LP.surface))
            .overlay(Capsule().strokeBorder(selected ? LP.ink : LP.line, lineWidth: 1.5))
            .contentShape(Capsule())
        }
        .buttonStyle(PressScaleStyle())
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

// MARK: Buttons

/// Big rounded button used for primary actions.
struct BigButtonStyle: ButtonStyle {
    enum Kind { case primary, ghost, danger, sun }
    var kind: Kind = .primary
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.headline)
            .frame(maxWidth: .infinity, minHeight: 52)
            .padding(.horizontal, 16)
            .foregroundStyle(foreground)
            .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(background))
            .overlay {
                if kind == .ghost { RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(LP.line, lineWidth: 1) }
            }
            .shadow(color: kind == .primary ? LP.primary.opacity(0.35) : .clear, radius: 10, y: 6)
            .opacity(enabled ? 1 : 0.5)
            .scaleEffect(configuration.isPressed ? 0.96 : 1)
            .animation(LP.pop, value: configuration.isPressed)
    }

    private var background: Color {
        switch kind {
        case .primary: return LP.primary
        case .ghost: return LP.surface
        case .danger: return LP.danger
        case .sun: return LP.sun
        }
    }
    private var foreground: Color {
        switch kind {
        case .primary: return LP.onPrimary
        case .ghost: return LP.ink
        case .danger: return LP.surface
        case .sun: return LP.onSun
        }
    }
}

/// Small capsule button ("Sync now", "Keep this one").
struct PillButtonStyle: ButtonStyle {
    var prominent = false
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.subheadline.weight(.semibold))
            .padding(.horizontal, 14)
            .frame(minHeight: 44)
            .foregroundStyle(prominent ? LP.onPrimary : LP.ink)
            .background(Capsule().fill(prominent ? LP.primary : LP.surface))
            .overlay { if !prominent { Capsule().strokeBorder(LP.line, lineWidth: 1) } }
            .scaleEffect(configuration.isPressed ? 0.95 : 1)
            .animation(LP.pop, value: configuration.isPressed)
    }
}

/// Springy press feedback for custom rows.
struct PressScaleStyle: ButtonStyle {
    var scale: CGFloat = 0.97
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .scaleEffect(configuration.isPressed ? scale : 1)
            .animation(LP.pop, value: configuration.isPressed)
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

/// Tilted violet square with a stitched border and the pocket glyph.
struct LogoMark: View {
    var size: CGFloat = 64
    var body: some View {
        ZStack {
            RoundedRectangle(cornerRadius: size * 0.31, style: .continuous).fill(LP.primary)
            RoundedRectangle(cornerRadius: size * 0.22, style: .continuous)
                .strokeBorder(LP.onPrimary.opacity(0.7), style: StrokeStyle(lineWidth: 1.5, dash: [4, 3]))
                .padding(size * 0.07)
            PocketShape().stroke(LP.onPrimary, style: StrokeStyle(lineWidth: size * 0.055, lineCap: .round, lineJoin: .round))
                .padding(size * 0.08)
        }
        .frame(width: size, height: size)
        .rotationEffect(.degrees(-6))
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
            Circle().fill(tint.opacity(0.18))
                .scaleEffect(pulse ? 1.6 : 1)
                .opacity(pulse ? 0 : 1)
            Circle().fill(tint.opacity(0.16))
            Image(systemName: icon).font(.title.weight(.bold)).foregroundStyle(tint)
        }
        .frame(width: 64, height: 64)
        .onAppear {
            guard animating, !reduceMotion else { return }
            withAnimation(.easeOut(duration: 1.3).repeatForever(autoreverses: false)) { pulse = true }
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
        .frame(height: 8)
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
        RoundedRectangle(cornerRadius: 13, style: .continuous)
            .fill(tint.opacity(0.17))
            .overlay(Image(systemName: kind.symbol).font(.title3.weight(.semibold)).foregroundStyle(tint))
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
}

/// Star toggle with a playful burst when it turns on.
struct StarButton: View {
    let on: Bool
    var disabled = false
    let action: () -> Void
    @State private var burst = 0

    var body: some View {
        Button {
            if !on { burst += 1 }
            action()
        } label: {
            Image(systemName: on ? "star.fill" : "star")
                .font(.title3.weight(.semibold))
                .foregroundStyle(on ? LP.sun : LP.muted)
                .symbolEffect(.bounce.up.byLayer, value: burst)
                .rotationEffect(.degrees(on ? 0 : -8))
                .scaleEffect(on ? 1.08 : 1)
                .frame(width: 44, height: 44)
                .background(Circle().fill(on ? LP.sun.opacity(0.18) : .clear))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .opacity(disabled ? 0.4 : 1)
        .animation(LP.pop, value: on)
        .accessibilityLabel(on ? Text("In Favorites") : Text("Save to Favorites"))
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
                    .clipShape(RoundedRectangle(cornerRadius: size * 0.3, style: .continuous))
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
    let onDelete: () -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Delete “\(title)”?").font(.lpDisplay(.title3, weight: .bold)).lineLimit(2)
            Text("It leaves your iPhone and your Mac. You can restore it for 30 days.")
                .font(.subheadline).foregroundStyle(LP.muted)
            Spacer(minLength: 0)
            Button("Delete on both") { dismiss(); onDelete() }
                .buttonStyle(BigButtonStyle(kind: .danger))
                .accessibilityIdentifier("delete.confirm")
            Button("Cancel") { dismiss() }.buttonStyle(BigButtonStyle(kind: .ghost))
        }
        .padding(20)
        .presentationDetents([.height(290)])
        .presentationCornerRadius(28)
        .presentationBackground(LP.surface)
    }
}
