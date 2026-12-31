import SwiftUI
import LocalPocketKit
import LocalPocketUI

/// Favorites list (search, type chips, paged rows, multi-select) with the detail panel on the right.
struct FavoritesScreen: View {
    @Environment(AppEnvironment.self) private var env
    @FocusState private var searchFocused: Bool

    var body: some View {
        @Bindable var lib = env.library
        InspectorSplit(storageKey: "favorites.inspectorWidth") {
            VStack(alignment: .leading, spacing: 0) {
                ScreenHeader(title: lib.title, count: countText) {
                    sharingTag
                } search: {
                    SearchField(prompt: "Search titles, text, tags", text: $lib.search, focus: $searchFocused)
                } trailing: {
                    Button { ActivityLog.ui("Tapped Add files"); Task { await lib.importWithPicker() } } label: { Label("Add files", systemImage: "doc.badge.plus") }
                        .buttonStyle(.ghostPill)
                        .help(Text("Choose files to save (⌘O). You can also drop files on the window."))
                    Button { ActivityLog.ui("Tapped New"); lib.showNewFavorite = true } label: { Label("New", systemImage: "plus") }
                        .buttonStyle(.sunPill)
                        .help(Text("New text or link (⌘N)"))
                }
                HStack(spacing: 6) {
                    ForEach(KindFilter.allCases, id: \.self) { f in
                        ChipButton(title: f.title, on: lib.kindFilter == f) { lib.kindFilter = f }
                    }
                }
                .padding(.horizontal, 20)
                .padding(.bottom, 8)
                list
            }
        } side: {
            sidePanel
        }
    }

    /// "Only me" / "Team" next to a collection's title (only with a group: before that there is
    /// no one to share with).
    @ViewBuilder private var sharingTag: some View {
        let lib = env.library
        if case .collection(let id) = lib.sidebar, env.status.group.hasGroup,
           let c = lib.collections.first(where: { $0.id == id }) {
            SharingTag(collection: c)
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
            // Outside a collection each row names its collection (and whether the team sees it).
            let named = lib.currentCollectionId == nil
                ? Dictionary(lib.collections.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a }) : [:]
            let showOnlyHere = !env.status.otherDevices.isEmpty
            List(selection: $lib.selection) {
                ForEach(lib.items) { item in
                    FavoriteRow(item: item,
                                fresh: lib.freshIds.contains(item.id),
                                progress: lib.transfers[item.id],
                                collection: item.collectionId.flatMap { named[$0] },
                                showOnlyHere: showOnlyHere)
                        .tag(item.id)
                        .lpListRow(selected: lib.selection.contains(item.id))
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
                Task { await lib.primaryAction(ids: Array(ids)) }
            }
            .onDeleteCommand { if lib.expandedDetail == nil { lib.requestDelete(ids: Array(lib.selection)) } }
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
        } else if !lib.items.isEmpty {
            EmptyState(title: "Pick a favorite", message: "Select a favorite to see it here.", symbol: "hand.point.left")
                .frame(maxHeight: .infinity)
        } else {
            // Nothing to pick from: the list's own empty state says what to do.
            Color.clear
        }
    }
}

/// One favorite row: thumbnail, title + pin, one line of metadata, then a status only when
/// something needs attention (not "Synced" on every row) and the date.
struct FavoriteRow: View {
    let item: FavoriteSummary
    let fresh: Bool
    let progress: Double?
    /// The collection to name in the metadata line (All, Unsorted); nil inside a collection.
    var collection: CollectionInfo?
    /// "Only here" is worth saying only when there is another device it could be on.
    var showOnlyHere = false

    /// A status earns its place only when it is not the normal one.
    static func showsBadge(_ item: FavoriteSummary, showOnlyHere: Bool) -> Bool {
        if item.localState == .remote || item.localState == .downloading { return true }
        switch item.delivery {
        case .synced: return false
        case .onlyHere: return showOnlyHere
        case .sending, .waiting, .conflict: return true
        }
    }

