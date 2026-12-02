import SwiftUI
import PhotosUI
import UniformTypeIdentifiers
import CoreTransferable
import LocalPocketKit
import LocalPocketUI

/// "Add to Favorites": Paste (system paste control, no prompt), Photos, Files, note, link.
struct AddSheet: View {
    var defaultCollection: String?
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var path: [ComposeKind] = []
    @State private var photoItems: [PhotosPickerItem] = []
    @State private var showFiles = false
    @State private var detent: PresentationDetent = .medium

    var body: some View {
        NavigationStack(path: $path) {
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    Text("Add to Favorites").font(.lpDisplay(.title3, weight: .semibold)).padding(.bottom, 4)

                    OptionRow(kind: .text, title: "Paste from clipboard", subtitle: nil) {
                        PasteButton(supportedContentTypes: [.image, .url, .plainText, .fileURL]) { providers in
                            Task { await pasted(providers) }
                        }
                        .buttonBorderShape(.roundedRectangle(radius: LP.radiusM))
                        .labelStyle(.titleAndIcon)
                        .tint(LP.primary)
                        .accessibilityIdentifier("add.paste")
                    }

                    PhotosPicker(selection: $photoItems, maxSelectionCount: 20, matching: .any(of: [.images, .videos]),
                                 preferredItemEncoding: .current) {
                        OptionRow(kind: .image, title: "Photo or video", subtitle: "from Photos") { EmptyView() }
                    }
                    .buttonStyle(PressScaleStyle())
                    .accessibilityIdentifier("add.photos")

                    Button { showFiles = true } label: {
                        OptionRow(kind: .file, title: "File", subtitle: "from Files") { EmptyView() }
                    }
                    .buttonStyle(PressScaleStyle())
                    .accessibilityIdentifier("add.file")

                    Button { open(.note) } label: { OptionRow(kind: .code, title: "Write a note", subtitle: nil) { EmptyView() } }
                        .buttonStyle(PressScaleStyle())
                        .accessibilityIdentifier("add.note")

                    Button { open(.link) } label: { OptionRow(kind: .link, title: "Add a link", subtitle: nil) { EmptyView() } }
                        .buttonStyle(PressScaleStyle())
                        .accessibilityIdentifier("add.link")

                    Button { openReminders() } label: {
                        OptionRow(kind: .text, title: "Reminders", subtitle: "import lists") { EmptyView() }
                    }
                    .buttonStyle(PressScaleStyle())
                    .accessibilityIdentifier("add.reminders")

                    Text("In WeChat, Photos or Files you can also tap Share, then FaveShare.")
                        .font(.footnote).foregroundStyle(LP.muted).padding(.top, 4)
                }
                .padding(20)
            }
            .background(LP.surface)
            .toolbar(.hidden, for: .navigationBar)
            .navigationDestination(for: ComposeKind.self) { kind in
                if kind == .reminders {
                    RemindersImportView { dismiss() }.logScreen("Reminders import")
                } else {
                    ComposerView(kind: kind, initialCollection: defaultCollection) { dismiss() }.logScreen("Composer \(kind)")
                }
            }
        }
        .presentationDetents([.medium, .large], selection: $detent)
        .presentationDragIndicator(.visible)
        .presentationCornerRadius(28)
        .presentationBackground(LP.surface)
        .fileImporter(isPresented: $showFiles, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
            guard case .success(let urls) = result, !urls.isEmpty else { return }
            dismiss()
            Task { await model.importFiles(urls, collectionId: defaultCollection) }
        }
        .onChange(of: photoItems) { _, items in
            guard !items.isEmpty else { return }
            dismiss()
            Task { await model.importPhotos(items, collectionId: defaultCollection) }
        }
    }

    private func openReminders() {
        guard model.remindersImport.begin() else { dismiss(); return }
        open(.reminders)
    }

    private func open(_ kind: ComposeKind) {
        withAnimation(LP.spring) { detent = .large }
        path.append(kind)
    }

    private func pasted(_ providers: [NSItemProvider]) async {
        guard let content = await PastedContent.load(from: providers) else {
            model.show(String(localized: "The clipboard is empty."), icon: "doc.on.clipboard", tint: LP.tang)
            return
        }
        dismiss()
        await model.saveFavorite(from: content, collectionId: defaultCollection)
    }
}

