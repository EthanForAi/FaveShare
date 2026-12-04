import SwiftUI
import LocalPocketKit
import LocalPocketUI

/// Clipboard History: stays on this Mac; a star saves it to Favorites (and syncs it).
struct HistoryScreen: View {
    @Environment(AppEnvironment.self) private var env
    @FocusState private var searchFocused: Bool
    /// The "History stays on this Mac" note is an introduction, not a fixture: once read, the
    /// sidebar's "Only on this Mac" heading keeps saying it.
    @AppStorage("history.privacyNoteDismissed") private var privacyNoteDismissed = false

    var body: some View {
        @Bindable var h = env.history
        InspectorSplit(storageKey: "history.inspectorWidth") {
            VStack(alignment: .leading, spacing: 0) {
                ScreenHeader(title: String(localized: "History"), count: String(localized: "\(h.clips.count) copies")) {
                    EmptyView()
                } search: {
                    SearchField(prompt: "Search History", text: $h.search, focus: $searchFocused)
                } trailing: {
                    Button {
                        Task { await env.settings.update { $0.historyEnabled.toggle() } }
                    } label: {
                        Label(env.settings.settings.historyEnabled ? "Pause" : "Resume",
                              systemImage: env.settings.settings.historyEnabled ? "pause.fill" : "play.fill")
                    }
                    .buttonStyle(.ghostPill)
                    .help(Text(env.settings.settings.historyEnabled ? "Stop recording copies for now" : "Record copies again"))
                    Button { ActivityLog.ui("Tapped Clear"); h.confirmClear = true } label: { Label("Clear", systemImage: "trash") }
                        .buttonStyle(.ghostPill)
                        .disabled(h.clips.isEmpty)
                }
                VStack(alignment: .leading, spacing: 8) {
                    if !privacyNoteDismissed {
                        NoteBanner(symbol: "lock.fill", tint: LP.primary, text: privacyText) {
                            Button("OK") { ActivityLog.ui("Tapped OK"); withAnimation(LP.spring) { privacyNoteDismissed = true } }
                                .buttonStyle(.ghostPill)
                                .accessibilityIdentifier("history.dismissNote")
                        }
                    }
                    accessBanner
                }
                .padding(.horizontal, 20)
                .padding(.bottom, 8)
                HStack(spacing: 6) {
                    ForEach(KindFilter.allCases, id: \.self) { f in
                        ChipButton(title: f.title, on: h.kindFilter == f) { h.kindFilter = f }
                    }
                }
                .padding(.horizontal, 20)
                .padding(.bottom, 8)
                list
            }
        } side: {
            // Always present (see InspectorSplit): inserting/removing the column on selection
            // rebuilt the list and swallowed the next click.
            HistoryInfoPanel()
        }
        .confirmationDialog(Text("Clear History?"), isPresented: $h.confirmClear, titleVisibility: .visible) {
            Button("Clear History", role: .destructive) { ActivityLog.ui("Tapped Clear History"); Task { await h.clear() } }
            Button("Cancel", role: .cancel) { ActivityLog.ui("Tapped Cancel");}
        } message: {
            Text("Pinned items stay. Favorites are not touched.")
        }
        .confirmationDialog(Text(SaveClipsText.teamConfirmTitle), isPresented: Binding(get: { h.pendingUnfavorite != nil }, set: { if !$0 { h.pendingUnfavorite = nil } }),
                            titleVisibility: .visible, presenting: h.pendingUnfavorite) { c in
            Button(SaveClipsText.teamConfirmButton, role: .destructive) { ActivityLog.ui("Tapped Remove for everyone"); Task { await h.unfavorite(c) } }
            Button("Cancel", role: .cancel) { ActivityLog.ui("Tapped Cancel"); h.pendingUnfavorite = nil }
        } message: { _ in
            Text(SaveClipsText.teamConfirmMessage)
        }
    }

    private var privacyText: Text {
        // A starred clip goes to Unsorted (Only me): to my own devices, never a teammate's.
        if let kind = env.status.myKindName {
            return Text("**History stays on this Mac.** Star an item to keep it and send it to your \(kind).")
        }
        return Text("**History stays on this Mac.** Star an item to keep it in Favorites.")
    }

