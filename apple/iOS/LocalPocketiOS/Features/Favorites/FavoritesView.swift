import SwiftUI
import LocalPocketKit
import LocalPocketUI

/// Favorites tab: large title, sync pill, search, collection chips, rows, pull to sync, + button.
struct FavoritesView: View {
    @Environment(AppModel.self) private var model
    @State private var query = ""
    @State private var scope: Scope = .all
    @State private var kind: KindFilter = .all
    @State private var items: [FavoriteSummary] = []
    @State private var loaded = false
    @State private var pendingDelete: FavoriteSummary?
    /// A favorite whose file is not here yet, shared from its row menu: explain and offer Download.
    @State private var blockedShare: FavoriteDetail?

    /// Team collection waiting for "Make Only me" confirmation.
    @State private var unsharing: CollectionInfo?
    /// "New collection" name prompt.
    @State private var naming = false
    @State private var newName = ""
    /// Which collection chip is selected.
    enum Scope: Hashable {
        case all, unsorted, collection(String)
        var collectionId: String? { if case .collection(let id) = self { return id } else { return nil } }
    }

    private struct LoadKey: Equatable { var q: String; var s: Scope; var k: KindFilter; var v: Int }

    var body: some View {
        @Bindable var model = model
        NavigationStack(path: $model.favoritesPath) {
            List {
                VStack(spacing: 12) {
                    ScreenHeader(title: "Favorites") {
                        SyncPill()
                        kindMenu
                    }
                    SearchField(text: $query)
                }
                .listRowInsets(EdgeInsets(top: 0, leading: 16, bottom: 6, trailing: 16))
                .listRowBackground(Color.clear)
                .listRowSeparator(.hidden)
                chips
                    .listRowInsets(EdgeInsets(top: 2, leading: 0, bottom: 6, trailing: 0))
                    .listRowBackground(Color.clear)
                    .listRowSeparator(.hidden)
                if items.isEmpty && loaded {
                    emptyState.listRowBackground(Color.clear).listRowSeparator(.hidden)
                }
                ForEach(Array(items.enumerated()), id: \.element.id) { i, f in
                    Button { model.favoritesPath.append(f.id) } label: {
                        FavoriteRow(item: f, progress: model.transfers[f.id], fresh: model.arrived.contains(f.id))
                    }
                    .buttonStyle(PressScaleStyle(scale: 0.98))
                    .contextMenu {
                        Button { share(f) } label: { Label("Share", systemImage: "square.and.arrow.up") }
                            .accessibilityIdentifier("favorite.share")
                        if !MoveTo.entries(model.collections, current: f.collectionId).isEmpty {
                            Menu { MoveToItems(item: f) } label: { Label("Move to", systemImage: "folder") }
                                .accessibilityIdentifier("favorite.moveTo")
                        }
                    }
                    .listRowInsets(EdgeInsets(top: 3, leading: 16, bottom: 3, trailing: 16))
                    .listRowBackground(Color.clear)
                    .listRowSeparator(.hidden)
                    .swipeActions(edge: .leading) {
                        Button { Task { await model.setPinned(f.id, !f.pinned) } } label: {
                            Label(f.pinned ? "Unpin" : "Pin", systemImage: f.pinned ? "pin.slash" : "pin")
                        }.tint(LP.primary)
                    }
                    .swipeActions(edge: .trailing) {
                        Button { ActivityLog.ui("Tapped Delete"); pendingDelete = f } label: { Label("Delete", systemImage: "trash") }.tint(LP.danger)
                    }
                    .modifier(StaggeredAppear(index: i))
                    .accessibilityIdentifier("favorite.row.\(f.id)")
                }
                Color.clear.frame(height: 76).listRowBackground(Color.clear).listRowSeparator(.hidden)
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .background(LP.bg)
            .navigationTitle("Favorites")
            .keyboardDismissal()
            .toolbar(.hidden, for: .navigationBar)
            .refreshable { await model.syncNow() }
            .navigationDestination(for: String.self) { FavoriteDetailView(id: $0).logScreen("Favorite detail \(ActivityLog.short($0))") }
            .overlay(alignment: .bottomTrailing) { AddButton { if model.requirePaid() { model.showAddSheet = true } } }
            .task(id: LoadKey(q: query, s: scope, k: kind, v: model.libraryVersion)) { await load() }
            .onChange(of: model.collections) { _, cs in
                // The selected collection was deleted (here or on another device).
                if let id = scope.collectionId, !cs.contains(where: { $0.id == id }) { scope = .all }
            }
            .sheet(isPresented: $model.showAddSheet) { AddSheet(defaultCollection: scope.collectionId) }
            .sheet(item: $blockedShare) { BlockedShareSheet(detail: $0).logScreen("Share blocked sheet") }
            .sheet(item: $pendingDelete) { f in
                DeleteConfirmSheet(title: f.title, members: model.myOtherDevices) { Task { await model.delete(id: f.id, title: f.title) } }
                    .logScreen("Delete confirm sheet")
            }
            .alert("New collection", isPresented: $naming) {
                TextField("Name", text: $newName)
                    .accessibilityIdentifier("collection.newName")
                Button("Cancel", role: .cancel) { ActivityLog.ui("Tapped Cancel"); newName = "" }
                Button("Create") { ActivityLog.ui("Tapped Create");
                    let name = newName
                    newName = ""
                    Task {
                        if let id = await model.createCollection(named: name) { select(.collection(id)) }
                    }
                }
            } message: {
                Text("It starts as Only me. Press and hold it to share it with your team.")
            }
            .confirmationDialog(Text("Stop sharing “\(unsharing?.name ?? "")” with your team?"),
                                isPresented: Binding(get: { unsharing != nil }, set: { if !$0 { unsharing = nil } }),
                                titleVisibility: .visible, presenting: unsharing) { c in
                Button("Make Only me", role: .destructive) { ActivityLog.ui("Tapped Make Only me"); Task { await model.setCollectionTeam(c, team: false) } }
            } message: { _ in
                Text("Teammates' devices remove it and its favorites, including ones they added. Copies they already saved elsewhere can't be taken back.")
            }
        }
    }

    /// Row menu › Share: the same share sheet as the favorite's screen.
    private func share(_ f: FavoriteSummary) {
        ActivityLog.ui("Tapped Share (row)")
        Task {
            do {
                let d = try await model.core.favorite(id: f.id)
                if !(await FavoriteDetailView.share(d, model: model)) { blockedShare = d }
            } catch { model.showError(error) }
        }
    }

    private func load() async {
        // Debounce typing.
        if !query.isEmpty { try? await Task.sleep(for: .milliseconds(150)) }
        guard !Task.isCancelled else { return }
        let q = FavoriteQuery(text: query, collectionId: scope.collectionId, kind: kind, unsortedOnly: scope == .unsorted)
        if let r = try? await model.core.favorites(q) {
            withAnimation(LP.spring) { items = r }
        }
        loaded = true
    }

    private var chips: some View {
        ScrollViewReader { proxy in
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                Chip(title: String(localized: "All"), count: model.counts?.all, selected: scope == .all) { select(.all) }
                    .accessibilityIdentifier("chip.all")
                ForEach(model.collections) { c in
                    collectionChip(c).id(c.id)
                }
                // Unsorted shows only when something is in it (or it is selected).
                if (model.counts?.unsorted ?? 0) > 0 || scope == .unsorted {
                    Chip(title: String(localized: "Unsorted"), color: LP.muted, count: model.counts?.unsorted, selected: scope == .unsorted) { select(.unsorted) }
                        .accessibilityIdentifier("chip.unsorted")
                }
                Button { naming = true } label: {
                    Label("New collection", systemImage: "plus")
                        .labelStyle(.iconOnly)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(LP.primary)
                        .frame(width: 40, height: 36)
                        .background(Capsule().strokeBorder(LP.primary.opacity(0.35), style: StrokeStyle(lineWidth: 1.5, dash: [4, 3])))
                }
                .buttonStyle(PressScaleStyle(scale: 0.94))
                .accessibilityIdentifier("chip.newCollection")
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 2)
        }
        .onChange(of: scope) {
            // Keep the selected chip in view (a new collection is added at the end).
            if let id = scope.collectionId { withAnimation(LP.spring) { proxy.scrollTo(id, anchor: .center) } }
        }
        }
    }

    /// Tap selects the collection; in a group, press and hold shares it or makes it Only me.
    @ViewBuilder private func collectionChip(_ c: CollectionInfo) -> some View {
        let color = LP.collectionColor(c.colorIndex)
        let count = model.counts?.byCollection[c.id] ?? c.count
        let selected = scope == .collection(c.id)
        if model.groupState?.hasGroup == true {
            MenuChip(title: c.name, color: color, count: count, team: c.team, selected: selected) { select(.collection(c.id)) } items: {
                // The open menu covers the chip, so it says which collection it is for.
                Section(c.name) {
                    if c.team {
                        Button(role: .destructive) { ActivityLog.ui("Tapped Make Only me…"); unsharing = c } label: { Label("Make Only me…", systemImage: "lock.fill") }
                    } else {
                        Button { Task { await model.setCollectionTeam(c, team: true) } } label: {
                            Label("Share with team", systemImage: "person.2.fill")
                        }
                    }
                }
            }
        } else {
            Chip(title: c.name, color: color, count: count, team: c.team, selected: selected) { select(.collection(c.id)) }
        }
    }

    private func select(_ s: Scope) {
        withAnimation(LP.spring) { scope = (scope == s && s != .all) ? .all : s }
    }

    private var kindMenu: some View {
        Menu {
            Picker("Type", selection: $kind) {
                Text("All types").tag(KindFilter.all)
                Text("Text").tag(KindFilter.text)
                Text("Links").tag(KindFilter.links)
                Text("Images").tag(KindFilter.images)
                Text("Files and videos").tag(KindFilter.files)
            }
        } label: {
            Image(systemName: kind == .all ? "line.3.horizontal.decrease.circle" : "line.3.horizontal.decrease.circle.fill")
                .font(.title2.weight(.regular))
                .foregroundStyle(kind == .all ? LP.muted : LP.primary)
                .frame(minWidth: 44, minHeight: 44)
        }
        .accessibilityLabel("Filter by type")
    }

    private var emptyState: some View {
        VStack(spacing: 6) {
            Image(systemName: query.isEmpty ? "star.square.on.square" : "magnifyingglass")
                .font(.title2.weight(.regular)).foregroundStyle(LP.muted)
                .frame(width: 60, height: 60)
                .background(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).fill(LP.surface))
                .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
                .padding(.bottom, 8)
            Text(query.isEmpty ? "No favorites here" : "Nothing matches “\(query)”")
                .font(.headline).foregroundStyle(LP.ink)
            Text(query.isEmpty ? "Tap + to add one." : "Try another word, or search all collections.")
                .font(.subheadline).foregroundStyle(LP.muted).multilineTextAlignment(.center)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 40)
    }
}

