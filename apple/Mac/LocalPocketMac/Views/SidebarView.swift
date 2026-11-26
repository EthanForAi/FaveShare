import SwiftUI
import LocalPocketKit
import LocalPocketUI

/// Left column: Favorites + collections, History and Recently deleted (this Mac only), Devices, Settings.
struct SidebarView: View {
    @Environment(AppEnvironment.self) private var env

    var body: some View {
        let lib = env.library
        List(selection: Binding<SidebarItem?>(get: { lib.sidebar }, set: { if let v = $0 { lib.sidebar = v } })) {
            Section("Favorites") {
                row(.all, title: String(localized: "All"), count: lib.allCount) { Image(systemName: "star.fill").foregroundStyle(LP.sun) }
                ForEach(lib.collections) { c in
                    row(.collection(c.id), title: c.name, count: lib.count(of: c), team: c.team) { CollectionDot(color: LP.collectionColor(c.colorIndex)) }
                        .contextMenu {
                            Button("Rename…") { lib.beginRename(c) }
                            if env.status.group.hasGroup {
                                Button(c.team ? "Make Only me…" : "Share with team") { Task { await lib.toggleTeam(c) } }
                            }
                            Button("Delete…", role: .destructive) { lib.requestDeleteCollection(c) }
                        }
                }
                row(.unsorted, title: String(localized: "Unsorted"), count: lib.unsortedCount) { CollectionDot(color: LP.muted) }
            }
            Section("Only on this Mac") {
                row(.history, title: String(localized: "History"), count: lib.historyCount) { Image(systemName: "clock").foregroundStyle(LP.muted) }
                row(.trash, title: String(localized: "Recently deleted"), count: lib.trash.count) { Image(systemName: "trash").foregroundStyle(LP.muted) }
            }
            Section("Sync") {
                row(.devices, title: String(localized: "Devices"), count: env.status.group.members.count) { Image(systemName: "laptopcomputer.and.iphone").foregroundStyle(LP.muted) }
                row(.settings, title: String(localized: "Settings"), count: nil) { Image(systemName: "gearshape").foregroundStyle(LP.muted) }
            }
        }
        .listStyle(.sidebar)
        .scrollContentBackground(.hidden)
        .background(LP.surface2)
        .safeAreaInset(edge: .top, spacing: 0) {
            HStack(spacing: 10) {
                PocketMark(size: 26)
                Text("FaveShare").font(LP.display(15, .semibold)).tracking(-0.2).foregroundStyle(LP.ink)
                Spacer()
            }
            .padding(.horizontal, 16)
            .padding(.top, 4)
            .padding(.bottom, 10)
        }
        .safeAreaInset(edge: .bottom, spacing: 0) {
            VStack(alignment: .leading, spacing: 6) {
                Button { lib.beginCreateCollection() } label: {
                    Label("New collection", systemImage: "plus")
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .buttonStyle(.textPill)
                .help(Text("Create a collection (⇧⌘N)"))
                Divider().overlay(LP.line)
                TrustFootnote()
                    .padding(.horizontal, 6)
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 10)
        }
    }

    private func row<Icon: View>(_ item: SidebarItem, title: String, count: Int?, team: Bool = false,
                                 @ViewBuilder icon: () -> Icon) -> some View {
        HStack(spacing: 9) {
            icon().frame(width: 18)
            Text(title).lineLimit(1)
            if team {
                Image(systemName: "person.2.fill")
                    .font(.system(size: 10))
                    .foregroundStyle(LP.muted)
                    .help(Text("Shared with your team"))
                    .accessibilityLabel(Text("Shared with your team"))
            }
            Spacer(minLength: 4)
            if let count {
                Text("\(count)")
                    .font(.system(size: 12).monospacedDigit())
                    .foregroundStyle(.secondary)
            }
        }
        .tag(item)
        .accessibilityElement(children: .combine)
        .accessibilityValue(count.map { Text("\($0) items") } ?? Text(""))
    }
}

/// New / rename collection.
struct CollectionEditorSheet: View {
    @Environment(AppEnvironment.self) private var env
    @FocusState private var focused: Bool

    var body: some View {
        @Bindable var lib = env.library
        let isNew = lib.collectionEditor?.collectionId == nil
        VStack(alignment: .leading, spacing: 14) {
            Text(isNew ? "New collection" : "Rename collection").font(LP.display(17, .semibold))
            VStack(alignment: .leading, spacing: 5) {
                Text("Name").font(.system(size: 13, weight: .semibold))
                TextField("Sales kit", text: Binding(get: { lib.collectionEditor?.name ?? "" }, set: { lib.collectionEditor?.name = $0 }))
                    .textFieldStyle(.plain)
                    .padding(10)
                    .background(LP.surface2, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(focused ? LP.primary : LP.line, lineWidth: focused ? 1.5 : 1))
                    .focused($focused)
                    .onSubmit { Task { await lib.commitCollectionEditor() } }
            }
            Text("Collections sync to all your devices.").font(.system(size: 12)).foregroundStyle(LP.muted)
            HStack {
                Spacer()
                Button("Cancel") { lib.collectionEditor = nil }.buttonStyle(.ghostPill).keyboardShortcut(.cancelAction)
                Button(isNew ? "Create" : "Rename") { Task { await lib.commitCollectionEditor() } }
                    .buttonStyle(.primaryPill)
                    .keyboardShortcut(.defaultAction)
                    .disabled((lib.collectionEditor?.name ?? "").trimmingCharacters(in: .whitespaces).isEmpty)
            }
        }
        .padding(20)
        .frame(width: 380)
        .background(LP.surface)
        .onAppear { focused = true }
    }
}
