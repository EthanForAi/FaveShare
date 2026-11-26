import SwiftUI
import LocalPocketKit
import LocalPocketUI

/// Clipboard History: stays on this Mac; a star saves it to Favorites (and syncs it).
struct HistoryScreen: View {
    @Environment(AppEnvironment.self) private var env
    @FocusState private var searchFocused: Bool

    var body: some View {
        @Bindable var h = env.history
        HStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 0) {
                ScreenHeader(title: String(localized: "History"), count: String(localized: "\(h.clips.count) copies")) {
                    Button {
                        Task { await env.settings.update { $0.historyEnabled.toggle() } }
                    } label: {
                        Label(env.settings.settings.historyEnabled ? "Pause" : "Resume",
                              systemImage: env.settings.settings.historyEnabled ? "pause.fill" : "play.fill")
                    }
                    .buttonStyle(.ghostPill)
                    .help(Text(env.settings.settings.historyEnabled ? "Stop recording copies for now" : "Record copies again"))
                    Button { h.confirmClear = true } label: { Label("Clear", systemImage: "trash") }
                        .buttonStyle(.ghostPill)
                        .disabled(h.clips.isEmpty)
                }
                VStack(alignment: .leading, spacing: 8) {
                    NoteBanner(symbol: "lock.fill", tint: LP.sky, text: privacyText)
                    accessBanner
                }
                .padding(.horizontal, 18)
                .padding(.bottom, 8)
                SearchField(prompt: "Search History", text: $h.search, focus: $searchFocused)
                    .padding(.horizontal, 18)
                HStack(spacing: 6) {
                    ForEach(KindFilter.allCases, id: \.self) { f in
                        ChipButton(title: f.title, on: h.kindFilter == f) { h.kindFilter = f }
                    }
                }
                .padding(.horizontal, 18)
                .padding(.top, 10)
                .padding(.bottom, 6)
                list
            }
            .frame(minWidth: 360, maxWidth: .infinity)
            // Always present: inserting/removing the column on selection rebuilt the list and
            // swallowed the next click, so selecting rows one after another stopped working.
            Divider()
            HistoryInfoPanel()
                .frame(width: 300)
                .frame(maxHeight: .infinity)
                .background(LP.surface2)
        }
        .confirmationDialog(Text("Clear History?"), isPresented: $h.confirmClear, titleVisibility: .visible) {
            Button("Clear History", role: .destructive) { Task { await h.clear() } }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Pinned items stay. Favorites are not touched.")
        }
    }

    private var privacyText: Text {
        if let kind = env.status.peerKindName {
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
                Button("Turn on") { env.clipboard.grantConsent() }.buttonStyle(.primaryPill)
            }
        case .blocked:
            NoteBanner(symbol: "exclamationmark.triangle.fill", tint: LP.tang,
                       text: Text("**macOS is blocking clipboard access.** Allow FaveShare to paste from other apps in System Settings › Privacy & Security.")) {
                Button("Open Settings") { SettingsModel.openPrivacySettings() }.buttonStyle(.ghostPill)
            }
        case .paused:
            NoteBanner(symbol: "pause.circle.fill", tint: LP.tang, text: Text("**History is paused.** New copies are not recorded.")) {
                Button("Resume") { Task { await env.settings.update { $0.historyEnabled = true } } }.buttonStyle(.ghostPill)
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
                    Button("Copy") { Task { await h.copy(c) } }.disabled(c.nameOnly || c.sourceMissing)
                    if HistoryModel.canShowInFinder(c) {
                        Button("Show in Finder") { Task { await h.showInFinder(c) } }
                    }
                    Button(c.favorited ? "In Favorites" : "Save to Favorites") { Task { await h.star(c) } }
                        .disabled(c.favorited || c.sourceMissing)
                    Button(c.pinned ? "Unpin" : "Pin") { Task { await h.togglePin(c) } }
                    Divider()
                }
                Button(selected.count > 1 ? "Remove \(selected.count) Items" : "Remove", role: .destructive) {
                    Task { await h.remove(ids: Array(ids)) }
                }
            } primaryAction: { ids in
                if let c = clips.first(where: { ids.contains($0.id) }) { Task { await h.copy(c) } }
            }
            .onDeleteCommand { Task { await h.remove(ids: Array(h.selection)) } }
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
                    Text(oneLine).font(.system(size: 14, weight: .semibold)).lineLimit(1)
                    if clip.pinned {
                        Image(systemName: "pin.fill").font(.system(size: 10, weight: .bold)).foregroundStyle(LP.sun).rotationEffect(.degrees(35))
                            .accessibilityLabel(Text("Pinned"))
                    }
                }
                Text(HistoryModel.subtitle(clip))
                    .font(.system(size: 12.5))
                    .foregroundStyle(clip.sourceMissing ? LP.danger : LP.muted)
                    .lineLimit(1)
            }
            Spacer(minLength: 6)
            if let r = clip.receivedFile, !r.downloaded {
                if r.requested {
                    ProgressView().controlSize(.small).accessibilityLabel(Text("Downloading"))
                } else {
                    Button { Task { await env.history.download(clip) } } label: { Label("Download", systemImage: "arrow.down.circle") }
                        .buttonStyle(.ghostPill)
                        .help(Text("Copied on \(clip.fromDevice ?? ""). Downloads to this Mac and is deleted later."))
                        .accessibilityIdentifier("history.download")
                }
            } else {
                StarButton(on: clip.favorited, dimmed: clip.sourceMissing, burst: burst, action: star)
            }
        }
        .padding(.vertical, 4)
        .background {
            RoundedRectangle(cornerRadius: 12, style: .continuous).fill(LP.sun.opacity(fresh ? 0.28 : 0)).padding(-4)
        }
        .scaleEffect(fresh ? 1.02 : 1)
        .animation(.spring(response: 0.45, dampingFraction: 0.55), value: fresh)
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

    private var corner: CGFloat { size * 0.3 }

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
        .task(id: "\(clip.id)|\(clip.sourceMissing)") {
            image = await HistoryThumbnails.shared.thumbnail(for: clip, core: env.core, maxPixel: HistoryThumbnails.rowPixels)
        }
    }
}

