import SwiftUI
import LocalPocketKit
import LocalPocketUI

/// Favorites tab: large title, sync pill, search, collection chips, rows, pull to sync, yellow +.
struct FavoritesView: View {
    @Environment(AppModel.self) private var model
    @State private var query = ""
    @State private var scope: Scope = .all
    @State private var kind: KindFilter = .all
    @State private var items: [FavoriteSummary] = []
    @State private var loaded = false
    @State private var pendingDelete: FavoriteSummary?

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
                    .listRowInsets(EdgeInsets(top: 4, leading: 16, bottom: 4, trailing: 16))
                    .listRowBackground(Color.clear)
                    .listRowSeparator(.hidden)
                    .swipeActions(edge: .leading) {
                        Button { Task { await model.setPinned(f.id, !f.pinned) } } label: {
                            Label(f.pinned ? "Unpin" : "Pin", systemImage: f.pinned ? "pin.slash" : "pin")
                        }.tint(LP.sun)
                    }
                    .swipeActions(edge: .trailing) {
                        Button { pendingDelete = f } label: { Label("Delete", systemImage: "trash") }.tint(LP.danger)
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
            .navigationDestination(for: String.self) { FavoriteDetailView(id: $0) }
            .overlay(alignment: .bottomTrailing) { AddButton { model.showAddSheet = true } }
            .task(id: LoadKey(q: query, s: scope, k: kind, v: model.libraryVersion)) { await load() }
            .onChange(of: model.collections) { _, cs in
                // The selected collection was deleted (here or on another device).
                if let id = scope.collectionId, !cs.contains(where: { $0.id == id }) { scope = .all }
            }
            .sheet(isPresented: $model.showAddSheet) { AddSheet(defaultCollection: scope.collectionId) }
            .sheet(item: $pendingDelete) { f in
                DeleteConfirmSheet(title: f.title) { Task { await model.delete(id: f.id, title: f.title) } }
            }
            .alert("New collection", isPresented: $naming) {
                TextField("Name", text: $newName)
                    .accessibilityIdentifier("collection.newName")
                Button("Cancel", role: .cancel) { newName = "" }
                Button("Create") {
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
                Button("Make Only me", role: .destructive) { Task { await model.setCollectionTeam(c, team: false) } }
            } message: { _ in
                Text("Teammates' devices remove it and its favorites, including ones they added. Copies they already saved elsewhere can't be taken back.")
            }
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
                    Chip(title: c.name, color: LP.collectionColor(c.colorIndex), count: model.counts?.byCollection[c.id] ?? c.count,
                         team: c.team, selected: scope == .collection(c.id)) { select(.collection(c.id)) }
                        .id(c.id)
                        .contextMenu {
                            if model.groupState?.hasGroup == true {
                                if c.team {
                                    Button(role: .destructive) { unsharing = c } label: { Label("Make Only me…", systemImage: "lock.fill") }
                                } else {
                                    Button { Task { await model.setCollectionTeam(c, team: true) } } label: {
                                        Label("Share with team", systemImage: "person.2.fill")
                                    }
                                }
                            }
                        }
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
                .font(.title2)
                .foregroundStyle(LP.primary)
                .frame(minWidth: 44, minHeight: 44)
        }
        .accessibilityLabel("Filter by type")
    }

    private var emptyState: some View {
        VStack(spacing: 6) {
            Image(systemName: query.isEmpty ? "star.square.on.square" : "magnifyingglass")
                .font(.system(size: 40, weight: .semibold)).foregroundStyle(LP.primary.opacity(0.6))
                .padding(.bottom, 6)
            Text(query.isEmpty ? "No favorites here" : "Nothing matches “\(query)”")
                .font(.lpDisplay(.headline, weight: .bold)).foregroundStyle(LP.ink)
            Text(query.isEmpty ? "Tap the yellow button to add one." : "Try another word, or search all collections.")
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
                    Text(item.title).font(.body.weight(.semibold)).foregroundStyle(LP.ink).lineLimit(1)
                    if item.pinned {
                        Image(systemName: "pin.fill").font(.caption).foregroundStyle(LP.sun).rotationEffect(.degrees(30))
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
        .background(RoundedRectangle(cornerRadius: 18, style: .continuous).fill(LP.surface))
        .overlay(
            RoundedRectangle(cornerRadius: 18, style: .continuous)
                .strokeBorder(LP.sun, lineWidth: fresh ? 3 : 0)
                .shadow(color: LP.sun.opacity(fresh ? 0.6 : 0), radius: 8)
        )
        .scaleEffect(fresh ? 1.02 : 1)
        .animation(LP.pop, value: fresh)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
        .accessibilityHint("Opens details")
    }
}

/// The sunny floating + button.
struct AddButton: View {
    let action: () -> Void
    @State private var wiggle = false
    var body: some View {
        Button(action: action) {
            Image(systemName: "plus")
                .font(.system(size: 26, weight: .bold))
                .foregroundStyle(LP.onSun)
                .frame(width: 62, height: 62)
                .background(RoundedRectangle(cornerRadius: 21, style: .continuous).fill(LP.sun))
                .shadow(color: LP.sun.opacity(0.55), radius: 12, y: 8)
                .rotationEffect(.degrees(wiggle ? 6 : -4))
        }
        .buttonStyle(PressScaleStyle(scale: 0.9))
        .padding(.trailing, 18)
        .padding(.bottom, 14)
        .accessibilityLabel("Add to Favorites")
        .accessibilityIdentifier("fab.add")
        .onAppear { withAnimation(LP.pop.delay(0.3)) { wiggle = true } ; withAnimation(LP.spring.delay(0.6)) { wiggle = false } }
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
        let s = model.syncStatus
        if !model.coordinator.networkAllowed { return (String(localized: "Off Wi-Fi"), LP.tang) }
        switch s.phase {
        case .noGroup: return (String(localized: "Not paired"), LP.muted)
        case .paused: return (String(localized: "Paused"), LP.muted)
        case .offline, .waitingForWiFi: return (String(localized: "Off Wi-Fi"), LP.tang)
        case .syncing: return (String(localized: "Syncing…"), LP.primary)
        case .idle:
            if s.totalPeers > 0 && s.onlinePeers == 0 { return (String(localized: "Mac away"), LP.muted) }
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
