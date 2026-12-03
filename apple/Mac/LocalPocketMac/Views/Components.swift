import SwiftUI
import AppKit
import LocalPocketKit
import LocalPocketUI

// MARK: Brand mark

/// The pocket glyph from the prototype (24-unit box: M5 5h14v7a7 7 0 0 1-14 0z, M9 10l3 3 3-3).
struct PocketShape: Shape {
    func path(in rect: CGRect) -> Path {
        let u = min(rect.width, rect.height) / 24
        let o = CGPoint(x: rect.midX - 12 * u, y: rect.midY - 12 * u)
        func p(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: o.x + x * u, y: o.y + y * u) }
        var path = Path()
        path.move(to: p(5, 5))
        path.addLine(to: p(19, 5))
        path.addLine(to: p(19, 12))
        path.addArc(center: p(12, 12), radius: 7 * u, startAngle: .degrees(0), endAngle: .degrees(180), clockwise: false)
        path.closeSubpath()
        path.move(to: p(9, 10))
        path.addLine(to: p(12, 13))
        path.addLine(to: p(15, 10))
        return path
    }
}

/// Upright indigo tile with the pocket glyph (the brand mark).
struct PocketMark: View {
    var size: CGFloat = 34

    var body: some View {
        RoundedRectangle(cornerRadius: size * 0.26, style: .continuous)
            .fill(LinearGradient(colors: [LP.primary, LP.primary.opacity(0.86)], startPoint: .top, endPoint: .bottom))
            .overlay(RoundedRectangle(cornerRadius: size * 0.26, style: .continuous).strokeBorder(.white.opacity(0.12), lineWidth: 1))
            .overlay(PocketShape().stroke(LP.onPrimary, style: StrokeStyle(lineWidth: size / 13, lineCap: .round, lineJoin: .round)).padding(size * 0.2))
            .frame(width: size, height: size)
            .accessibilityHidden(true)
    }
}

/// Template image of the pocket for the menu bar.
enum PocketIcon {
    static func template(paused: Bool) -> NSImage {
        let size = NSSize(width: 18, height: 18)
        let image = NSImage(size: size, flipped: true) { rect in
            guard let ctx = NSGraphicsContext.current?.cgContext else { return false }
            let path = PocketShape().path(in: rect.insetBy(dx: 0.5, dy: 0.5)).cgPath
            ctx.addPath(path)
            ctx.setLineWidth(1.6)
            ctx.setLineCap(.round)
            ctx.setLineJoin(.round)
            if paused { ctx.setLineDash(phase: 0, lengths: [2.2, 1.8]) }
            ctx.setStrokeColor(NSColor.black.cgColor)
            ctx.strokePath()
            return true
        }
        image.isTemplate = true
        return image
    }
}

// MARK: Buttons

/// Buttons: primary (indigo), sun (kept for call sites; same as primary), ghost (secondary), danger, text.
struct PillButtonStyle: ButtonStyle {
    enum Kind { case primary, sun, ghost, danger, text }
    var kind: Kind = .ghost
    var square = false
    var big = false
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        let h: CGFloat = big ? 40 : 30
        let shape = RoundedRectangle(cornerRadius: big ? LP.radiusM : 7, style: .continuous)
        configuration.label
            .font(.system(size: big ? 14 : 13, weight: kind == .ghost ? .medium : .semibold))
            .labelStyle(PillLabelStyle())
            .lineLimit(1)
            .padding(.horizontal, square ? 0 : (kind == .text ? 6 : 12))
            .frame(minWidth: square ? h : nil, minHeight: h)
            .foregroundStyle(foreground)
            .background(background, in: shape)
            .overlay {
                if kind == .ghost { shape.strokeBorder(LP.line, lineWidth: LP.hairline) }
            }
            .overlay { if configuration.isPressed { shape.fill(Color.black.opacity(0.08)) } }
            .opacity(isEnabled ? 1 : 0.45)
            .animation(.easeOut(duration: 0.12), value: configuration.isPressed)
            .contentShape(shape)
    }

    private var foreground: Color {
        switch kind {
        case .primary: return LP.onPrimary
        case .sun: return LP.onPrimary
        case .ghost: return LP.ink
        case .danger: return .white
        case .text: return LP.primary
        }
    }

    private var background: Color {
        switch kind {
        case .primary: return LP.primary
        case .sun: return LP.primary
        case .ghost: return LP.surface
        case .danger: return LP.danger
        case .text: return .clear
        }
    }
}

private struct PillLabelStyle: LabelStyle {
    func makeBody(configuration: Configuration) -> some View {
        HStack(spacing: 6) {
            configuration.icon.font(.system(size: 12, weight: .medium))
            configuration.title
        }
    }
}

