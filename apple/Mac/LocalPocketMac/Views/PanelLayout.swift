import SwiftUI
import AppKit
import LocalPocketKit
import LocalPocketUI

// MARK: List + inspector

/// List on the left, inspector on the right, with a divider the user can drag. The inspector's
/// width is remembered per screen; a double-click on the divider puts it back.
///
/// Both columns are always in the hierarchy: History relies on that (inserting or removing the
/// column on selection rebuilt its list and swallowed the next click).
struct InspectorSplit<Main: View, Side: View>: View {
    static var defaultWidth: CGFloat { 340 }
    static var minWidth: CGFloat { 300 }
    static var maxWidth: CGFloat { 640 }
    /// The list never gets narrower than this while the inspector is wider than its minimum.
    static var minMain: CGFloat { 440 }

    @AppStorage private var stored: Double
    @State private var dragBase: CGFloat?
    @State private var hovering = false
    private let main: Main
    private let side: Side

    init(storageKey: String, @ViewBuilder main: () -> Main, @ViewBuilder side: () -> Side) {
        _stored = AppStorage(wrappedValue: Double(Self.defaultWidth), storageKey)
        self.main = main()
        self.side = side()
    }

    var body: some View {
        GeometryReader { geo in
            let width = Self.clamp(CGFloat(stored), total: geo.size.width)
            HStack(spacing: 0) {
                main.frame(maxWidth: .infinity, maxHeight: .infinity)
                Rectangle()
                    .fill(hovering || dragBase != nil ? LP.primary.opacity(0.6) : LP.line)
                    .frame(width: 1)
                    .overlay { handle(current: width, total: geo.size.width) }
                    .zIndex(1)
                side
                    .frame(width: width)
                    .frame(maxHeight: .infinity)
                    .background(LP.bg)
            }
        }
    }

    /// Width the inspector gets in a detail area `total` points wide.
    static func clamp(_ wanted: CGFloat, total: CGFloat) -> CGFloat {
        min(maxWidth, max(minWidth, min(wanted, total - minMain)))
    }

    private func handle(current: CGFloat, total: CGFloat) -> some View {
        Color.clear
            .frame(width: 9)
            .contentShape(Rectangle())
            .onHover { inside in
                hovering = inside
                if inside { NSCursor.resizeLeftRight.push() } else { NSCursor.pop() }
            }
            .gesture(
                DragGesture(minimumDistance: 1, coordinateSpace: .global)
                    .onChanged { v in
                        let base = dragBase ?? current
                        dragBase = base
                        stored = Double(Self.clamp(base - v.translation.width, total: total))
                    }
                    .onEnded { _ in dragBase = nil }
            )
            .onTapGesture(count: 2) { stored = Double(Self.defaultWidth) }
            .accessibilityHidden(true)
    }
}

// MARK: Selection

extension View {
    /// Flat list row with the accent-wash selection (docs/design-direction.md: "a selection fill
    /// of accent at 12%") instead of the system highlight, which is grey when the list is not
    /// focused and a saturated accent when it is. Row text keeps its own colours.
    func lpListRow(selected: Bool, inset: CGFloat = 10) -> some View {
        listRowBackground(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .fill(selected ? LP.primarySoft : Color.clear)
                .padding(.horizontal, inset)
        )
    }
}

// MARK: Collections

/// A collection's glyph and the name shown next to it: the leading emoji when the name starts with
/// one ("🍲 Recipes" → 🍲 + "Recipes"), otherwise its first letter. It tells apart collections
/// that have the same colour.
enum CollectionGlyph {
    static func split(_ name: String) -> (glyph: String, title: String, emoji: Bool) {
        let trimmed = name.trimmingCharacters(in: .whitespaces)
        guard let first = trimmed.first else { return ("•", name, false) }
        if first.isEmojiGlyph {
            let rest = trimmed.dropFirst().trimmingCharacters(in: .whitespaces)
            return (String(first), rest.isEmpty ? trimmed : rest, true)
        }
        return (String(first).uppercased(), trimmed, false)
    }
}

extension Character {
    /// An emoji that draws as a picture (not a digit or a plain symbol).
    var isEmojiGlyph: Bool {
        guard let s = unicodeScalars.first else { return false }
        return s.properties.isEmojiPresentation || (s.properties.isEmoji && unicodeScalars.count > 1)
    }
}

/// Small tile with a collection's glyph in its colour.
struct CollectionBadge: View {
    let name: String
    let color: Color
    var size: CGFloat = 18

    var body: some View {
        let g = CollectionGlyph.split(name)
        RoundedRectangle(cornerRadius: size * 0.3, style: .continuous)
            .fill(color.opacity(g.emoji ? 0.10 : 0.16))
            .overlay {
                Text(g.glyph)
                    .font(.system(size: size * (g.emoji ? 0.62 : 0.58), weight: .semibold))
                    .foregroundStyle(color)
                    .minimumScaleFactor(0.6)
            }
            .frame(width: size, height: size)
            .accessibilityHidden(true)
    }
}

/// "Only me" / "Team" on a collection's header. Opens what it means and the one action that
/// changes it, so sharing is found without a right-click.
struct SharingTag: View {
    @Environment(AppEnvironment.self) private var env
    let collection: CollectionInfo
    @State private var open = false

    var body: some View {
        let team = collection.team
        Button { open = true } label: {
            HStack(spacing: 5) {
                Image(systemName: team ? "person.2.fill" : "lock.fill").font(.system(size: 10, weight: .medium))
                Text(team ? "Team" : "Only me")
                Image(systemName: "chevron.down").font(.system(size: 8, weight: .semibold)).opacity(0.7)
            }
            .font(.system(size: 12, weight: .medium))
            .foregroundStyle(team ? LP.primary : LP.ink)
            .padding(.horizontal, 9)
            .frame(height: 24)
            .background(Capsule().fill(team ? LP.primarySoft : LP.surface2))
            .overlay(Capsule().strokeBorder(team ? LP.primary.opacity(0.35) : LP.line, lineWidth: LP.hairline))
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .help(team ? Text("Shared with your team") : Text("Share with team"))
        .accessibilityIdentifier("collection.sharing")
        .popover(isPresented: $open, arrowEdge: .bottom) {
            VStack(alignment: .leading, spacing: 10) {
                Label {
                    Text(team ? "Team" : "Only me")
                } icon: {
                    Image(systemName: team ? "person.2.fill" : "lock.fill").foregroundStyle(team ? LP.primary : LP.muted)
                }
                .font(.system(size: 13, weight: .semibold))
                Text(team ? "Everyone in your team sees this collection and can add to it."
                          : "Only you see this collection, on your own devices.")
                    .font(.system(size: 12.5))
                    .foregroundStyle(LP.muted)
                    .fixedSize(horizontal: false, vertical: true)
                Button(team ? "Make Only me…" : "Share with team") {
                    open = false
                    Task { await env.library.toggleTeam(collection) }
                }
                .buttonStyle(PillButtonStyle(kind: team ? .ghost : .primary))
                .accessibilityIdentifier("collection.sharing.toggle")
            }
            .padding(14)
            .frame(width: 270, alignment: .leading)
        }
    }
}