    /// Pasteboard-privacy explanation and History-off states.
    @ViewBuilder private var accessBanner: some View {
        switch env.clipboard.access {
        case .needsConsent:
            NoteBanner(symbol: "hand.raised.fill", tint: LP.primary,
                       text: Text("**Turn on History to record what you copy.** macOS may ask whether FaveShare can paste from other apps. Choose **Always Allow** so History keeps up.")) {
                Button("Turn on") { ActivityLog.ui("Tapped Turn on"); env.clipboard.grantConsent() }.buttonStyle(.primaryPill)
            }
        case .blocked:
            NoteBanner(symbol: "exclamationmark.triangle.fill", tint: LP.tang,
                       text: Text("**macOS is blocking clipboard access.** Allow FaveShare to paste from other apps in System Settings › Privacy & Security.")) {
                Button("Open Settings") { ActivityLog.ui("Tapped Open Settings"); SettingsModel.openPrivacySettings() }.buttonStyle(.ghostPill)
            }
        case .paused:
            NoteBanner(symbol: "pause.circle.fill", tint: LP.tang, text: Text("**History is paused.** New copies are not recorded.")) {
                Button("Resume") { ActivityLog.ui("Tapped Resume"); Task { await env.settings.update { $0.historyEnabled = true } } }.buttonStyle(.ghostPill)
            }
        case .running, .stopped:
            EmptyView()
        }
    }

    @ViewBuilder private var list: some View {
        @Bindable var h = env.history
        let clips = h.visibleClips
        if clips.isEmpty {
            EmptyState(title: h.search.isEmpty ? "History is empty" : "No matches",
                       message: h.search.isEmpty ? "Copy something in any app and it shows up here." : "Try other words.",
                       symbol: "clock")
            Spacer()
        } else {
            List(selection: $h.selection) {
                ForEach(clips) { clip in
                    HistoryRow(clip: clip, fresh: h.freshIds.contains(clip.id), burst: h.justStarred.contains(clip.id)) {
                        Task { await h.star(clip) }
                    }
                    .tag(clip.id)
                    .lpListRow(selected: h.selection.contains(clip.id))
                    // List-native drag source: unlike `.onDrag`, it doesn't compete with row selection.
                    .itemProvider { NSItemProvider(object: clip.text as NSString) }
                }
            }
            .listStyle(.inset)
            .scrollContentBackground(.hidden)
            .environment(\.defaultMinListRowHeight, 54)
            .contextMenu(forSelectionType: String.self) { ids in
                let selected = clips.filter { ids.contains($0.id) }
                if selected.count == 1, let c = selected.first {
                    Button("Copy") { ActivityLog.ui("Tapped Copy"); Task { await h.copy(c) } }.disabled(c.nameOnly || c.sourceMissing)
                    if HistoryModel.canShowInFinder(c) {
                        Button("Open in its app") { ActivityLog.ui("Tapped Open in its app"); Task { await h.open(c) } }
                        Button("Show in Finder") { ActivityLog.ui("Tapped Show in Finder"); Task { await h.showInFinder(c) } }
                    }
                    Button(c.favorited ? SaveClipsText.removeLabel : String(localized: "Save to Favorites")) { Task { await h.star(c) } }
                        .disabled(!c.favorited && c.sourceMissing)
                    Button(c.pinned ? "Unpin" : "Pin") { Task { await h.togglePin(c) } }
                }
                if selected.count > 1 {
                    Button("Copy \(selected.count) Items") { ActivityLog.ui("Tapped Copy \(selected.count) Items"); Task { await h.copy(ids: Set(selected.map(\.id))) } }
                }
                if selected.contains(where: HistoryModel.canSaveToCollection) {
                    SaveToCollectionMenu(ids: Set(selected.map(\.id)))
                }
                if !selected.isEmpty { Divider() }
                Button(selected.count > 1 ? "Remove \(selected.count) Items" : "Remove", role: .destructive) {
                    Task { await h.remove(ids: Array(ids)) }
                }
            } primaryAction: { ids in
                if let c = clips.first(where: { ids.contains($0.id) }) { Task { await h.primaryAction(c) } }
            }
            .onDeleteCommand { Task { await h.remove(ids: Array(h.selection)) } }
            // ⌘C and Edit › Copy while the list has focus (in the search field or the side
            // panel's text they copy the selected text as usual).
            .onCopyCommand {
                ActivityLog.ui("Copy command on \(h.selection.count) History item(s)")
                Task { await h.copy(ids: h.selection) }
                return []
            }
            .accessibilityLabel(Text("History"))
        }
    }
}

