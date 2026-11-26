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
                Image(systemName: "magnifyingglass").font(.system(size: 17, weight: .regular)).foregroundStyle(LP.muted)
                TextField("Search your favorites", text: $q.query)
                    .textFieldStyle(.plain)
                    .font(.system(size: 18))
                    .focused($focused)
                    .accessibilityLabel(Text("Search your favorites"))
                PocketMark(size: 22)
            }
            .padding(.horizontal, 6)
            .frame(height: 40)
            Divider().overlay(LP.line).padding(.horizontal, -14)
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
            Divider().overlay(LP.line).padding(.horizontal, -14)
            HStack(spacing: 10) {
                Text("↑ ↓ to move · Enter to copy · Esc to close").font(.system(size: 11.5)).foregroundStyle(LP.muted)
                Spacer()
                Button("Open FaveShare", action: onOpenApp).buttonStyle(.textPill).font(.system(size: 12))
            }
        }
        .padding(14)
        .frame(width: QuickPanelController.size.width, height: QuickPanelController.size.height)
        .background(LP.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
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
            Thumb(item: item, size: 34)
            VStack(alignment: .leading, spacing: 1) {
                Text(item.title).font(.system(size: 13.5, weight: .medium)).foregroundStyle(LP.ink).lineLimit(1)
                Text(item.subtitle).font(.system(size: 12)).foregroundStyle(LP.muted).lineLimit(1)
            }
            Spacer(minLength: 6)
            if on {
                Text("Enter")
                    .font(.system(size: 11, weight: .medium))
                    .foregroundStyle(LP.muted)
                    .padding(.horizontal, 6).padding(.vertical, 2)
                    .background(LP.surface, in: RoundedRectangle(cornerRadius: 4, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 4, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
            } else if item.pinned {
                Image(systemName: "pin.fill").font(.system(size: 9)).foregroundStyle(LP.muted)
            }
        }
        .padding(.horizontal, 8).padding(.vertical, 7)
        .background(on ? LP.primarySoft : .clear, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .contentShape(Rectangle())
        .animation(.easeOut(duration: 0.12), value: on)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}
