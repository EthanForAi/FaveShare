import SwiftUI
import AVKit
import Quartz
import LocalPocketKit
import LocalPocketUI

/// Right column: preview, title, actions, conflict, collection/tags/notes, "Where it lives".
struct FavoriteDetailPanel: View {
    @Environment(AppEnvironment.self) private var env
    let detail: FavoriteDetail

    @State private var title = ""
    @State private var notes = ""
    /// What the two fields were filled from: only what differs from it was typed here.
    @State private var titleStart: FavoriteDetail?
    @State private var notesStart = ""
    /// Something arrived while a field had the keyboard, which does not follow then.
    @State private var missed = false
    @State private var newTag = ""
    @FocusState private var titleFocused: Bool
    @FocusState private var notesFocused: Bool

    var body: some View {
        let lib = env.library
        let s = detail.summary
        let expanded = lib.expandedDetail?.id == s.id
        let editing = s.kind.hasTextPreview && lib.isEditingBody(s.id)
        VStack(spacing: 0) {
            // Title and actions stay put above the scrolling part, so Copy is in the same place
            // whatever the preview's height.
            VStack(alignment: .leading, spacing: 10) {
                VStack(alignment: .leading, spacing: 3) {
                    HStack(alignment: .top, spacing: 8) {
                        TextField("Title", text: $title, axis: .vertical)
                            .textFieldStyle(.plain)
                            .font(LP.display(17, .semibold))
                            .lineLimit(1...3)
                            .focused($titleFocused)
                            .onSubmit { commitTitle() }
                            .onChange(of: titleFocused) { _, f in if !f { commitTitle() } }
                            .accessibilityLabel(Text("Title"))
                        if s.kind.hasTextPreview { ExpandTextButton(expanded: false) }
                    }
                    Text(meta).font(.system(size: 12)).foregroundStyle(LP.muted)
                    if detail.team {
                        Label("Shared with team", systemImage: "person.2.fill")
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(LP.primary)
                            .padding(.top, 2)
                    }
                }
                actions
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 16)
            .padding(.top, 14)
            .padding(.bottom, 12)
            Divider().overlay(LP.line)
            if expanded {
                // The text fills the window, above this panel. One editor at a time: a covered one
                // would keep its undo steps for a text that has changed, and make long texts slow.
                Color.clear
            } else if editing {
                // The editor takes the whole panel; collection, tags and notes are back after it.
                VStack(alignment: .trailing, spacing: 10) {
                    ConflictAboveText(detail: detail)
                    BodyEditor(id: s.id, code: s.kind == .code, place: 0, opening: lib.bodyOpenings[s.id] ?? 0)
                        .id([lib.bodyOpenings[s.id] ?? 0, lib.expandedCount])   // new after Collapse, without old undo steps
                    BodyEditorButtons(id: s.id)
                }
                .padding(16)
            } else {
            GeometryReader { panel in
            ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                PreviewBox(detail: detail, textHeight: PreviewBox.textHeight(panel: panel.size.height))
                    .onDrag { lib.dragProvider(for: s) }

                if let p = lib.transfers[s.id] {
                    Card(title: "Receiving the file") {
                        ProgressView(value: p).tint(LP.primary)
                        Text("\(Int(p * 100))% · checked before it's shown as ready").font(.system(size: 12)).foregroundStyle(LP.muted)
                    }
                } else if let reason = lib.pausedTransfers[s.id], s.localState != .local {
                    Card(title: "Download paused") {
                        Text(Fmt.pauseReason(reason)).font(.system(size: 12)).foregroundStyle(LP.muted)
                    }
                }

                if let c = detail.conflict { ConflictCard(conflict: c, favoriteId: s.id) }

                properties

                Card(title: "Where it lives") {
                    ForEach(detail.deliveries) { d in
                        HStack(spacing: 10) {
                            Image(systemName: d.deviceKind.symbol).foregroundStyle(LP.muted).frame(width: 18)
                            Text(d.deviceName).font(.system(size: 13, weight: .medium)).lineLimit(1)
                            Spacer(minLength: 6)
                            HStack(spacing: 4) {
                                if d.ok { Image(systemName: "checkmark.circle.fill").font(.system(size: 10)) }
                                Text(Fmt.deliveryLine(d)).lineLimit(1)
                            }
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(d.ok ? LP.mint : (s.delivery == .conflict ? LP.coral : LP.tang))
                        }
                        .accessibilityElement(children: .combine)
                    }
                }
            }
            .padding(16)
            }
            }
            }
        }
        .onAppear(perform: syncState)
        .onChange(of: detail) { _, _ in syncState() }
        // The notes field goes away under the editor, and with it the moment it would have saved.
        .onChange(of: expanded || editing) { _, covered in if covered { commitNotes() } else if missed { syncState() } }
    }

    private var meta: String {
        let s = detail.summary
        var parts = [s.kind.localizedName]
        if let info = detail.info { parts.append(info) }
        if let who = detail.addedBy {
            parts.append(String(localized: "added \(Fmt.day(detail.createdAt)) by \(who)"))
        } else {
            parts.append(String(localized: "added \(Fmt.day(detail.createdAt)) on \(detail.originDeviceName)"))
        }
        return parts.joined(separator: " · ")
    }

    private func syncState() {
        missed = titleFocused || notesFocused
        if !titleFocused { title = detail.summary.title; titleStart = detail }
        if !notesFocused { notes = detail.notes; notesStart = detail.notes }
    }

    /// Saves a typed title. Nothing typed, nothing written: the field shows what arrived meanwhile.
    private func commitTitle() {
        let t = title.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let start = titleStart, title != start.summary.title, t != start.summary.title, !t.isEmpty else {
            if missed { syncState() }
            return
        }
        var saved = start
        saved.summary.title = t
        saved.conflict = nil   // a version kept by this save counts as not seen yet
        titleStart = saved
        missed = false
        Task {
            if await !env.library.rename(from: start, title: t), titleStart == saved { titleStart = start }
        }
    }

    /// Saves typed notes; the last ones written win. Nothing typed, nothing written.
    private func commitNotes() {
        guard notes != notesStart else {
            if missed { syncState() }
            return
        }
        let id = detail.id, n = notes, start = notesStart
        notesStart = n
        missed = false
        Task {
            if await !env.library.updateNotes(id: id, notes: n), notesStart == n { notesStart = start }
        }
    }

    private var actions: some View {
        let lib = env.library
        let s = detail.summary
        return HStack(spacing: 6) {
            Button { Task { await lib.copy(ids: [s.id]) } } label: {
                Label(s.kind.isTextual ? "Copy" : "Copy file", systemImage: "doc.on.doc")
            }
            .buttonStyle(.primaryPill)
            .keyboardShortcut("c", modifiers: [.command, .shift])
            .help(Text("Copy (⇧⌘C)"))
            .disabled(!s.kind.isTextual && s.localState != .local)
            ShareButton { view in Task { await lib.share(ids: [s.id], from: view) } }
            IconButton(symbol: s.pinned ? "pin.fill" : "pin", label: s.pinned ? "Unpin" : "Pin to top", tint: s.pinned ? LP.primary : LP.ink, filled: s.pinned) {
                Task { await lib.togglePin(id: s.id) }
            }
            if !s.kind.isTextual, let url = detail.fileURL {
                IconButton(symbol: "arrow.up.forward.app", label: "Open in its app") { lib.openFile(url) }
                IconButton(symbol: "folder", label: "Show in Finder") { Task { await lib.showInFinder(ids: [s.id]) } }
            }
            IconButton(symbol: "trash", label: "Delete", tint: LP.danger) { lib.requestDelete(ids: [s.id]) }
            Spacer(minLength: 0)
        }
    }

    private var properties: some View {
        let lib = env.library
        let s = detail.summary
        return Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 10, verticalSpacing: 10) {
            GridRow {
                label("Collection")
                Picker("Collection", selection: Binding(get: { s.collectionId ?? "" }, set: { v in Task { await lib.move(ids: [s.id], to: v.isEmpty ? nil : v) } })) {
                    Text("Unsorted").tag("")
                    Divider()
                    ForEach(lib.collections) { c in Text(c.name).tag(c.id) }
                }
                .labelsHidden()
                .pickerStyle(.menu)
            }
            GridRow(alignment: .top) {
                label("Tags")
                VStack(alignment: .leading, spacing: 6) {
                    FlowLayout(spacing: 5) {
                        ForEach(detail.tags, id: \.self) { tag in
                            HStack(spacing: 3) {
                                Text("#\(tag)")
                                Button { removeTag(tag) } label: { Image(systemName: "xmark").font(.system(size: 8, weight: .bold)) }
                                    .buttonStyle(.plain)
                                    .accessibilityLabel(Text("Remove tag \(tag)"))
                            }
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(LP.ink)
                            .padding(.horizontal, 8).padding(.vertical, 3)
                            .background(LP.surface2, in: RoundedRectangle(cornerRadius: 5, style: .continuous))
                            .overlay(RoundedRectangle(cornerRadius: 5, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
                        }
                    }
                    TextField("Add a tag", text: $newTag)
                        .textFieldStyle(.plain)
                        .font(.system(size: 12.5))
                        .onSubmit(addTag)
                        .accessibilityLabel(Text("Add a tag"))
                }
            }
            GridRow {
                label("Size")
                Text(Fmt.size(of: detail)).font(.system(size: 13))
            }
            if let name = detail.filename, name != s.title {
                GridRow {
                    label("File")
                    Text(name).font(.system(size: 13)).lineLimit(2).textSelection(.enabled)
                }
            }
            GridRow(alignment: .top) {
                label("Notes")
                TextField("Add a note", text: $notes, axis: .vertical)
                    .textFieldStyle(.plain)
                    .font(.system(size: 13))
                    .lineLimit(1...6)
                    .focused($notesFocused)
                    .onSubmit(commitNotes)
                    .onChange(of: notesFocused) { _, f in if !f { commitNotes() } }
                    .accessibilityLabel(Text("Notes"))
            }
        }
        .font(.system(size: 13))
    }

    private func label(_ text: LocalizedStringKey) -> some View {
        Text(text).foregroundStyle(LP.muted).frame(width: 74, alignment: .leading)
    }

    private func addTag() {
        let t = newTag.trimmingCharacters(in: .whitespaces)
        guard !t.isEmpty else { return }
        newTag = ""
        let id = detail.id, tags = detail.tags + t.split(separator: ",").map(String.init)
        Task { await env.library.setTags(id: id, tags: tags) }
    }

    private func removeTag(_ tag: String) {
        let id = detail.id, tags = detail.tags.filter { $0 != tag }
        Task { await env.library.setTags(id: id, tags: tags) }
    }
}