    var body: some View {
        HStack(spacing: 12) {
            Thumb(item: item)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(item.title).font(.system(size: 13.5, weight: .medium)).foregroundStyle(LP.ink).lineLimit(1).truncationMode(.tail)
                    if item.pinned {
                        Image(systemName: "pin.fill").font(.system(size: 9, weight: .semibold)).foregroundStyle(LP.muted)
                            .accessibilityLabel(Text("Pinned"))
                    }
                }
                HStack(spacing: 5) {
                    if let collection {
                        CollectionDot(color: LP.collectionColor(collection.colorIndex), size: 7)
                        Text(collection.name).lineLimit(1).fixedSize()
                        if collection.team {
                            Image(systemName: "person.2.fill").font(.system(size: 9))
                                .help(Text("Shared with your team"))
                                .accessibilityLabel(Text("Shared with your team"))
                        }
                        Text(verbatim: "·").accessibilityHidden(true)
                    }
                    Text(Fmt.rowDetail(item)).lineLimit(1).truncationMode(.tail)
                }
                .font(.system(size: 12))
                .foregroundStyle(LP.muted)
            }
            Spacer(minLength: 6)
            if let progress {
                ProgressView(value: progress).progressViewStyle(.circular).controlSize(.small)
                    .accessibilityLabel(Text("Receiving, \(Int(progress * 100)) percent"))
            } else {
                if Self.showsBadge(item, showOnlyHere: showOnlyHere) {
                    DeliveryBadge(item.delivery, localState: item.localState, byteSize: item.byteSize)
                }
                Text(Fmt.rowDate(item.updatedAt))
                    .font(.system(size: 11.5).monospacedDigit())
                    .foregroundStyle(LP.muted)
                    .lineLimit(1)
                    .fixedSize()
            }
        }
        .padding(.vertical, 5)
        .padding(.horizontal, 2)
        .background {
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .fill(LP.primary.opacity(fresh ? 0.12 : 0))
                .padding(-4)
        }
        .animation(.easeOut(duration: 0.4), value: fresh)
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
                        .clipShape(RoundedRectangle(cornerRadius: size * 0.24, style: .continuous))
                        .accessibilityLabel(Text(item.kind.localizedName))
                } else {
                    // Documents: show the whole page (QuickLook thumbnails are tall or square).
                    Image(nsImage: image).resizable().scaledToFit()
                        .padding(3)
                        .frame(width: size, height: size)
                        .background(LP.surface2, in: RoundedRectangle(cornerRadius: size * 0.24, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: size * 0.24, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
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
        if ids.contains(where: { id in lib.items.first { $0.id == id }.map { !$0.kind.isTextual && $0.localState == .local } ?? false }) {
            Button("Show in Finder") { ActivityLog.ui("Tapped Show in Finder"); Task { await lib.showInFinder(ids: ids) } }
        }
        Menu("Move to") {
            Button("Unsorted") { ActivityLog.ui("Tapped Unsorted"); Task { await lib.move(ids: ids, to: nil) } }
            Divider()
            ForEach(lib.collections) { c in
                Button { Task { await lib.move(ids: ids, to: c.id) } } label: { CollectionPickLabel(collection: c) }
            }
        }
        Divider()
        Button("Delete…", role: .destructive) { ActivityLog.ui("Tapped Delete…"); lib.requestDelete(ids: ids) }
    }
}

/// A collection in a "Move to" or "Save to collection" picker: Team ones with the team symbol.
struct CollectionPickLabel: View {
    let collection: CollectionInfo
    var body: some View {
        if collection.team { Label(collection.name, systemImage: "person.2.fill") } else { Text(collection.name) }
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
                        .offset(x: CGFloat(i - 1) * 18, y: CGFloat(i - 1) * -4)
                }
            }
            .frame(maxWidth: .infinity)
            .padding(.vertical, 18)
            Text("\(ids.count) favorites selected").font(LP.display(17, .semibold))
            Text("Move, share or delete them together.").font(.system(size: 13)).foregroundStyle(LP.muted)
            HStack(spacing: 6) {
                Button { ActivityLog.ui("Tapped Copy"); Task { await lib.copy(ids: ids) } } label: { Label("Copy", systemImage: "doc.on.doc") }.buttonStyle(.primaryPill)
                Button { ActivityLog.ui("Tapped Share"); Task { await lib.share(ids: ids, from: anchor.view) } } label: { Label("Share", systemImage: "square.and.arrow.up") }
                    .buttonStyle(.ghostPill)
                    .background(AnchorView(box: anchor))
                Button { ActivityLog.ui("Tapped Delete"); lib.requestDelete(ids: ids) } label: { Label("Delete", systemImage: "trash") }
                    .buttonStyle(.ghostPill)
                    .foregroundStyle(LP.danger)
            }
            Card(title: "Move to") {
                Menu {
                    Button("Unsorted") { ActivityLog.ui("Tapped Unsorted"); Task { await lib.move(ids: ids, to: nil) } }
                    Divider()
                    ForEach(lib.collections) { c in Button { Task { await lib.move(ids: ids, to: c.id) } } label: { CollectionPickLabel(collection: c) } }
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