extension ButtonStyle where Self == PillButtonStyle {
    static var primaryPill: PillButtonStyle { PillButtonStyle(kind: .primary) }
    static var sunPill: PillButtonStyle { PillButtonStyle(kind: .sun) }
    static var ghostPill: PillButtonStyle { PillButtonStyle(kind: .ghost) }
    static var dangerPill: PillButtonStyle { PillButtonStyle(kind: .danger) }
    static var textPill: PillButtonStyle { PillButtonStyle(kind: .text) }
    static var squarePill: PillButtonStyle { PillButtonStyle(kind: .ghost, square: true) }
}

/// Square icon button with an accessibility label and tooltip.
struct IconButton: View {
    let symbol: String
    let label: LocalizedStringKey
    var tint: Color = LP.ink
    var filled = false
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(tint)
                .contentTransition(.symbolEffect(.replace))
        }
        .buttonStyle(.squarePill)
        .help(Text(label))
        .accessibilityLabel(Text(label))
    }
}

// MARK: Chips, cards, notes

struct ChipButton: View {
    let title: String
    let on: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Text(title)
                .font(.system(size: 12.5, weight: on ? .semibold : .medium))
                .padding(.horizontal, 11)
                .frame(minHeight: 26)
                .foregroundStyle(on ? LP.primary : LP.ink)
                .background(RoundedRectangle(cornerRadius: 7, style: .continuous).fill(on ? LP.primarySoft : LP.surface))
                .overlay(RoundedRectangle(cornerRadius: 7, style: .continuous).strokeBorder(on ? LP.primary.opacity(0.45) : LP.line, lineWidth: LP.hairline))
                .contentShape(RoundedRectangle(cornerRadius: 7))
        }
        .buttonStyle(.plain)
        .animation(LP.spring, value: on)
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}

/// Rounded surface card with an optional heading.
struct Card<Content: View>: View {
    var title: LocalizedStringKey?
    var padding: CGFloat = 12
    @ViewBuilder var content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let title { Text(title).font(.system(size: 13, weight: .semibold)).foregroundStyle(LP.ink) }
            content
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(padding)
        .background(LP.surface, in: RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line, lineWidth: LP.hairline))
    }
}

/// Tinted info strip ("History stays on this Mac…").
struct NoteBanner<Trailing: View>: View {
    let symbol: String
    var tint: Color = LP.sky
    let text: Text
    @ViewBuilder var trailing: Trailing

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: symbol).font(.system(size: 14, weight: .medium)).foregroundStyle(tint)
            // Wrap within the available width. (`fixedSize(vertical:)` here broke the whole window's
            // layout on screens without a ScrollView, e.g. Recently deleted.)
            text.font(.system(size: 13))
                .lineLimit(nil)
                .multilineTextAlignment(.leading)
                .frame(maxWidth: .infinity, alignment: .leading)
            trailing
        }
        .padding(.horizontal, 12).padding(.vertical, 10)
        .background(LP.surface2, in: RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous))
        .overlay(alignment: .leading) {
            UnevenRoundedRectangle(topLeadingRadius: LP.radiusM, bottomLeadingRadius: LP.radiusM, style: .continuous)
                .fill(tint).frame(width: 3)
        }
        .overlay(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).strokeBorder(LP.line, lineWidth: LP.hairline))
        .accessibilityElement(children: .contain)
    }
}

extension NoteBanner where Trailing == EmptyView {
    init(symbol: String, tint: Color = LP.sky, text: Text) {
        self.init(symbol: symbol, tint: tint, text: text) { EmptyView() }
    }
}

/// Coloured rounded square used as a collection dot.
struct CollectionDot: View {
    let color: Color
    var size: CGFloat = 10
    var body: some View {
        Circle()
            .fill(color)
            .frame(width: size * 0.85, height: size * 0.85)
            .frame(width: size, height: size)
            .accessibilityHidden(true)
    }
}

/// One-row screen header: title, a muted count ("All favorites   8 items"), an optional tag,
/// then the search box and the screen's buttons. When the window is too narrow for one row the
/// search box moves to a row of its own.
struct ScreenHeader<Accessory: View, Search: View, Trailing: View>: View {
    let title: String
    var count: String?
    @ViewBuilder var accessory: Accessory
    @ViewBuilder var search: Search
    @ViewBuilder var trailing: Trailing

