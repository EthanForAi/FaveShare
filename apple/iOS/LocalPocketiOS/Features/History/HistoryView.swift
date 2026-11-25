import SwiftUI
import UniformTypeIdentifiers
import LocalPocketKit
import LocalPocketUI

/// History tab (TC45): captured on app open and with the Paste button. Never synced.
struct HistoryView: View {
    @Environment(AppModel.self) private var model
    @State private var clips: [HistoryClip] = []
    @State private var query = ""
    @State private var confirmClear = false
    @State private var freshId: String?

    var body: some View {
        NavigationStack {
            List {
                Group {
                    ScreenHeader(title: "History") {
                        Menu {
                            Button(role: .destructive) { confirmClear = true } label: { Label("Clear history", systemImage: "trash") }
                        } label: { Image(systemName: "ellipsis.circle").font(.title2).foregroundStyle(LP.primary).frame(minWidth: 44, minHeight: 44) }
                        .accessibilityLabel("More")
                    }
                    SearchField(text: $query, prompt: "Search history")
                    NoteBanner(icon: "lock.fill", text: Text("**Only on this iPhone.** Star to keep and sync."), tint: LP.primary)
                    pasteCard
                }
                .listRowInsets(EdgeInsets(top: 4, leading: 16, bottom: 4, trailing: 16))
                .listRowBackground(Color.clear)
                .listRowSeparator(.hidden)

                if clips.isEmpty {
                    VStack(spacing: 6) {
                        Text(query.isEmpty ? "Nothing here yet" : "No matches").font(.lpDisplay(.headline, weight: .bold))
                        Text("Copy something in another app, then come back or tap Paste.")
                            .font(.subheadline).foregroundStyle(LP.muted).multilineTextAlignment(.center)
                    }
                    .frame(maxWidth: .infinity).padding(.vertical, 30)
                    .listRowBackground(Color.clear).listRowSeparator(.hidden)
                }

                ForEach(clips) { c in
                    HistoryRow(clip: c, fresh: c.id == freshId, onStar: { Task { await star(c) } }, onCopy: { copy(c) })
                        .listRowInsets(EdgeInsets(top: 4, leading: 16, bottom: 4, trailing: 16))
                        .listRowBackground(Color.clear)
                        .listRowSeparator(.hidden)
                        .swipeActions(edge: .trailing) {
                            Button(role: .destructive) { Task { try? await model.core.removeClips(ids: [c.id]) } } label: {
                                Label("Remove", systemImage: "trash")
                            }
                        }
                        .swipeActions(edge: .leading) {
                            Button { Task { try? await model.core.setClipPinned(id: c.id, pinned: !c.pinned) } } label: {
                                Label(c.pinned ? "Unpin" : "Pin", systemImage: c.pinned ? "pin.slash" : "pin")
                            }.tint(LP.sun)
                        }
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .background(LP.bg)
            .navigationTitle("History")
            .toolbar(.hidden, for: .navigationBar)
            .confirmationDialog("Clear history on this iPhone?", isPresented: $confirmClear, titleVisibility: .visible) {
                Button("Clear history", role: .destructive) { Task { try? await model.core.clearHistory() } }
            } message: {
                Text("Pinned items stay. Favorites are not affected.")
            }
            .task(id: "\(query)|\(model.historyVersion)") { await load() }
        }
    }

    private var pasteCard: some View {
        HStack(spacing: 12) {
            Text("iPhone lets apps read the clipboard only when you ask. Tap Paste to add your latest copy.")
                .font(.subheadline).foregroundStyle(LP.muted)
                .frame(maxWidth: .infinity, alignment: .leading)
            PasteButton(supportedContentTypes: [.image, .url, .plainText]) { providers in
                Task {
                    guard let content = await PastedContent.load(from: providers) else { return }
                    await model.recordPasted(content)
                }
            }
            .buttonBorderShape(.capsule)
            .labelStyle(.titleAndIcon)
            .tint(LP.primary)
            .accessibilityIdentifier("history.paste")
        }
        .padding(14)
        .background(RoundedRectangle(cornerRadius: 18, style: .continuous).fill(LP.surface))
        .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).strokeBorder(LP.line))
    }