struct HistoryRow: View {
    @Environment(AppEnvironment.self) private var env
    let clip: HistoryClip
    let fresh: Bool
    let burst: Bool
    let star: () -> Void

    var body: some View {
        HStack(spacing: 12) {
            HistoryThumb(clip: clip, size: 40)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(oneLine).font(.system(size: 13.5, weight: .medium)).foregroundStyle(LP.ink).lineLimit(1)
                    if clip.pinned {
                        Image(systemName: "pin.fill").font(.system(size: 9, weight: .semibold)).foregroundStyle(LP.muted)
                            .accessibilityLabel(Text("Pinned"))
                    }
                }
                Text(HistoryModel.subtitle(clip))
                    .font(.system(size: 12))
                    .foregroundStyle(clip.sourceMissing ? LP.danger : LP.muted)
                    .lineLimit(1)
            }
            Spacer(minLength: 6)
            if let r = clip.receivedFile, !r.downloaded {
                if r.requested {
                    ProgressView().controlSize(.small).accessibilityLabel(Text("Downloading"))
                } else {
                    Button { ActivityLog.ui("Tapped Download"); Task { await env.history.download(clip) } } label: { Label("Download", systemImage: "arrow.down.circle") }
                        .buttonStyle(.ghostPill)
                        .help(Text("Copied on \(clip.fromDevice ?? ""). Downloads to this Mac and is deleted later."))
                        .accessibilityIdentifier("history.download")
                }
            } else {
                StarButton(on: clip.favorited, dimmed: clip.sourceMissing, burst: burst, onLabel: SaveClipsText.removeLabel, action: star)
            }
        }
        .padding(.vertical, 4)
        .background {
            RoundedRectangle(cornerRadius: 8, style: .continuous).fill(LP.primary.opacity(fresh ? 0.12 : 0)).padding(-4)
        }
        .animation(.easeOut(duration: 0.4), value: fresh)
        .accessibilityElement(children: .contain)
    }

    private var oneLine: String {
        clip.text.split(whereSeparator: \.isNewline).joined(separator: " ")
    }
}

/// A History clip's picture: a thumbnail of the image, video or document (rounded like the
/// KindTile it replaces), or the KindTile when there is none (text, name-only, missing source).
struct HistoryThumb: View {
    @Environment(AppEnvironment.self) private var env
    let clip: HistoryClip
    var size: CGFloat = 40
    @State private var image: NSImage?

    private var corner: CGFloat { size * 0.24 }