// MARK: Preview

/// Per-kind preview: text, link, image, video (AVKit), files (QuickLook).
struct PreviewBox: View {
    @Environment(AppEnvironment.self) private var env
    let detail: FavoriteDetail
    /// The tallest the text gets here; a longer one scrolls inside.
    let textHeight: CGFloat
    @State private var playing = false
    @State private var quickLook = false
    @State private var thumbnail: NSImage?

    /// Text gets the panel's height except for a strip that shows there is more below it (and
    /// gives the pointer a place to scroll the panel).
    static func textHeight(panel: CGFloat) -> CGFloat { max(200, panel - 110) }

    var body: some View {
        let s = detail.summary
        Group {
            switch s.kind {
            case .text, .code: textPreview(code: s.kind == .code)
            case .link: linkPreview
            case .image: imagePreview
            case .video: videoPreview
            case .file: filePreview
            }
        }
        .task(id: PreviewKey(file: detail.fileURL, thumb: s.thumbnailURL)) {
            // The core's JPEG thumbnail first (fast, also for files not on this Mac), then
            // QuickLook on the file itself; nil → the KindTile / media card.
            thumbnail = nil
            if let t = s.thumbnailURL, let img = await ImageLoader.shared.image(at: t) { thumbnail = img }
            if s.kind == .image, let url = detail.fileURL, let full = await ImageLoader.shared.image(at: url, maxPixel: 1400) {
                thumbnail = full
            } else if thumbnail == nil, let url = detail.fileURL, s.kind != .link {
                thumbnail = await ThumbnailService.shared.thumbnail(for: url)
            }
        }
    }