/// Larger picture of the selected clip, at the top of History's right column.
struct HistoryPreviewCard: View {
    @Environment(AppEnvironment.self) private var env
    let clip: HistoryClip
    @State private var image: NSImage?
    @State private var loadedId: String?

    var body: some View {
        Group {
            if let image, loadedId == clip.id {
                Card(title: "Preview") {
                    Image(nsImage: image).resizable().scaledToFit()
                        .frame(maxWidth: .infinity, maxHeight: 220)
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .accessibilityLabel(Text(clip.kind.localizedName))
                    VStack(alignment: .leading, spacing: 2) {
                        Text(clip.text).font(.system(size: 13, weight: .semibold)).lineLimit(2).truncationMode(.middle)
                        Text(clip.storedAs).font(.system(size: 12)).foregroundStyle(LP.muted).lineLimit(2)
                    }
                    if HistoryModel.canShowInFinder(clip) {
                        Button { Task { await env.history.showInFinder(clip) } } label: {
                            Label("Show in Finder", systemImage: "folder")
                        }
                        .buttonStyle(.ghostPill)
                    }
                }
            } else {
                // A real (zero-height) view, so `.task` runs while the picture loads.
                Color.clear.frame(height: 0)
            }
        }
        .task(id: clip.id) {
            let img = await HistoryThumbnails.shared.thumbnail(for: clip, core: env.core, maxPixel: HistoryThumbnails.previewPixels)
            image = img
            loadedId = clip.id
        }
    }
}

/// Right column of History: the selected clip's preview, how it works (prototype cards), plus the
/// App Store build note.
/// Full text of a selected text, link or code clip, selectable, with Copy and Save.
struct HistoryTextCard: View {
    @Environment(AppEnvironment.self) private var env
    let clip: HistoryClip

    var body: some View {
        let h = env.history
        Card(title: "Content") {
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
            Text(HistoryModel.subtitle(clip) + " · " + String(localized: "\(clip.text.count) characters"))
                .font(.system(size: 12)).foregroundStyle(LP.muted)
            HStack(spacing: 8) {
                Button { Task { await h.copy(clip) } } label: { Label("Copy", systemImage: "doc.on.doc") }
                    .buttonStyle(.ghostPill)
                Button { Task { await h.star(clip) } } label: {
                    Label(clip.favorited ? "In Favorites" : "Save to Favorites", systemImage: clip.favorited ? "star.fill" : "star")
                }
                .buttonStyle(.ghostPill)
                .disabled(clip.favorited)
            }
        }
    }
}

struct HistoryInfoPanel: View {
    @Environment(AppEnvironment.self) private var env

    /// The selected clip when it has a preview (image, video, PDF…); the panel shows only then.
    static func previewClip(_ h: HistoryModel) -> HistoryClip? {
        guard h.selection.count == 1, let id = h.selection.first,
              let clip = h.clips.first(where: { $0.id == id }) else { return nil }
        if clip.kind.isTextual { return clip }
        return HistoryThumbnails.applies(to: clip) ? clip : nil
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                if let clip = Self.previewClip(env.history) {
                    if clip.kind.isTextual { HistoryTextCard(clip: clip).id(clip.id) } else { HistoryPreviewCard(clip: clip).id(clip.id) }
                } else {
                    VStack(spacing: 8) {
                        Image(systemName: "hand.point.left").font(.system(size: 22, weight: .semibold)).foregroundStyle(LP.primary.opacity(0.6))
                        Text("Select an item to see it here.").font(.system(size: 13)).foregroundStyle(LP.muted)
                            .multilineTextAlignment(.center)
                    }
                    .frame(maxWidth: .infinity)
                    .padding(.top, 80)
                }
            }
            .padding(16)
        }
    }
}
