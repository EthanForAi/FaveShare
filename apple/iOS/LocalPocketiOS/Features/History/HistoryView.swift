import SwiftUI
import UniformTypeIdentifiers
import QuickLook
import LocalPocketKit
import LocalPocketUI

/// History tab (TC45): captured on app open and with the Paste button. Never synced.
struct HistoryView: View {
    /// The file shown in Quick Look.
    @State private var previewURL: URL?
    /// A received file tapped before it was downloaded: opened once it is here.
    @State private var openWhenDownloaded: String?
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
                        Text(query.isEmpty ? "Nothing here yet" : "No matches").font(.headline)
                        Text("Copy something in another app, then come back or tap Paste.")
                            .font(.subheadline).foregroundStyle(LP.muted).multilineTextAlignment(.center)
                    }
                    .frame(maxWidth: .infinity).padding(.vertical, 30)
                    .listRowBackground(Color.clear).listRowSeparator(.hidden)
                }

                ForEach(clips) { c in
                    HistoryRow(clip: c, fresh: c.id == freshId, onStar: { Task { await star(c) } }, onCopy: { copy(c) },
                               onDownload: { download(c) }, onOpen: c.kind.isTextual ? nil : { open(c) })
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
                            }.tint(LP.primary)
                        }
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .background(LP.bg)
            .navigationTitle("History")
            .keyboardDismissal()
            .toolbar(.hidden, for: .navigationBar)
            .confirmationDialog("Clear history on this iPhone?", isPresented: $confirmClear, titleVisibility: .visible) {
                Button("Clear history", role: .destructive) { Task { try? await model.core.clearHistory() } }
            } message: {
                Text("Pinned items stay. Favorites are not affected.")
            }
            .task(id: "\(query)|\(model.historyVersion)") { await load() }
            .quickLookPreview($previewURL)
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
        .background(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).fill(LP.surface))
        .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line))
    }

    private func load() async {
        guard let r = try? await model.core.history(search: query) else { return }
        let newest = r.first?.id
        if let newest, !clips.isEmpty, clips.first?.id != newest { freshId = newest }
        withAnimation(LP.spring) { clips = r }
        // Tapped before it was here: open it as soon as the download finished.
        if let id = openWhenDownloaded, let c = r.first(where: { $0.id == id }) {
            if c.receivedFile?.downloaded == true { openWhenDownloaded = nil; open(c) }
            else if c.receivedFile == nil { openWhenDownloaded = nil }
        }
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

    /// Show an image, video or file right here (Quick Look). One still on another device is
    /// downloaded first and opens when it arrives.
    private func open(_ c: HistoryClip) {
        if let r = c.receivedFile, !r.downloaded {
            openWhenDownloaded = c.id
            if !r.requested { download(c) }
            return
        }
        Task {
            guard case .file(let url) = (try? await model.core.clipContent(id: c.id)) ?? .unavailable else {
                model.show(String(localized: "This copy is no longer available. Star clips you want to keep."), icon: "star", tint: LP.sun)
                return
            }
            previewURL = ClipFiles.named(url, clip: c)
        }
    }

    /// Download an image or file copied on another of your devices.
    private func download(_ c: HistoryClip) {
        Task {
            do {
                try await model.core.downloadClip(id: c.id)
                model.show(String(localized: "Downloading from \(c.fromDevice ?? String(localized: "your other device"))…"), icon: "arrow.down.circle", tint: LP.sky)
                await load()
            } catch { model.showError(error) }
        }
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
    var onDownload: () -> Void = {}
    /// Tap to view an image, video or file in the app.
    var onOpen: (() -> Void)? = nil

    var body: some View {
        HStack(spacing: 10) {
            if let onOpen {
                Button(action: onOpen) { summary.contentShape(Rectangle()) }
                    .buttonStyle(PressScaleStyle(scale: 0.98))
                    .accessibilityHint(Text("Shows it here"))
                    .accessibilityIdentifier("history.open")
            } else {
                summary
            }
            if let r = clip.receivedFile, !r.downloaded {
                if r.requested {
                    ProgressView().frame(width: 44, height: 44).accessibilityLabel(Text("Downloading"))
                } else {
                    Button(action: onDownload) {
                        Image(systemName: "arrow.down.circle").font(.title3.weight(.semibold)).foregroundStyle(LP.primary)
                            .frame(width: 44, height: 44).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(Text("Download"))
                    .accessibilityIdentifier("history.download")
                }
            } else {
                Button(action: onCopy) {
                    Image(systemName: "doc.on.doc").font(.body.weight(.semibold)).foregroundStyle(LP.muted)
                        .frame(width: 44, height: 44).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Copy")
                StarButton(on: clip.favorited, disabled: clip.sourceMissing, action: onStar)
                    .accessibilityIdentifier("history.star")
            }
        }
        .padding(.vertical, 8).padding(.leading, 12).padding(.trailing, 4)
        .background(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).fill(fresh ? LP.primarySoft : LP.surface))
        .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(fresh ? LP.primary.opacity(0.5) : LP.line, lineWidth: 1))
        .animation(.easeOut(duration: 0.4), value: fresh)
    }

    private var summary: some View {
        HStack(spacing: 10) {
            ClipThumb(clip: clip)
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 4) {
                    Text(clip.text).font(.subheadline.weight(.medium)).foregroundStyle(LP.ink).lineLimit(2)
                    if clip.pinned { Image(systemName: "pin.fill").font(.caption2).foregroundStyle(LP.muted) }
                }
                Text(meta).font(.caption).foregroundStyle(clip.sourceMissing ? LP.danger : LP.muted).lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .combine)
        }
    }

    private var meta: String {
        if clip.sourceMissing { return String(localized: "Original file is missing") }
        var parts: [String] = [Fmt.relative(clip.copiedAt)]
        if let from = clip.fromDevice { parts.append(String(localized: "From \(from)")) }
        if let app = clip.sourceApp { parts.append(app) }
        if let r = clip.receivedFile {
            let until = r.expiresAt.formatted(date: .omitted, time: .shortened)
            parts.append(r.downloaded ? String(localized: "Here until \(until)") : String(localized: "Download until \(until)"))
        }
        return parts.joined(separator: " · ")
    }
}
