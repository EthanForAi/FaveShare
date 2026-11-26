import SwiftUI
import LocalPocketKit
import LocalPocketUI

/// Favorites list (search, type chips, paged rows, multi-select) with the detail panel on the right.
struct FavoritesScreen: View {
    @Environment(AppEnvironment.self) private var env
    @FocusState private var searchFocused: Bool

    var body: some View {
        @Bindable var lib = env.library
        HStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 0) {
                ScreenHeader(title: lib.title, count: countText) {
                    Button { Task { await lib.importWithPicker() } } label: { Label("Add files", systemImage: "doc.badge.plus") }
                        .buttonStyle(.ghostPill)
                        .help(Text("Choose files to save (⌘O). You can also drop files on the window."))
                    Button { lib.showNewFavorite = true } label: { Label("New", systemImage: "plus") }
                        .buttonStyle(.sunPill)
                        .help(Text("New text or link (⌘N)"))
                }
                SearchField(prompt: "Search titles, text, tags", text: $lib.search, focus: $searchFocused)
                    .padding(.horizontal, 18)
                HStack(spacing: 6) {
                    ForEach(KindFilter.allCases, id: \.self) { f in
                        ChipButton(title: f.title, on: lib.kindFilter == f) { lib.kindFilter = f }
                    }
                }
                .padding(.horizontal, 18)
                .padding(.top, 10)
                .padding(.bottom, 6)
                list
            }
            .frame(minWidth: 340, maxWidth: .infinity)
            Divider()
            sidePanel
                .frame(width: 330)
                .frame(maxHeight: .infinity)
                .background(LP.surface2)
        }
    }

    private var countText: String {
        let n = env.library.items.count
        let more = env.library.hasMore ? "+" : ""
        return n == 1 ? String(localized: "1 item") : String(localized: "\(n)\(more) items")
    }

    @ViewBuilder private var list: some View {
        @Bindable var lib = env.library
        if lib.items.isEmpty {
            if lib.search.isEmpty && lib.kindFilter == .all {
                EmptyState(title: "Nothing here yet", message: "Star something in History, drop a file here, or make a new favorite.", symbol: "tray")
            } else {
                EmptyState(title: "No matches", message: "Try other words, or another type filter.", symbol: "magnifyingglass")
            }
            Spacer()
        } else {
            List(selection: $lib.selection) {
                ForEach(lib.items) { item in
                    FavoriteRow(item: item,
                                fresh: lib.freshIds.contains(item.id),
                                progress: lib.transfers[item.id])
                        .tag(item.id)
                        .onAppear {
                            lib.prefetchFile(item)
                            if item.id == lib.items.last?.id { Task { await lib.loadMore() } }
                        }
                        // List-native drag source: `.onDrag` takes the mouse-down on the row's icon and
                        // text, so clicking there didn't select the row (only empty space did).
                        .itemProvider { lib.dragProvider(for: item) }
                }
            }
            .listStyle(.inset)
            .scrollContentBackground(.hidden)
            .environment(\.defaultMinListRowHeight, 54)
            .contextMenu(forSelectionType: String.self) { ids in
                FavoriteMenu(ids: Array(ids))
            } primaryAction: { ids in
                Task { await lib.copy(ids: Array(ids)) }
            }
            .onDeleteCommand { lib.requestDelete(ids: Array(lib.selection)) }
            .onCopyCommand {
                Task { await lib.copy(ids: Array(lib.selection)) }
                return []
            }
            .accessibilityLabel(Text("Favorites"))
        }
    }

    @ViewBuilder private var sidePanel: some View {
        let lib = env.library
        if lib.selection.count > 1 {
            BulkPanel(ids: Array(lib.selection))
        } else if let d = lib.detail {
            FavoriteDetailPanel(detail: d)
                .id(d.id)
                .transition(.opacity.combined(with: .offset(y: 8)))
        } else {
            EmptyState(title: "Pick a favorite", message: "Select a favorite to see it here.", symbol: "hand.point.left")
                .frame(maxHeight: .infinity)
        }
    }
}

/// One favorite row: type tile, title + pin, subtitle, delivery badge.
struct FavoriteRow: View {
    let item: FavoriteSummary
    let fresh: Bool
    let progress: Double?

    var body: some View {
        HStack(spacing: 12) {
            Thumb(item: item)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(item.title).font(.system(size: 14, weight: .semibold)).lineLimit(1).truncationMode(.tail)
                    if item.pinned {
                        Image(systemName: "pin.fill").font(.system(size: 10, weight: .bold)).foregroundStyle(LP.sun)
                            .rotationEffect(.degrees(35))
                            .accessibilityLabel(Text("Pinned"))
                    }
                }
                Text(item.subtitle).font(.system(size: 12.5)).foregroundStyle(LP.muted).lineLimit(1)
            }
            Spacer(minLength: 6)
            if let progress {
                ProgressView(value: progress).progressViewStyle(.circular).controlSize(.small)
                    .accessibilityLabel(Text("Receiving, \(Int(progress * 100)) percent"))
            } else {
                DeliveryBadge(item.delivery, localState: item.localState, byteSize: item.byteSize)
            }
        }
        .padding(.vertical, 5)
        .padding(.horizontal, 2)
        .background {
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .fill(LP.sun.opacity(fresh ? 0.28 : 0))
                .padding(-4)
        }
        .scaleEffect(fresh ? 1.02 : 1)
        .animation(.spring(response: 0.45, dampingFraction: 0.55), value: fresh)
        .accessibilityElement(children: .combine)
        .accessibilityHint(Text("Return copies it. Drag it into any app."))
    }
}