/// One favorite in the list.
struct FavoriteRow: View {
    let item: FavoriteSummary
    var progress: Double?
    var fresh = false

    var body: some View {
        HStack(spacing: 12) {
            ItemThumb(kind: item.kind, url: item.thumbnailURL)
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 5) {
                    Text(item.title).font(.body.weight(.medium)).foregroundStyle(LP.ink).lineLimit(1)
                    if item.pinned {
                        Image(systemName: "pin.fill").font(.caption2).foregroundStyle(LP.muted)
                            .accessibilityLabel("Pinned")
                    }
                }
                Text(item.subtitle).font(.footnote).foregroundStyle(LP.muted).lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if let progress {
                ProgressView(value: progress).progressViewStyle(.circular).tint(LP.primary)
                    .accessibilityLabel("Downloading")
            } else {
                DeliveryBadge(item.delivery, localState: item.localState, byteSize: item.byteSize)
            }
        }
        .padding(12)
        .background(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).fill(fresh ? LP.primarySoft : LP.surface))
        .overlay(
            RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous)
                .strokeBorder(fresh ? LP.primary.opacity(0.5) : LP.line, lineWidth: 1)
        )
        .animation(.easeOut(duration: 0.4), value: fresh)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
        .accessibilityHint("Opens details")
    }
}

