import AppKit
import Observation
import LocalPocketKit

/// Which notes were imported already, so importing again adds only new notes and updates the
/// ones edited in Notes since. One file per Mac, next to the library (`notes-import.json`).
final class NotesImportLedger {
    struct Entry: Codable, Equatable {
        /// The text favorite made from the note (nil when only its images or files were saved).
        var favoriteId: String?
        /// The note's modification date when it was imported or last updated.
        var modified: Date
    }

    let url: URL
    private(set) var entries: [String: Entry] = [:]

    init(url: URL) {
        self.url = url
        if let data = try? Data(contentsOf: url), let e = try? JSONDecoder().decode([String: Entry].self, from: data) { entries = e }
    }

    subscript(noteId: String) -> Entry? {
        get { entries[noteId] }
        set { entries[noteId] = newValue }
    }

    func save() {
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        if let data = try? JSONEncoder().encode(entries) { try? data.write(to: url, options: .atomic) }
    }
}

/// "Import from Apple Notes…": ask for access, pick folders, copy the notes into Favorites.
@MainActor
@Observable
final class NotesImportModel {
    enum Phase: Equatable {
        case intro, connecting, denied, notesMissing, choose, importing, done
        case failed(String)
    }

    struct FolderRow: Identifiable, Equatable {
        var folder: NotesFolder
        var depth: Int
        var selected: Bool
        var id: String { folder.id }
    }

    struct Summary: Equatable {
        /// New text or link favorites.
        var created = 0
        /// Favorites updated because the note changed in Notes since the last import.
        var updated = 0
        /// Images embedded in notes, saved as image favorites.
        var images = 0
        /// File attachments Notes exported, saved as file favorites.
        var files = 0
        /// Unchanged notes imported before.
        var unchanged = 0
        /// Notes imported before whose favorite was deleted in FaveShare (not brought back).
        var deletedHere = 0
        var locked = 0
        var empty = 0
        /// Attachments Notes would not hand out (photos, scans, drawings…) in notes that came in.
        var attachmentsLeft = 0
        /// Notes with no text whose photos or scans Notes would not hand out: nothing came in.
        var photosOnly = 0
        var failed = 0
        var collectionsCreated = 0

        var notesImported: Int { created + updated }
        var favoritesAdded: Int { created + images + files }
    }

    static let pageSize = 50

    var isPresented = false
    private(set) var phase: Phase = .intro
    var rows: [FolderRow] = []
    /// Each Notes folder becomes a collection of the same name (existing ones are reused).
    var foldersAsCollections = true
    /// With `foldersAsCollections` off: where every note goes ("" = Unsorted).
    var targetCollectionId = ""
    private(set) var collections: [CollectionInfo] = []
    private(set) var done = 0
    private(set) var total = 0
    private(set) var summary = Summary()
    /// The collection to show after importing (when everything went into one).
    private(set) var resultCollectionId: String?
    private(set) var lastError: String?

    @ObservationIgnored let core: any LocalPocketCore
    @ObservationIgnored let source: any NotesSource
    @ObservationIgnored let ledger: NotesImportLedger
    @ObservationIgnored var requirePaid: () -> Bool = { true }
    /// Refreshes the library when an import ends.
    @ObservationIgnored var onFinished: () async -> Void = {}
    @ObservationIgnored private var cancelRequested = false
    @ObservationIgnored private var scratch: URL?

    init(core: any LocalPocketCore, source: any NotesSource, ledgerURL: URL) {
        self.core = core
        self.source = source
        self.ledger = NotesImportLedger(url: ledgerURL)
    }

    // MARK: Flow

    /// File › Import from Apple Notes…
    func begin() {
        guard requirePaid() else { return }
        guard phase != .importing else { isPresented = true; return }
        phase = .intro
        rows = []
        summary = Summary()
        lastError = nil
        isPresented = true
    }

    func close() {
        if phase == .importing { cancelRequested = true }
        isPresented = false
    }

    /// Asks for access and lists the folders.
    func connect() async {
        phase = .connecting
        switch await source.requestAccess() {
        case .granted: await loadFolders()
        case .denied: phase = .denied
        case .notesMissing: phase = .notesMissing
        case .failed(let message): phase = .failed(message)
        }
    }

    func loadFolders() async {
        do {
            let folders = try source.folders()
            rows = Self.tree(folders)
            collections = (try? await core.collections()) ?? []
            if !targetCollectionId.isEmpty, !collections.contains(where: { $0.id == targetCollectionId }) { targetCollectionId = "" }
            phase = .choose
        } catch NotesError.notPermitted {
            phase = .denied
        } catch {
            phase = .failed(error.localizedDescription)
        }
    }