enum ComposeKind: Hashable { case note, link, reminders }

/// One option in the add sheet.
struct OptionRow<Trailing: View>: View {
    let kind: FavoriteKind
    let title: LocalizedStringKey
    let subtitle: LocalizedStringKey?
    @ViewBuilder var trailing: Trailing

    var body: some View {
        HStack(spacing: 12) {
            KindTile(kind, size: 40)
            Text(title).font(.body.weight(.medium)).foregroundStyle(LP.ink)
            Spacer(minLength: 8)
            if let subtitle { Text(subtitle).font(.subheadline).foregroundStyle(LP.muted) }
            trailing
        }
        .padding(.horizontal, 12)
        .frame(minHeight: 58)
        .background(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).fill(LP.surface2))
        .overlay(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
        .contentShape(Rectangle())
    }
}

/// "New note" / "New link" composer with collection chips.
struct ComposerView: View {
    let kind: ComposeKind
    var initialCollection: String?
    let onDone: () -> Void
    @Environment(AppModel.self) private var model
    @State private var title = ""
    @State private var text = ""
    @State private var collectionId: String?
    @State private var error: String?
    @State private var saving = false
    @FocusState private var focus: Bool

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                field("Title") {
                    TextField("Optional", text: $title).textInputAutocapitalization(.sentences)
                        .accessibilityIdentifier("compose.title")
                }
                field(kind == .link ? "Link" : "Text") {
                    if kind == .link {
                        TextField("https://", text: $text)
                            .keyboardType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
                            .focused($focus)
                            .accessibilityIdentifier("compose.body")
                    } else {
                        TextField("Write the text you reuse", text: $text, axis: .vertical)
                            .lineLimit(6...14)
                            .focused($focus)
                            .accessibilityIdentifier("compose.body")
                    }
                }
                if let error {
                    Label(error, systemImage: "exclamationmark.circle.fill").font(.subheadline.weight(.semibold)).foregroundStyle(LP.danger)
                        .transition(.move(edge: .top).combined(with: .opacity))
                }
                VStack(alignment: .leading, spacing: 8) {
                    Text("Save to").font(.subheadline.weight(.semibold))
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            Chip(title: String(localized: "Unsorted"), selected: collectionId == nil) { collectionId = nil }
                            ForEach(model.collections) { c in
                                Chip(title: c.name, color: LP.collectionColor(c.colorIndex), selected: collectionId == c.id) { collectionId = c.id }
                            }
                        }
                        .padding(.vertical, 2)
                    }
                }
            }
            .padding(20)
        }
        .background(LP.surface)
        .navigationTitle(kind == .link ? "New link" : "New note")
        .keyboardDismissal()
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(.visible, for: .navigationBar)
        .toolbar {
            ToolbarItem(placement: .confirmationAction) {
                Button("Save") { ActivityLog.ui("Tapped Save"); save() }.bold().disabled(saving).accessibilityIdentifier("compose.save")
            }
        }
        .onAppear {
            collectionId = initialCollection
            focus = true
        }
        .animation(LP.spring, value: error)
    }

    private func field<C: View>(_ label: LocalizedStringKey, @ViewBuilder _ content: () -> C) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(label).font(.subheadline.weight(.semibold))
            content()
                .padding(.horizontal, 12).padding(.vertical, 12)
                .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(LP.surface2))
                .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(LP.line, lineWidth: 1.5))
        }
    }

    private func save() {
        let body = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !body.isEmpty else {
            error = kind == .link ? String(localized: "Add a link first.") : String(localized: "Write something first.")
            return
        }
        var stored = body
        if kind == .link {
            guard let u = TextClassifier.link(from: body) else { error = String(localized: "That doesn't look like a web link."); return }
            stored = u.absoluteString
        }
        saving = true
        Task {
            do {
                let k: FavoriteKind = kind == .link ? .link : (TextClassifier.looksLikeCode(stored) ? .code : .text)
                _ = try await model.core.createText(title: title.isEmpty ? nil : title, body: stored, kind: k, collectionId: collectionId)
                onDone()
                model.show(model.savedMessage(), icon: "paperplane.fill")
            } catch {
                saving = false
                self.error = (error as? LocalizedError)?.errorDescription ?? String(localized: "Couldn't save. Try again.")
            }
        }
    }
}