    var body: some View {
        Group {
            if HistoryThumbnails.applies(to: clip),
               let image = image ?? HistoryThumbnails.shared.cached(clip, maxPixel: HistoryThumbnails.rowPixels) {
                if clip.kind == .image || clip.kind == .video {
                    Image(nsImage: image).resizable().scaledToFill()
                        .frame(width: size, height: size)
                        .clipShape(RoundedRectangle(cornerRadius: corner, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: corner, style: .continuous).strokeBorder(LP.line.opacity(0.6), lineWidth: 0.5))
                        .overlay(alignment: .bottomTrailing) {
                            if clip.kind == .video {
                                Image(systemName: "play.fill").font(.system(size: size * 0.22, weight: .bold)).foregroundStyle(.white)
                                    .shadow(radius: 1.5).padding(size * 0.08)
                            }
                        }
                } else {
                    // Documents: show the whole page.
                    Image(nsImage: image).resizable().scaledToFit()
                        .padding(3)
                        .frame(width: size, height: size)
                        .background(LP.surface2, in: RoundedRectangle(cornerRadius: corner, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: corner, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
                }
            } else {
                KindTile(clip.kind, size: size)
            }
        }
        .accessibilityLabel(Text(clip.kind.localizedName))
        .task(id: HistoryThumbnails.taskKey(clip, generation: env.history.generation, hasImage: image != nil)) {
            image = await HistoryThumbnails.shared.thumbnail(for: clip, core: env.core, maxPixel: HistoryThumbnails.rowPixels)
        }
    }
}

/// Right column of History: the selected clip. What it is and its actions stay at the top; its
/// content (the full text, or the picture) scrolls underneath, so a long text never pushes Copy
/// and Save out of reach.
struct HistoryInfoPanel: View {
    @Environment(AppEnvironment.self) private var env

    /// The one selected clip, if any.
    static func selectedClip(_ h: HistoryModel) -> HistoryClip? {
        guard h.selection.count == 1, let id = h.selection.first else { return nil }
        return h.clips.first { $0.id == id }
    }

    var body: some View {
        if let clip = Self.selectedClip(env.history) {
            VStack(spacing: 0) {
                HistoryClipHeader(clip: clip)
                    .padding(.horizontal, 16)
                    .padding(.top, 14)
                    .padding(.bottom, 12)
                Divider().overlay(LP.line)
                ScrollView {
                    HistoryClipContent(clip: clip)
                        .id(clip.id)
                        .padding(16)
                }
            }
        } else if env.history.selection.count > 1 {
            HistoryBulkPanel(ids: env.history.selection)
        } else if env.history.visibleClips.isEmpty {
            // Nothing to select: the list's empty state says what to do.
            Color.clear
        } else {
            VStack(spacing: 8) {
                Image(systemName: "hand.point.left").font(.system(size: 20, weight: .regular)).foregroundStyle(LP.muted)
                Text("Select an item to see it here.").font(.system(size: 13)).foregroundStyle(LP.muted)
                    .multilineTextAlignment(.center)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            .padding(.top, 96)
        }
    }
}

/// "Save to collection": Unsorted, then the collections (Team ones with the team symbol), like
/// Favorites' "Move to".
struct SaveToCollectionMenu: View {
    @Environment(AppEnvironment.self) private var env
    let ids: Set<String>
    var iconOnly = false

    var body: some View {
        Menu {
            Button(CoreText.unsorted) { ActivityLog.ui("Tapped Unsorted"); Task { await env.history.saveClips(ids: ids, to: nil) } }
            Divider()
            ForEach(env.library.collections) { c in
                Button { Task { await env.history.saveClips(ids: ids, to: c) } } label: { CollectionPickLabel(collection: c) }
            }
        } label: {
            if iconOnly { Image(systemName: "folder.badge.plus") } else { Text(SaveClipsText.saveToCollection) }
        }
        .help(Text(SaveClipsText.saveToCollection))
        .accessibilityLabel(Text(SaveClipsText.saveToCollection))
    }
}

/// Shown when several History items are selected: save them to a collection.
private struct HistoryBulkPanel: View {
    @Environment(AppEnvironment.self) private var env
    let ids: Set<String>

    var body: some View {
        let clips = env.history.clips.filter { ids.contains($0.id) }
        VStack(alignment: .leading, spacing: 14) {
            ZStack {
                ForEach(Array(clips.prefix(3).enumerated()), id: \.offset) { i, c in
                    HistoryThumb(clip: c, size: 52)
                        .offset(x: CGFloat(i - 1) * 18, y: CGFloat(i - 1) * -4)
                }
            }
            .frame(maxWidth: .infinity, minHeight: 70)
            Text(SaveClipsText.selected(ids.count)).font(LP.display(15, .semibold)).foregroundStyle(LP.ink)
                .frame(maxWidth: .infinity, alignment: .center)
            HStack(spacing: 6) {
                Button { ActivityLog.ui("Tapped Copy"); Task { await env.history.copy(ids: ids) } } label: { Label("Copy", systemImage: "doc.on.doc") }
                    .buttonStyle(.primaryPill)
                    .accessibilityIdentifier("history.bulk.copy")
                Button { ActivityLog.ui("Tapped Remove"); Task { await env.history.remove(ids: Array(ids)) } } label: { Label("Remove", systemImage: "trash") }
                    .buttonStyle(.ghostPill)
                    .foregroundStyle(LP.danger)
                    .accessibilityIdentifier("history.bulk.remove")
            }
            .frame(maxWidth: .infinity, alignment: .center)
            Card(title: LocalizedStringKey(SaveClipsText.saveToCollection)) {
                SaveToCollectionMenu(ids: ids)
                    .menuStyle(.borderlessButton)
                    .disabled(!clips.contains(where: HistoryModel.canSaveToCollection))
                    .accessibilityIdentifier("history.bulk.saveToCollection")
            }
            Spacer()
        }
        .padding(16)
    }
}

/// What the selected clip is, and what can be done with it.
private struct HistoryClipHeader: View {
    @Environment(AppEnvironment.self) private var env
    let clip: HistoryClip

    var body: some View {
        let h = env.history
        VStack(alignment: .leading, spacing: 10) {
            VStack(alignment: .leading, spacing: 3) {
                Text(clip.kind.isTextual ? clip.kind.localizedName : clip.text)
                    .font(LP.display(15, .semibold))
                    .foregroundStyle(LP.ink)
                    .lineLimit(2)
                    .truncationMode(.middle)
                Text(detail)
                    .font(.system(size: 12))
                    .foregroundStyle(clip.sourceMissing ? LP.danger : LP.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: 6) {
                Button { ActivityLog.ui("Tapped Copy"); Task { await h.copy(clip) } } label: { Label("Copy", systemImage: "doc.on.doc") }
                    .buttonStyle(.primaryPill)
                    .disabled(clip.nameOnly || clip.sourceMissing)
                    .accessibilityIdentifier("history.panel.copy")
                Button { Task { await h.star(clip) } } label: {
                    Label(clip.favorited ? SaveClipsText.removeLabel : String(localized: "Save to Favorites"), systemImage: clip.favorited ? "star.slash" : "star")
                }
                .buttonStyle(.ghostPill)
                .disabled(!clip.favorited && clip.sourceMissing)
                .accessibilityIdentifier("history.panel.save")
                if HistoryModel.canSaveToCollection(clip) {
                    SaveToCollectionMenu(ids: [clip.id], iconOnly: true)
                        .accessibilityIdentifier("history.panel.saveToCollection")
                }
                if HistoryModel.canShowInFinder(clip) {
                    IconButton(symbol: "arrow.up.forward.app", label: "Open in its app") { Task { await h.open(clip) } }
                        .accessibilityIdentifier("history.panel.open")
                    IconButton(symbol: "folder", label: "Show in Finder") { Task { await h.showInFinder(clip) } }
                }
                Spacer(minLength: 0)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var detail: String {
        var s = HistoryModel.subtitle(clip)
        if clip.kind.isTextual, !clip.sourceMissing { s += " · " + String(localized: "\(clip.text.count) characters") }
        return s
    }
}

/// The selected clip's content: the whole text (selectable), or the picture as large as the
/// column allows.
private struct HistoryClipContent: View {
    @Environment(AppEnvironment.self) private var env
    let clip: HistoryClip
    @State private var image: NSImage?

    var body: some View {
        Group {
            if clip.kind.isTextual {
                Group {
                    if clip.kind == .link, let url = URL(string: clip.text) {
                        Link(clip.text, destination: url).font(.system(size: 13))
                    } else {
                        Text(clip.text)
                            .font(clip.kind == .code ? .system(size: 12.5, design: .monospaced) : .system(size: 13.5))
                            .foregroundStyle(LP.ink)
                    }
                }
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(14)
                .background(LP.surface, in: RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line, lineWidth: LP.hairline))
            } else if let image {
                Image(nsImage: image).resizable().scaledToFit()
                    .frame(maxWidth: .infinity, maxHeight: 520)
                    .clipShape(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line, lineWidth: LP.hairline))
                    .frame(maxWidth: .infinity)
                    .accessibilityLabel(Text(clip.kind.localizedName))
            } else {
                // No picture (name-only reference, missing original, not downloaded and no preview).
                VStack(spacing: 10) {
                    KindTile(clip.kind, size: 56)
                    Text(HistoryModel.storageLine(clip)).font(.system(size: 12)).foregroundStyle(LP.muted).multilineTextAlignment(.center)
                }
                .frame(maxWidth: .infinity)
                .padding(.vertical, 28)
                .background(LP.surface, in: RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line, lineWidth: LP.hairline))
            }
        }
        .task(id: HistoryThumbnails.taskKey(clip, generation: env.history.generation, hasImage: image != nil)) {
            guard HistoryThumbnails.applies(to: clip) else { image = nil; return }
            image = await HistoryThumbnails.shared.thumbnail(for: clip, core: env.core, maxPixel: HistoryThumbnails.previewPixels)
        }
    }
}

