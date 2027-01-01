import SwiftUI
import UniformTypeIdentifiers
import LocalPocketKit
import LocalPocketUI
import LocalPocketPlatform

/// The main window: sidebar · list · detail (prototype Mac window).
struct MainWindow: View {
    @Environment(AppEnvironment.self) private var env
    @Environment(\.openWindow) private var openWindow
    @State private var dropTargeted = false

    var body: some View {
        @Bindable var lib = env.library
        @Bindable var dev = env.devices
        @Bindable var notes = env.notesImport
        @Bindable var reminders = env.remindersImport
        NavigationSplitView {
            SidebarView()
                .navigationSplitViewColumnWidth(min: 200, ideal: 216, max: 280)
                .toolbar(removing: lib.expandedDetail == nil ? nil : .sidebarToggle)
        } detail: {
            screen
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(LP.surface)
                // The toolbar band takes the content's surface instead of the system's neutral
                // grey, which showed as a seam above the list in dark mode.
                .toolbarBackground(LP.surface, for: .windowToolbar)
        }
        // Covered by an expanded text: no arrow or Delete key may reach the list below it.
        .disabled(lib.expandedDetail != nil)
        .accessibilityHidden(lib.expandedDetail != nil)
        .overlay {
            // A new view for every Expand: one that is still going away must not be used again.
            if let d = lib.expandedDetail { ExpandedTextView(detail: d, place: lib.expandedCount).id(lib.expandedCount) }
        }
        .background {
            let id = lib.detail?.id
            ReaderKeyboard(shown: .init(id: id, expanded: lib.expandedDetail != nil, editing: id.map { lib.bodyDrafts[$0] != nil } ?? false))
        }
        .toolbar {
            ToolbarItem(placement: .automatic) {
                StatusPill(env.status.pill.text, tint: env.status.pillColor)
                    .foregroundStyle(LP.ink)
                    .animation(LP.spring, value: env.status.pill.text)
                    .help(Text(env.status.menuTitle))
                    .accessibilityLabel(Text(env.status.menuTitle))
            }
            .hideSharedToolbarBackground()
            ToolbarItem(placement: .automatic) {
                Button { env.quickPanel?.show() } label: {
                    HStack(spacing: 6) {
                        Text("Quick panel")
                        Text(env.settings.hotKey.prototypeDisplay)
                            .font(.system(size: 11, weight: .medium, design: .monospaced))
                            .foregroundStyle(LP.muted)
                            .padding(.horizontal, 5).padding(.vertical, 1)
                            .background(LP.surface2, in: RoundedRectangle(cornerRadius: 4, style: .continuous))
                            .overlay(RoundedRectangle(cornerRadius: 4, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
                    }
                }
                .buttonStyle(.ghostPill)
                .help(Text("Search favorites from any app"))
            }
            .hideSharedToolbarBackground()
        }
        .overlay(alignment: .bottom) { ToastOverlay(toasts: env.toasts) }
        .overlay { if dropTargeted { DropHint() } }
        .onDrop(of: [.fileURL], isTargeted: $dropTargeted) { providers in
            loadFileURLs(providers) { urls in Task { await env.library.importFiles(urls) } }
            return true
        }
        .sheet(isPresented: $lib.showNewFavorite) { NewFavoriteSheet() }
        .sheet(item: $lib.collectionEditor) { _ in CollectionEditorSheet().onAppear { ActivityLog.screen("Collection editor sheet") } }
        .sheet(isPresented: $notes.isPresented) { NotesImportSheet() }
        .sheet(isPresented: $reminders.isPresented) { RemindersImportSheet() }
        // Invitations from nearby devices show on any screen.
        .sheet(item: $dev.incomingInvite) { inv in InvitePromptSheet(invite: inv) }
        .sheet(item: $dev.outgoing) { o in InvitingSheet(state: o) }
        .sheet(item: $dev.incomingJoin) { r in JoinRequestPromptSheet(request: r) }
        .sheet(item: $dev.outgoingJoin) { o in AskingToJoinSheet(state: o) }
        .confirmationDialog(Text(lib.pendingDeleteTitle), isPresented: Binding(get: { lib.pendingDelete != nil }, set: { if !$0 { lib.pendingDelete = nil } }), titleVisibility: .visible) {
            Button(env.status.deleteButtonTitle, role: .destructive) { let ids = lib.pendingDelete; Task { await lib.confirmDelete(ids) } }
            Button("Cancel", role: .cancel) { ActivityLog.ui("Tapped Cancel"); lib.pendingDelete = nil }
        } message: {
            Text(env.status.deleteExplanation)
        }
        .confirmationDialog(Text("Delete permanently?"), isPresented: Binding(get: { lib.pendingPurge != nil }, set: { if !$0 { lib.pendingPurge = nil } }), titleVisibility: .visible) {
            Button("Delete permanently", role: .destructive) { ActivityLog.ui("Tapped Delete permanently"); let ids = lib.pendingPurge; Task { await lib.confirmPurge(ids) } }
            Button("Cancel", role: .cancel) { ActivityLog.ui("Tapped Cancel"); lib.pendingPurge = nil }
        } message: {
            Text("This removes it from all your devices. It can't be undone.")
        }
        .confirmationDialog(Text(deleteCollectionTitle), isPresented: Binding(get: { lib.collectionToDelete != nil }, set: { if !$0 { lib.collectionToDelete = nil } }), titleVisibility: .visible, presenting: lib.collectionToDelete) { c in
            if c.count > 0 {
                Button("Move them to Unsorted") { ActivityLog.ui("Tapped Move them to Unsorted"); Task { await lib.deleteCollection(c, deleteContents: false) } }
                Button("Delete them too", role: .destructive) { ActivityLog.ui("Tapped Delete them too"); Task { await lib.deleteCollection(c, deleteContents: true) } }
            } else {
                Button("Delete collection", role: .destructive) { ActivityLog.ui("Tapped Delete collection"); Task { await lib.deleteCollection(c, deleteContents: false) } }
            }
            Button("Cancel", role: .cancel) { ActivityLog.ui("Tapped Cancel"); lib.collectionToDelete = nil }
        } message: { c in
            if c.count > 0 {
                Text("What should happen to its \(c.count) favorites? Deleted favorites go to Recently deleted on all your devices for 30 days.")
            } else {
                Text("It's empty. This removes it on all your devices.")
            }
        }
        .confirmationDialog(Text(unshareTitle), isPresented: Binding(get: { lib.collectionToUnshare != nil }, set: { if !$0 { lib.collectionToUnshare = nil } }), titleVisibility: .visible, presenting: lib.collectionToUnshare) { c in
            Button("Make Only me", role: .destructive) { ActivityLog.ui("Tapped Make Only me"); Task { await lib.setTeam(c, team: false) } }
            Button("Cancel", role: .cancel) { ActivityLog.ui("Tapped Cancel"); lib.collectionToUnshare = nil }
        } message: { _ in
            Text("Teammates' devices remove it and its favorites, including ones they added. Copies they already saved elsewhere can't be taken back.")
        }
        .tint(LP.primary)
        .onAppear { env.openWindowAction = openWindow }
    }

    private var unshareTitle: String {
        guard let c = env.library.collectionToUnshare else { return "" }
        return String(localized: "Stop sharing “\(c.name)” with your team?")
    }

    private var deleteCollectionTitle: String {
        guard let c = env.library.collectionToDelete else { return "" }
        return String(localized: "Delete “\(c.name)”?")
    }

    @ViewBuilder private var screen: some View {
        switch env.library.sidebar {
        case .all, .unsorted, .collection: FavoritesScreen()
        case .history: HistoryScreen()
        case .trash: TrashScreen()
        case .devices: DevicesScreen()
        case .settings: SettingsView(embedded: true)
        }
    }

    private func loadFileURLs(_ providers: [NSItemProvider], completion: @escaping @MainActor ([URL]) -> Void) {
        let group = DispatchGroup()
        let lock = NSLock()
        var urls: [URL] = []
        for p in providers where p.canLoadObject(ofClass: NSURL.self) {
            group.enter()
            _ = p.loadObject(ofClass: NSURL.self) { obj, _ in
                if let u = obj as? URL, u.isFileURL { lock.withLock { urls.append(u) } }
                group.leave()
            }
        }
        group.notify(queue: .main) { MainActor.assumeIsolated { completion(urls) } }
    }
}

/// Shown while files are dragged over the window.
private struct DropHint: View {
    var body: some View {
        RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous)
            .strokeBorder(LP.primary, style: StrokeStyle(lineWidth: 2, dash: [8, 6]))
            .background(LP.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
            .overlay {
                VStack(spacing: 10) {
                    Image(systemName: "tray.and.arrow.down").font(.system(size: 28, weight: .regular)).foregroundStyle(LP.primary)
                    Text("Drop to save to Favorites").font(LP.display(17, .semibold))
                    Text("A full copy is kept, even if you delete the original.").font(.system(size: 13)).foregroundStyle(LP.muted)
                }
                .padding(24)
                .background(LP.surface, in: RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
            }
            .padding(12)
            .allowsHitTesting(false)
            .transition(.opacity)
    }
}

extension ToolbarContent {
    /// macOS 26 groups toolbar items on a shared glass capsule; our pills bring their own background.
    @ToolbarContentBuilder
    func hideSharedToolbarBackground() -> some ToolbarContent {
        if #available(macOS 26.0, *) {
            self.sharedBackgroundVisibility(.hidden)
        } else {
            self
        }
    }
}