/// The floating + button.
struct AddButton: View {
    let action: () -> Void
    var body: some View {
        Button(action: action) {
            Image(systemName: "plus")
                .font(.system(size: 22, weight: .semibold))
                .foregroundStyle(LP.onPrimary)
                .frame(width: 56, height: 56)
                .background(RoundedRectangle(cornerRadius: 18, style: .continuous).fill(LP.primary))
                .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).strokeBorder(.white.opacity(0.14), lineWidth: 1))
                .shadow(color: .black.opacity(0.18), radius: 12, y: 6)
        }
        .buttonStyle(PressScaleStyle(scale: 0.95))
        .padding(.trailing, 18)
        .padding(.bottom, 14)
        .accessibilityLabel("Add to Favorites")
        .accessibilityIdentifier("fab.add")
    }
}

/// "Synced" / "Off Wi-Fi" pill shown next to the title.
struct SyncPill: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        let (text, tint) = state
        StatusPill(text, tint: tint)
            .animation(LP.spring, value: text)
            .accessibilityLabel(Text("Sync status: \(text)"))
            .accessibilityIdentifier("sync.pill")
    }

    private var state: (String, Color) {
        Self.state(status: model.syncStatus, networkAllowed: model.coordinator.networkAllowed,
                   entitled: model.coordinator.syncEntitled, members: model.groupState?.members ?? [])
    }

    /// The pill's text and tint. Sync is off either for the network or because no subscription
    /// covers it: the latter is "Sync paused", never "Off Wi-Fi" (the phone may well be on Wi-Fi).
    /// `.offline` means on the network with every other device away, so it names them as away.
    static func state(status s: SyncStatus, networkAllowed: Bool, entitled: Bool, members: [DeviceInfo]) -> (String, Color) {
        if !entitled { return (String(localized: "Sync paused"), LP.muted) }
        if !networkAllowed { return (String(localized: "Off Wi-Fi"), LP.tang) }
        switch s.phase {
        case .noGroup: return (String(localized: "Not paired"), LP.muted)
        case .paused: return (String(localized: "Paused"), LP.muted)
        case .waitingForWiFi: return (String(localized: "Off Wi-Fi"), LP.tang)
        case .offline: return (PeerWording.awayLabel(members), LP.muted)
        case .syncing: return (String(localized: "Syncing…"), LP.primary)
        case .idle:
            if s.totalPeers > 0 && s.onlinePeers == 0 { return (PeerWording.awayLabel(members), LP.muted) }
            return (String(localized: "Synced"), LP.mint)
        }
    }
}

/// Rows fade up one after another the first time they appear.
struct StaggeredAppear: ViewModifier {
    let index: Int
    @State private var shown = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func body(content: Content) -> some View {
        content
            .opacity(shown || reduceMotion ? 1 : 0)
            .offset(y: shown || reduceMotion ? 0 : 10)
            .onAppear {
                guard !shown else { return }
                withAnimation(.easeOut(duration: 0.3).delay(Double(min(index, 10)) * 0.03)) { shown = true }
            }
    }
}