    private func load() async {
        guard let r = try? await model.core.history(search: query) else { return }
        let newest = r.first?.id
        if let newest, !clips.isEmpty, clips.first?.id != newest { freshId = newest }
        withAnimation(LP.spring) { clips = r }
        if freshId != nil {
            try? await Task.sleep(for: .seconds(1.4))
            freshId = nil
        }
    }

    private func star(_ c: HistoryClip) async {
        if c.favorited { model.show(String(localized: "Already in Favorites"), icon: "star.fill", tint: LP.sun); return }
        if c.sourceMissing { model.showError(CoreError.sourceMissing); return }
        do {
            let r = try await model.core.favoriteFromHistory(clipId: c.id)
            if let already = r.alreadyIn {
                model.show(String(localized: "Saved. Also in “\(already)”."), icon: "star.fill", tint: LP.sun)
            } else {
                model.show(model.savedMessage(), icon: "star.fill", tint: LP.sun)
            }
        } catch { model.showError(error) }
    }

    /// Copy again: text from the clip, files and images from the core's cached copy or the original.
    private func copy(_ c: HistoryClip) {
        Task {
            let content: ClipContent
            do { content = try await model.core.clipContent(id: c.id) } catch { model.showError(error); return }
            let pb = UIPasteboard.general
            switch content {
            case .text(let t):
                if c.kind == .link, let u = URL(string: t) { pb.url = u; pb.string = t } else { pb.string = t }
            case .file(let url):
                if c.kind == .image, let img = UIImage(contentsOfFile: url.path) {
                    pb.image = img
                } else if let provider = NSItemProvider(contentsOf: url) {
                    pb.setItemProviders([provider], localOnly: false, expirationDate: nil)
                } else {
                    model.show(String(localized: "This copy is no longer available. Star clips you want to keep."), icon: "star", tint: LP.sun)
                    return
                }
            case .unavailable:
                model.show(String(localized: "This copy is no longer available. Star clips you want to keep."), icon: "star", tint: LP.sun)
                return
            }
            ClipboardReader.markOwnWrite()
            model.show(String(localized: "Copied. Paste it in any app."), icon: "doc.on.doc.fill")
        }
    }
}

struct HistoryRow: View {
    let clip: HistoryClip
    var fresh = false
    let onStar: () -> Void
    let onCopy: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            KindTile(clip.kind, size: 40)
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 4) {
                    Text(clip.text).font(.subheadline.weight(.semibold)).foregroundStyle(LP.ink).lineLimit(2)
                    if clip.pinned { Image(systemName: "pin.fill").font(.caption2).foregroundStyle(LP.sun) }
                }
                Text(meta).font(.caption).foregroundStyle(clip.sourceMissing ? LP.danger : LP.muted).lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .combine)
            Button(action: onCopy) {
                Image(systemName: "doc.on.doc").font(.body.weight(.semibold)).foregroundStyle(LP.muted)
                    .frame(width: 44, height: 44).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Copy")
            StarButton(on: clip.favorited, disabled: clip.sourceMissing, action: onStar)
                .accessibilityIdentifier("history.star")
        }
        .padding(.vertical, 8).padding(.leading, 12).padding(.trailing, 4)
        .background(RoundedRectangle(cornerRadius: 18, style: .continuous).fill(LP.surface))
        .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).strokeBorder(LP.sun, lineWidth: fresh ? 3 : 0))
        .scaleEffect(fresh ? 1.02 : 1)
        .animation(LP.pop, value: fresh)
    }

    private var meta: String {
        if clip.sourceMissing { return String(localized: "Original file is missing") }
        return [Fmt.relative(clip.copiedAt), clip.sourceApp].compactMap { $0 }.joined(separator: " · ")
    }
}