/// A photo or video exported from the Photos picker as its original file (no re-encoding,
/// streamed to disk; never loaded into memory as a whole).
struct PickedMedia: Transferable {
    let url: URL

    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(importedContentType: .movie) { try PickedMedia(copying: $0.file) }
        FileRepresentation(importedContentType: .image) { try PickedMedia(copying: $0.file) }
        FileRepresentation(importedContentType: .item) { try PickedMedia(copying: $0.file) }
    }

    /// The received file is deleted when the closure returns, so copy (clone) it into our temp folder.
    init(copying file: URL) throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("import-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let dest = dir.appendingPathComponent(file.lastPathComponent)
        try FileManager.default.copyItem(at: file, to: dest)
        url = dest
    }
}

extension AppModel {
    /// Photos → original files → core import (streamed and hashed by the core).
    func importPhotos(_ items: [PhotosPickerItem], collectionId: String?) async {
        show(items.count == 1 ? String(localized: "Saving in full quality…") : String(localized: "Saving \(items.count) items in full quality…"),
             icon: "photo.on.rectangle.angled", tint: LP.primary)
        var saved = 0
        for item in items {
            do {
                guard let media = try await item.loadTransferable(type: PickedMedia.self) else { continue }
                defer { try? FileManager.default.removeItem(at: media.url.deletingLastPathComponent()) }
                _ = try await core.importFile(at: media.url, title: nil, collectionId: collectionId)
                saved += 1
            } catch { showError(error) }
        }
        if saved > 0 {
            show(saved == 1 ? String(localized: "Photo saved in full quality") : String(localized: "\(saved) items saved in full quality"), icon: "photo.fill")
        }
    }

    /// Files app → core import under the security scope.
    func importFiles(_ urls: [URL], collectionId: String?) async {
        var saved = 0
        for url in urls {
            let scoped = url.startAccessingSecurityScopedResource()
            defer { if scoped { url.stopAccessingSecurityScopedResource() } }
            do {
                let r = try await core.importFile(at: url, title: nil, collectionId: collectionId)
                saved += 1
                if let already = r.alreadyIn { show(String(localized: "Already saved in “\(already)”. Added here too."), icon: "square.on.square") }
            } catch { showError(error) }
        }
        if saved > 0 { show(savedMessage(), icon: "doc.fill") }
    }

    /// Add sheet Paste → a favorite right away.
    func saveFavorite(from content: PastedContent, collectionId: String?) async {
        do {
            switch content {
            case .text(let s):
                _ = try await core.createText(title: nil, body: s, kind: TextClassifier.looksLikeCode(s) ? .code : .text, collectionId: collectionId)
            case .link(let u):
                _ = try await core.createText(title: nil, body: u.absoluteString, kind: .link, collectionId: collectionId)
            case .file(let u):
                defer { try? FileManager.default.removeItem(at: u.deletingLastPathComponent()) }
                _ = try await core.importFile(at: u, title: nil, collectionId: collectionId)
            }
            show(String(localized: "Pasted into Favorites"), icon: "doc.on.clipboard.fill")
        } catch { showError(error) }
    }
}