    private func textPreview(code: Bool) -> some View {
        ScrollView {
            Text(detail.body ?? "")
                .font(.lpBody(code: code))
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(14)
                .padding(.trailing, 26)
        }
        .frame(maxHeight: textHeight)
        .fixedSize(horizontal: false, vertical: true)
        .background(LP.surface, in: RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
        .overlay(alignment: .topTrailing) {
            IconButton(symbol: "pencil", label: "Edit text") { env.library.beginEditingBody(detail) }
                .controlSize(.small)
                .padding(6)
        }
    }

    private var linkPreview: some View {
        let url = URL(string: detail.body ?? "")
        return VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                KindTile(.link, size: 44)
                VStack(alignment: .leading, spacing: 2) {
                    Text(url?.host ?? detail.body ?? "").font(.system(size: 14, weight: .semibold)).lineLimit(1)
                    Text(detail.body ?? "").font(.system(size: 12)).foregroundStyle(LP.muted).lineLimit(2).textSelection(.enabled)
                }
            }
            if let url {
                Button { ActivityLog.ui("Tapped Open link"); NSWorkspace.shared.open(url) } label: { Label("Open link", systemImage: "safari") }
                    .buttonStyle(.ghostPill)
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(LP.surface, in: RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
    }

    @ViewBuilder private var imagePreview: some View {
        if let image = thumbnail, image.isValid {
            Image(nsImage: image)
                .resizable()
                .scaledToFit()
                // Grows with the inspector when the user widens it.
                .frame(maxWidth: .infinity, maxHeight: 460)
                .clipShape(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line, lineWidth: LP.hairline))
                .frame(maxWidth: .infinity)
                .accessibilityLabel(Text("Image preview"))
        } else {
            MediaCard(detail: detail, thumbnail: thumbnail, play: nil)
        }
    }

    @ViewBuilder private var videoPreview: some View {
        if playing, let url = detail.fileURL {
            VideoPlayer(player: AVPlayer(url: url))
                .frame(height: 200)
                .clipShape(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
        } else {
            MediaCard(detail: detail, thumbnail: thumbnail, play: detail.fileURL == nil ? nil : { playing = true })
        }
    }

    @ViewBuilder private var filePreview: some View {
        VStack(alignment: .leading, spacing: 10) {
            if quickLook, let url = detail.fileURL {
                QuickLookPreview(url: url)
                    .frame(height: 280)
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            } else {
                HStack(spacing: 12) {
                    if let thumbnail {
                        Image(nsImage: thumbnail).resizable().scaledToFit().frame(width: 52, height: 52)
                    } else {
                        KindTile(.file, size: 52)
                    }
                    VStack(alignment: .leading, spacing: 2) {
                        Text(detail.filename ?? detail.summary.title).font(.system(size: 14, weight: .semibold)).lineLimit(2)
                        Text(detail.summary.subtitle).font(.system(size: 12)).foregroundStyle(LP.muted)
                    }
                }
            }
            if detail.fileURL != nil {
                Button { withAnimation(LP.spring) { quickLook.toggle() } } label: {
                    Label(quickLook ? "Hide preview" : "Quick Look", systemImage: "eye")
                }
                .buttonStyle(.ghostPill)
            } else {
                Text("Not on this Mac yet").font(.system(size: 12, weight: .semibold)).foregroundStyle(LP.tang)
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(LP.surface, in: RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
    }
}

/// Identity of what a preview shows, so it reloads when the file or thumbnail changes.
private struct PreviewKey: Hashable {
    let file: URL?
    let thumb: URL?
}

/// Media card for an image/video without a renderable file: the cover when there is one,
/// otherwise a quiet surface with the type tile.
struct MediaCard: View {
    let detail: FavoriteDetail
    let thumbnail: NSImage?
    let play: (() -> Void)?

    var body: some View {
        let s = detail.summary
        ZStack(alignment: .bottomLeading) {
            LP.surface2
            if thumbnail == nil {
                KindTile(s.kind, size: 44).frame(maxWidth: .infinity, maxHeight: .infinity).offset(y: -18)
            }
            if let thumbnail {
                // Color.clear keeps the cover's size; a filled image alone would grow the ZStack and
                // push the title below the clipped edge.
                Color.clear
                    .overlay(Image(nsImage: thumbnail).resizable().scaledToFill())
                    .clipped()
                LinearGradient(colors: [.clear, .black.opacity(0.55)], startPoint: .center, endPoint: .bottom)
            }
            VStack(alignment: .leading, spacing: 2) {
                Text((s.title as NSString).deletingPathExtension).font(LP.display(15, .semibold)).lineLimit(2)
                Text(s.subtitle).font(.system(size: 12)).opacity(0.85)
            }
            .foregroundStyle(thumbnail == nil ? LP.ink : .white)
            .padding(14)
            if let play {
                Button(action: play) {
                    Image(systemName: "play.fill")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(.white)
                        .frame(width: 38, height: 38)
                        .background(.black.opacity(0.45), in: Circle())
                        .overlay(Circle().strokeBorder(.white.opacity(0.35), lineWidth: 1))
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Text("Play video"))
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .padding(14)
            }
        }
        .frame(height: 150)
        .frame(maxWidth: .infinity)
        .clipShape(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
        .accessibilityElement(children: .contain)
    }
}

/// QuickLook preview (`QLPreviewView`) for PDFs, documents and other files.
struct QuickLookPreview: NSViewRepresentable {
    let url: URL

    func makeNSView(context: Context) -> QLPreviewView {
        let v = QLPreviewView(frame: .zero, style: .compact) ?? QLPreviewView()
        v.autostarts = true
        v.shouldCloseWithWindow = false
        v.previewItem = url as NSURL
        return v
    }

    func updateNSView(_ v: QLPreviewView, context: Context) {
        if (v.previewItem as? NSURL) as URL? != url { v.previewItem = url as NSURL }
    }

    static func dismantleNSView(_ v: QLPreviewView, coordinator: ()) { v.close() }
}

// MARK: Conflict

/// "Edited on both devices": both versions are kept until the user picks one (TC15).
struct ConflictCard: View {
    @Environment(AppEnvironment.self) private var env
    let conflict: ConflictInfo
    let favoriteId: String
    /// `a` is the text this device has now. Above an editor that holds it, the other one comes first.
    var otherFirst = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(LP.coral)
                Text("Edited on both devices").font(.system(size: 13, weight: .semibold))
            }
            Text("Both versions are safe. Choose the one to keep.").font(.system(size: 12.5)).foregroundStyle(LP.muted)
            if otherFirst { version(conflict.b, choice: .b) }
            version(conflict.a, choice: .a)
            if !otherFirst { version(conflict.b, choice: .b) }
            Button("Keep both as separate favorites") { ActivityLog.ui("Tapped Keep both as separate favorites"); Task { await env.library.resolveConflict(id: favoriteId, choice: .keepBoth) } }
                .buttonStyle(.textPill)
        }
        .padding(12)
        .background(LP.coral.opacity(0.06), in: RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.coral.opacity(0.45), lineWidth: 1))
        .accessibilityElement(children: .contain)
        .accessibilityLabel(Text("Edited on both devices"))
    }

    private func version(_ v: ConflictVersion, choice: ConflictChoice) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("\(v.deviceName) · \(Fmt.dayTime(v.editedAt))").font(.system(size: 12, weight: .semibold)).foregroundStyle(LP.muted)
            Text(v.text).font(.system(size: 13)).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            Button("Keep this one") { ActivityLog.ui("Tapped Keep this one"); Task { await env.library.resolveConflict(id: favoriteId, choice: choice) } }
                .buttonStyle(.ghostPill)
                .accessibilityLabel(Text("Keep the \(v.deviceName) version"))
        }
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(LP.surface, in: RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
    }
}