    var body: some View {
        ViewThatFits(in: .horizontal) {
            row(searchWidth: 230)
            row(searchWidth: 170)
            VStack(alignment: .leading, spacing: 10) {
                row(searchWidth: nil)
                search
            }
            // Narrowest (the inspector dragged wide): the tag joins the search row.
            VStack(alignment: .leading, spacing: 10) {
                row(searchWidth: nil, showAccessory: false)
                HStack(spacing: 10) { accessory; search }
            }
        }
        .padding(.horizontal, 20)
        .padding(.top, 16)
        .padding(.bottom, 10)
    }

    private func row(searchWidth: CGFloat?, showAccessory: Bool = true) -> some View {
        HStack(alignment: .center, spacing: 10) {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Text(title)
                    .font(LP.display(22, .bold))
                    .tracking(-0.3)
                    .foregroundStyle(LP.ink)
                    .lineLimit(1)
                    .accessibilityAddTraits(.isHeader)
                if let count {
                    Text(count).font(.system(size: 13)).monospacedDigit().foregroundStyle(LP.muted).lineLimit(1).fixedSize()
                }
            }
            if showAccessory { accessory }
            Spacer(minLength: 8)
            if let searchWidth { search.frame(width: searchWidth) }
            trailing
        }
        .frame(minHeight: 30)
    }
}

extension ScreenHeader where Accessory == EmptyView, Search == EmptyView {
    init(title: String, count: String?, @ViewBuilder trailing: () -> Trailing) {
        self.init(title: title, count: count, accessory: { EmptyView() }, search: { EmptyView() }, trailing: trailing)
    }
}

/// Search box with the prototype's look; ⌘F focuses it.
struct SearchField: View {
    let prompt: LocalizedStringKey
    @Binding var text: String
    var focus: FocusState<Bool>.Binding

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass").foregroundStyle(LP.muted)
            TextField(prompt, text: $text)
                .textFieldStyle(.plain)
                .focused(focus)
                .accessibilityLabel(Text(prompt))
            if !text.isEmpty {
                Button { text = "" } label: { Image(systemName: "xmark.circle.fill").foregroundStyle(LP.muted) }
                    .buttonStyle(.plain)
                    .accessibilityLabel(Text("Clear search"))
            }
        }
        .padding(.horizontal, 10)
        .frame(minHeight: 30)
        .background(LP.surface2, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(focus.wrappedValue ? LP.primary : LP.line, lineWidth: focus.wrappedValue ? 1.5 : LP.hairline))
        .animation(.easeOut(duration: 0.15), value: focus.wrappedValue)
        .background {
            Button("") { focus.wrappedValue = true }.keyboardShortcut("f").opacity(0).accessibilityHidden(true)
        }
    }
}

/// Friendly empty state.
struct EmptyState: View {
    let title: LocalizedStringKey
    let message: LocalizedStringKey
    var symbol = "sparkles"

    var body: some View {
        VStack(spacing: 8) {
            Image(systemName: symbol).font(.system(size: 22, weight: .regular)).foregroundStyle(LP.muted)
                .frame(width: 52, height: 52)
                .background(LP.surface2, in: RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line, lineWidth: LP.hairline))
                .padding(.bottom, 6)
            Text(title).font(LP.display(15, .semibold)).foregroundStyle(LP.ink)
            Text(message).font(.system(size: 13)).foregroundStyle(LP.muted).multilineTextAlignment(.center)
        }
        .frame(maxWidth: 280)
        .padding(.vertical, 40)
        .frame(maxWidth: .infinity)
    }
}

// MARK: Star

/// History star: yellow burst when it turns on.
struct StarButton: View {
    let on: Bool
    let dimmed: Bool
    let burst: Bool
    /// Tooltip and accessibility label when on (History: "Remove from Favorites"); default "In Favorites".
    var onLabel: String? = nil
    let action: () -> Void
    @State private var hover = false

