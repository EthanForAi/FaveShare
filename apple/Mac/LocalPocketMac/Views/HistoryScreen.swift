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
                       text: Text("**Turn on History to record what you copy.** macOS may ask whether LocalPocket can paste from other apps. Choose **Always Allow** so History keeps up.")) {
                Button("Turn on") { env.clipboard.grantConsent() }.buttonStyle(.primaryPill)
            }
        case .blocked:
            NoteBanner(symbol: "exclamationmark.triangle.fill", tint: LP.tang,
                       text: Text("**macOS is blocking clipboard access.** Allow LocalPocket to paste from other apps in System Settings › Privacy & Security.")) {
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
                    .onDrag { NSItemProvider(object: clip.text as NSString) }
                }
            }
            .listStyle(.inset)
            .scrollContentBackground(.hidden)
            .environment(\.defaultMinListRowHeight, 54)
            .contextMenu(forSelectionType: String.self) { ids in
                let selected = clips.filter { ids.contains($0.id) }
                if selected.count == 1, let c = selected.first {
                    Button("Copy") { Task { await h.copy(c) } }.disabled(c.nameOnly || c.sourceMissing)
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
    let clip: HistoryClip
    let fresh: Bool
    let burst: Bool
    let star: () -> Void

    var body: some View {
        HStack(spacing: 12) {
            KindTile(clip.kind, size: 40)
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
            StarButton(on: clip.favorited, dimmed: clip.sourceMissing, burst: burst, action: star)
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

/// Right column of History: how it works (prototype cards), plus the App Store build note.
struct HistoryInfoPanel: View {
    @Environment(AppEnvironment.self) private var env

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                Card(title: "How History works") {
                    Text("Everything you copy lands here for \(retention). Big files are kept as a pointer, so a 1.3 GB video costs 0 bytes.")
                        .font(.system(size: 13)).foregroundStyle(LP.muted)
                }
                Card(title: "Starring keeps it") {
                    Text("A star makes a full copy in Favorites. It stays even if you delete the original, and it travels to your other devices.")
                        .font(.system(size: 13)).foregroundStyle(LP.muted)
                }
                if !BuildFlavor.fullFileAccess {
                    Card(title: "Files from Finder") {
                        Text("This App Store version keeps only the names of files you copy in Finder. To save one, drag it into LocalPocket or star it and pick the file.")
                            .font(.system(size: 13)).foregroundStyle(LP.muted)
                    }
                }
                Card(title: "Private by design") {
                    Text("Passwords that password managers mark as private are skipped. You can also pause History or exclude apps in Settings.")
                        .font(.system(size: 13)).foregroundStyle(LP.muted)
                    Button("Open History settings") { env.library.sidebar = .settings }.buttonStyle(.textPill)
                }
            }
            .padding(16)
        }
    }

    private var retention: String {
        let d = env.settings.settings.historyRetentionDays
        return d == 0 ? String(localized: "as long as you like") : String(localized: "\(d) days")
    }
}