/// Thumbnail when the core has one (loaded off the main thread), otherwise the type tile.
struct Thumb: View {
    let item: FavoriteSummary
    var size: CGFloat = 40
    @State private var image: NSImage?

    var body: some View {
        Group {
            if let image = image ?? item.thumbnailURL.flatMap({ ImageLoader.shared.cached($0) }) {
                if item.kind == .image || item.kind == .video {
                    Image(nsImage: image).resizable().scaledToFill()
                        .frame(width: size, height: size)
                        .clipShape(RoundedRectangle(cornerRadius: size * 0.32, style: .continuous))
                        .accessibilityLabel(Text(item.kind.localizedName))
                } else {
                    // Documents: show the whole page (QuickLook thumbnails are tall or square).
                    Image(nsImage: image).resizable().scaledToFit()
                        .padding(3)
                        .frame(width: size, height: size)
                        .background(LP.surface2, in: RoundedRectangle(cornerRadius: size * 0.32, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: size * 0.32, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
                        .accessibilityLabel(Text(item.kind.localizedName))
                }
            } else {
                KindTile(item.kind, size: size)
            }
        }
        .task(id: item.thumbnailURL) {
            image = nil
            if let url = item.thumbnailURL { image = await ImageLoader.shared.image(at: url) }
        }
    }
}

/// Context menu for one or more selected favorites.
struct FavoriteMenu: View {
    @Environment(AppEnvironment.self) private var env
    let ids: [String]

    var body: some View {
        let lib = env.library
        Button(ids.count > 1 ? "Copy \(ids.count) Items" : "Copy") { Task { await lib.copy(ids: ids) } }
        if ids.count == 1, let item = lib.items.first(where: { $0.id == ids[0] }) {
            Button(item.pinned ? "Unpin" : "Pin to Top") { Task { await lib.togglePin(id: item.id) } }
        }
        Menu("Move to") {
            Button("Unsorted") { Task { await lib.move(ids: ids, to: nil) } }
            Divider()
            ForEach(lib.collections) { c in
                Button(c.name) { Task { await lib.move(ids: ids, to: c.id) } }
            }
        }
        Divider()
        Button("Delete…", role: .destructive) { lib.requestDelete(ids: ids) }
    }
}

/// Shown when several favorites are selected: move, share, delete.
struct BulkPanel: View {
    @Environment(AppEnvironment.self) private var env
    let ids: [String]
    @State private var anchor = AnchorBox()

    var body: some View {
        let lib = env.library
        VStack(alignment: .leading, spacing: 14) {
            ZStack {
                ForEach(Array(ids.prefix(3).enumerated()), id: \.offset) { i, id in
                    let kind = lib.items.first { $0.id == id }?.kind ?? .text
                    KindTile(kind, size: 52)
                        .rotationEffect(.degrees(Double(i - 1) * 9))
                        .offset(x: CGFloat(i - 1) * 22)
                }
            }
            .frame(maxWidth: .infinity)
            .padding(.vertical, 18)
            Text("\(ids.count) favorites selected").font(LP.display(19, .bold))
            Text("Move, share or delete them together.").font(.system(size: 13)).foregroundStyle(LP.muted)
            HStack(spacing: 6) {
                Button { Task { await lib.copy(ids: ids) } } label: { Label("Copy", systemImage: "doc.on.doc") }.buttonStyle(.primaryPill)
                Button { Task { await lib.share(ids: ids, from: anchor.view) } } label: { Label("Share", systemImage: "square.and.arrow.up") }
                    .buttonStyle(.ghostPill)
                    .background(AnchorView(box: anchor))
                Button { lib.requestDelete(ids: ids) } label: { Label("Delete", systemImage: "trash") }
                    .buttonStyle(.ghostPill)
                    .foregroundStyle(LP.danger)
            }
            Card(title: "Move to") {
                Menu {
                    Button("Unsorted") { Task { await lib.move(ids: ids, to: nil) } }
                    Divider()
                    ForEach(lib.collections) { c in Button(c.name) { Task { await lib.move(ids: ids, to: c.id) } } }
                } label: {
                    Text("Choose a collection")
                }
                .menuStyle(.borderlessButton)
            }
            Spacer()
        }
        .padding(16)
    }
}