    func openAutomationSettings() {
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Automation") {
            NSWorkspace.shared.open(url)
        }
    }

    var selectedNoteCount: Int { rows.filter(\.selected).reduce(0) { $0 + $1.folder.noteCount } }
    var showsAccounts: Bool { Set(rows.map(\.folder.accountId)).count > 1 }
    var allSelected: Bool { rows.contains { $0.folder.noteCount > 0 } && rows.allSatisfy { $0.selected || $0.folder.noteCount == 0 } }

    func setAll(_ on: Bool) {
        for i in rows.indices where rows[i].folder.noteCount > 0 { rows[i].selected = on }
    }

    func cancel() { cancelRequested = true }

    /// Folders in tree order (parents before children), with depth; folders with notes are ticked
    /// except Recently Deleted.
    static func tree(_ folders: [NotesFolder]) -> [FolderRow] {
        let ids = Set(folders.map(\.id))
        var children: [String: [NotesFolder]] = [:]
        var roots: [NotesFolder] = []
        for f in folders {
            if let p = f.parentId, ids.contains(p), p != f.id { children[p, default: []].append(f) } else { roots.append(f) }
        }
        var out: [FolderRow] = []
        var visited = Set<String>()
        func add(_ f: NotesFolder, _ depth: Int) {
            guard visited.insert(f.id).inserted else { return }
            out.append(FolderRow(folder: f, depth: depth, selected: f.noteCount > 0 && !f.isRecentlyDeleted))
            for c in children[f.id] ?? [] { add(c, depth + 1) }
        }
        roots.forEach { add($0, 0) }
        // Anything left (a parent cycle) still shows, at the top level.
        folders.filter { !visited.contains($0.id) }.forEach { add($0, 0) }
        return out
    }

    // MARK: Importing

    func startImport() async {
        guard phase == .choose, requirePaid() else { return }
        let chosen = rows.filter { $0.selected && $0.folder.noteCount > 0 }
        guard !chosen.isEmpty else { return }
        phase = .importing
        cancelRequested = false
        summary = Summary()
        lastError = nil
        done = 0
        total = chosen.reduce(0) { $0 + $1.folder.noteCount }
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("FaveShare-NotesImport-\(UUID().uuidString)", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        scratch = dir
        defer {
            try? FileManager.default.removeItem(at: dir)
            scratch = nil
            ledger.save()
        }
        collections = (try? await core.collections()) ?? collections
        let trashed = Set(((try? await core.trash()) ?? []).map(\.id))
        var folderCollection: [String: String?] = [:]
        var used = Set<String?>()

        folders: for row in chosen {
            let folder = row.folder
            let target: String?
            if foldersAsCollections {
                do {
                    target = try await collection(for: folder, chosen: Set(chosen.map(\.id)), map: &folderCollection)
                } catch {
                    lastError = error.localizedDescription
                    summary.failed += folder.noteCount
                    done += folder.noteCount
                    continue
                }
            } else {
                target = targetCollectionId.isEmpty ? nil : targetCollectionId
            }
            used.insert(target)
            var start = 1
            while !cancelRequested {
                let page: [NotesNote]
                do {
                    page = try source.notes(inFolder: folder.id, from: start, count: Self.pageSize)
                } catch {
                    lastError = error.localizedDescription
                    if case NotesError.notPermitted = error { phase = .denied; await onFinished(); return }
                    break
                }
                for note in page {
                    if cancelRequested { break folders }
                    await importNote(note, into: target, trashed: trashed)
                    done += 1
                }
                if page.count < Self.pageSize { break }
                start += page.count
                await Task.yield()
            }
            if cancelRequested { break }
        }
        resultCollectionId = used.count == 1 ? used.first ?? nil : nil
        phase = .done
        await onFinished()
    }

    /// The collection for a folder: an existing one with the same name at the same level, or a
    /// new one ("Only me", like every new collection). A folder nested in a chosen folder goes
    /// inside that folder's collection.
    private func collection(for folder: NotesFolder, chosen: Set<String>, map: inout [String: String?]) async throws -> String? {
        if let known = map[folder.id] { return known }
        var parent: String?
        if let p = folder.parentId, chosen.contains(p), let pf = rows.first(where: { $0.id == p })?.folder, p != folder.id {
            parent = try await collection(for: pf, chosen: chosen, map: &map)
        }
        let name = Self.collectionName(folder.name)
        if let existing = collections.first(where: { $0.parentId == parent && Self.sameName($0.name, name) }) {
            map[folder.id] = existing.id
            return existing.id
        }
        let id = try await core.createCollection(name: name, parentId: parent)
        collections.append(CollectionInfo(id: id, name: name, parentId: parent, colorIndex: 0, count: 0))
        summary.collectionsCreated += 1
        map[folder.id] = id
        return id
    }

    static func collectionName(_ folderName: String) -> String {
        let n = folderName.trimmingCharacters(in: .whitespacesAndNewlines)
        return n.isEmpty ? String(localized: "Notes") : n
    }

    static func sameName(_ a: String, _ b: String) -> Bool {
        a.trimmingCharacters(in: .whitespacesAndNewlines).compare(b.trimmingCharacters(in: .whitespacesAndNewlines),
                                                                options: [.caseInsensitive, .widthInsensitive]) == .orderedSame
    }

    private func importNote(_ note: NotesNote, into collectionId: String?, trashed: Set<String>) async {
        if note.locked { summary.locked += 1; return }
        let (title, body) = NoteText.clean(name: note.name, plaintext: note.plaintext)
        let modified = note.modified ?? note.created ?? Date()

        // Imported before: skip, or update the favorite if the note changed in Notes since.
        if let entry = ledger[note.id] {
            guard modified.timeIntervalSince(entry.modified) > 1 else { summary.unchanged += 1; return }
            guard let fid = entry.favoriteId, !trashed.contains(fid), let current = try? await core.favorite(id: fid) else {
                summary.deletedHere += 1
                ledger[note.id] = NotesImportLedger.Entry(favoriteId: entry.favoriteId, modified: modified)
                return
            }
            let text = body.isEmpty ? title : body
            do {
                if !text.isEmpty, current.body != text || current.summary.title != title {
                    try await core.update(id: fid, title: title.isEmpty ? nil : title, body: text, notes: nil)
                }
                summary.updated += 1
                ledger[note.id] = NotesImportLedger.Entry(favoriteId: fid, modified: modified)
            } catch {
                summary.failed += 1
                lastError = error.localizedDescription
            }
            return
        }

        let images = NoteText.inlineImages(html: note.html)
        let hasMedia = !images.isEmpty || !note.attachmentIds.isEmpty
        let text = body.isEmpty && !hasMedia ? title : body
        var favoriteId: String?
        do {
            if !text.isEmpty {
                favoriteId = try await core.createText(title: title.isEmpty ? nil : title, body: text, kind: NoteText.kind(text), collectionId: collectionId)
                summary.created += 1
            }
        } catch {
            summary.failed += 1
            lastError = error.localizedDescription
            return   // not in the ledger: the next import tries again
        }
        let imagesBefore = summary.images
        let base = NoteText.fileName(title, fallback: String(localized: "Note"))
        for (i, image) in images.enumerated() {
            let name = images.count == 1 ? base : "\(base) \(i + 1)"
            if await importFile(named: "\(name).\(image.ext)", data: image.data, title: name, into: collectionId) { summary.images += 1 }
        }
        var exported = 0
        for (i, attachmentId) in note.attachmentIds.enumerated() {
            guard let dir = scratch else { break }
            let raw = note.attachmentNames[safe: i] ?? ""
            let name = NoteText.fileName(raw, fallback: String(localized: "Attachment"))
            let folder = dir.appendingPathComponent(UUID().uuidString, isDirectory: true)
            try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            let url = folder.appendingPathComponent(name)
            guard source.saveAttachment(id: attachmentId, to: url) else { continue }
            do {
                _ = try await core.importFile(at: url, title: nil, collectionId: collectionId)
                summary.files += 1
                exported += 1
            } catch {
                summary.failed += 1
                lastError = error.localizedDescription
            }
        }
        if text.isEmpty && !hasMedia { summary.empty += 1 }
        if text.isEmpty && hasMedia && exported == 0 && summary.images == imagesBefore {
            summary.photosOnly += 1   // reported as a note, not again as its attachments
        } else {
            summary.attachmentsLeft += max(0, note.attachmentIds.count - exported - images.count)
        }
        ledger[note.id] = NotesImportLedger.Entry(favoriteId: favoriteId, modified: modified)
    }

    private func importFile(named name: String, data: Data, title: String, into collectionId: String?) async -> Bool {
        guard let dir = scratch else { return false }
        let folder = dir.appendingPathComponent(UUID().uuidString, isDirectory: true)
        let url = folder.appendingPathComponent(NoteText.fileName(name, fallback: "Image"))
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try data.write(to: url)
            _ = try await core.importFile(at: url, title: title, collectionId: collectionId)
            return true
        } catch {
            summary.failed += 1
            lastError = error.localizedDescription
            return false
        }
    }
}
