import SwiftUI
import LocalPocketKit
import LocalPocketUI

/// Content of the floating quick panel: search, results, key hints.
struct QuickPanelView: View {
    @Environment(AppEnvironment.self) private var env
    let onPick: (FavoriteSummary) -> Void
    let onClose: () -> Void
    let onOpenApp: () -> Void
    @FocusState private var focused: Bool

    var body: some View {
        @Bindable var q = env.quick
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                PocketMark(size: 26)
                HStack(spacing: 8) {
                    Image(systemName: "magnifyingglass").foregroundStyle(LP.muted)
                    TextField("Search your favorites", text: $q.query)
                        .textFieldStyle(.plain)
                        .font(.system(size: 16))
                        .focused($focused)
                        .accessibilityLabel(Text("Search your favorites"))
                }
                .padding(.horizontal, 12)
                .frame(height: 42)
                .background(LP.surface2, in: RoundedRectangle(cornerRadius: 13, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 13, style: .continuous).strokeBorder(LP.primary, lineWidth: 1.5))
            }
            ScrollViewReader { proxy in
                ScrollView {
                    VStack(spacing: 2) {
                        ForEach(Array(q.results.enumerated()), id: \.element.id) { i, item in
                            QuickRow(item: item, on: i == q.index)
                                .id(item.id)
                                .onTapGesture { onPick(item) }
                                .onHover { if $0 { q.index = i } }
                        }
                        if q.results.isEmpty {
                            EmptyState(title: "No match", message: "Try other words.", symbol: "magnifyingglass")
                        }
                    }
                }
                .onChange(of: q.index) { _, i in
                    if q.results.indices.contains(i) { proxy.scrollTo(q.results[i].id) }
                }
            }
            HStack(spacing: 10) {
                Text("↑ ↓ to move · Enter to copy · Esc to close").font(.system(size: 12)).foregroundStyle(LP.muted)
                Spacer()
                Button("Open LocalPocket", action: onOpenApp).buttonStyle(.textPill).font(.system(size: 12))
            }
        }
        .padding(14)
        .frame(width: QuickPanelController.size.width, height: QuickPanelController.size.height)
        .background(LP.surface, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 20, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
        .tint(LP.primary)
        .onAppear { focused = true }
        .onChange(of: q.presentation) { _, _ in focused = true }
    }
}

private struct QuickRow: View {
    let item: FavoriteSummary
    let on: Bool

    var body: some View {
        HStack(spacing: 10) {
            KindTile(item.kind, size: 34)
            VStack(alignment: .leading, spacing: 1) {
                Text(item.title).font(.system(size: 14, weight: .medium)).lineLimit(1)
                Text(item.subtitle).font(.system(size: 12)).foregroundStyle(LP.muted).lineLimit(1)
            }
            Spacer(minLength: 6)
            if on {
                Text("Enter")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(LP.muted)
                    .padding(.horizontal, 7).padding(.vertical, 3)
                    .background(LP.line.opacity(0.7), in: RoundedRectangle(cornerRadius: 6))
            } else if item.pinned {
                Image(systemName: "pin.fill").font(.system(size: 10)).foregroundStyle(LP.sun)
            }
        }
        .padding(.horizontal, 8).padding(.vertical, 7)
        .background(on ? LP.primary.opacity(0.12) : .clear, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .contentShape(Rectangle())
        .animation(.easeOut(duration: 0.12), value: on)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}