    var body: some View {
        Button(action: action) {
            Image(systemName: on ? "star.fill" : "star")
                .font(.system(size: 16, weight: .medium))
                .foregroundStyle(on ? LP.sun : LP.muted)
                .scaleEffect(burst ? 1.2 : 1)
                .animation(LP.pop, value: burst)
                .frame(width: 32, height: 32)
                .background(hover ? LP.surface2 : .clear, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                .animation(.easeOut(duration: 0.12), value: hover)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .opacity(dimmed ? 0.4 : 1)
        .onHover { hover = $0 }
        .help(on ? (onLabel.map { Text($0) } ?? Text("In Favorites")) : Text("Save to Favorites"))
        .accessibilityLabel(on ? (onLabel.map { Text($0) } ?? Text("In Favorites")) : Text("Save to Favorites"))
    }
}

// MARK: Trust

/// Quiet line that states the security model once ("End-to-end encrypted · No server").
struct TrustFootnote: View {
    var body: some View {
        Label {
            Text("End-to-end encrypted · No server")
        } icon: {
            Image(systemName: "lock.shield")
        }
        .font(.system(size: 11, weight: .medium))
        .foregroundStyle(LP.muted)
        .labelStyle(TrustLabelStyle())
        .accessibilityElement(children: .combine)
    }
}

private struct TrustLabelStyle: LabelStyle {
    func makeBody(configuration: Configuration) -> some View {
        HStack(spacing: 5) { configuration.icon; configuration.title }
    }
}

// MARK: Toast

struct ToastOverlay: View {
    let toasts: ToastCenter

    var body: some View {
        ZStack {
            if let t = toasts.current {
                HStack(spacing: 12) {
                    if let icon = icon(t.style) {
                        Image(systemName: icon).foregroundStyle(tint(t.style))
                    }
                    Text(t.message).font(.system(size: 13, weight: .medium)).fixedSize(horizontal: false, vertical: true)
                    if t.hasUndo {
                        Button("Undo") { ActivityLog.ui("Tapped Undo"); Task { await toasts.performUndo() } }
                            .buttonStyle(.plain)
                            .font(.system(size: 13, weight: .bold))
                            .foregroundStyle(LP.primaryOnInk)
                            .keyboardShortcut("z")
                    }
                }
                .foregroundStyle(LP.bg)
                .padding(.horizontal, 14).padding(.vertical, 10)
                .background(LP.ink, in: RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous))
                .shadow(color: .black.opacity(0.16), radius: 16, y: 6)
                .frame(maxWidth: 520)
                .id(t.id)
                .transition(.move(edge: .bottom).combined(with: .opacity))
                .accessibilityElement(children: .combine)
                .accessibilityAddTraits(.isStaticText)
                .onAppear { NSAccessibility.post(element: NSApp as Any, notification: .announcementRequested, userInfo: [.announcement: t.message, .priority: NSAccessibilityPriorityLevel.high.rawValue]) }
            }
        }
        .padding(.bottom, 18)
        .animation(.spring(response: 0.35, dampingFraction: 0.7), value: toasts.current?.id)
    }

    private func icon(_ s: ToastCenter.Style) -> String? {
        switch s {
        case .info: return nil
        case .success: return "checkmark.circle.fill"
        case .warning: return "exclamationmark.triangle.fill"
        case .error: return "xmark.octagon.fill"
        }
    }

    private func tint(_ s: ToastCenter.Style) -> Color {
        switch s {
        case .success: return Color(light: 0x4CC98F, dark: 0x167A4E)
        case .warning: return Color(light: 0xF0A847, dark: 0x9E5A00)
        case .error: return Color(light: 0xFF8BA3, dark: 0xC2385A)
        case .info: return LP.bg
        }
    }
}

// MARK: Layout helpers

/// Wrapping row layout for tags.
struct FlowLayout: Layout {
    var spacing: CGFloat = 6

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? .infinity
        var x: CGFloat = 0, y: CGFloat = 0, rowH: CGFloat = 0, maxX: CGFloat = 0
        for s in subviews {
            let size = s.sizeThatFits(.unspecified)
            if x > 0, x + size.width > width { x = 0; y += rowH + spacing; rowH = 0 }
            x += size.width + spacing
            rowH = max(rowH, size.height)
            maxX = max(maxX, x - spacing)
        }
        return CGSize(width: min(maxX, width), height: y + rowH)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var x = bounds.minX, y = bounds.minY, rowH: CGFloat = 0
        for s in subviews {
            let size = s.sizeThatFits(.unspecified)
            if x > bounds.minX, x + size.width > bounds.maxX { x = bounds.minX; y += rowH + spacing; rowH = 0 }
            s.place(at: CGPoint(x: x, y: y), proposal: ProposedViewSize(size))
            x += size.width + spacing
            rowH = max(rowH, size.height)
        }
    }
}

/// Gives SwiftUI buttons an `NSView` to anchor AppKit popovers (share picker).
final class AnchorBox {
    weak var view: NSView?
}

struct AnchorView: NSViewRepresentable {
    let box: AnchorBox
    func makeNSView(context: Context) -> NSView {
        let v = NSView()
        box.view = v
        return v
    }
    func updateNSView(_ nsView: NSView, context: Context) { box.view = nsView }
}

/// Share button that opens `NSSharingServicePicker` under itself.
struct ShareButton: View {
    let action: (NSView?) -> Void
    @State private var anchor = AnchorBox()

    var body: some View {
        IconButton(symbol: "square.and.arrow.up", label: "Share") { action(anchor.view) }
            .background(AnchorView(box: anchor))
    }
}
