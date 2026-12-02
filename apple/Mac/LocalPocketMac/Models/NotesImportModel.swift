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
        /// Attachments not brought in yet (Notes wouldn't export them, or not on this Mac yet);
        /// tried again on the next import. nil in ledgers written before this existed.
        var pending: [String]? = nil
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
        /// Attachment files already in FaveShare with the same bytes (not saved twice).
        var alreadyHere = 0
        /// Attachments were read from Notes' storage (Full Disk Access); what's left isn't on this Mac yet.
        var usedStorage = false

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
    /// Full Disk Access is on, so attachments can be read from Notes' storage. Checked only
    /// inside this import (after Continue, and when FaveShare comes back to the front).
    private(set) var storageAccess = false
    /// Bring in PDFs, photos and scans from Notes' storage when access is on.
    var useStorage = true
    /// The direct-download build can read Notes' storage; the Mac App Store build can't.
    var storageAvailable: Bool { storage != nil }

    @ObservationIgnored let core: any LocalPocketCore
    @ObservationIgnored let source: any NotesSource
    @ObservationIgnored let storage: (any NotesStorage)?
    @ObservationIgnored let ledger: NotesImportLedger
    @ObservationIgnored var requirePaid: () -> Bool = { true }
    /// Refreshes the library when an import ends.
    @ObservationIgnored var onFinished: () async -> Void = {}
    /// Debug: called for each note that brought in nothing (probe runs only).
    @ObservationIgnored var onNothingCameIn: ((NotesNote, String) -> Void)?
    @ObservationIgnored private var cancelRequested = false
    @ObservationIgnored private var scratch: URL?
    @ObservationIgnored private var reader: NotesAttachmentFiles?
    /// Folder id → collection, filled as notes actually land (no empty collections).
    @ObservationIgnored private var folderCollection: [String: String?] = [:]
    @ObservationIgnored private var chosenIds = Set<String>()
    @ObservationIgnored private var usedCollections = Set<String?>()

    init(core: any LocalPocketCore, source: any NotesSource, ledgerURL: URL, storage: (any NotesStorage)? = nil) {
        self.core = core
        self.source = source
        self.ledger = NotesImportLedger(url: ledgerURL)
        self.storage = storage
    }

    // MARK: Flow

    /// File › Import from Apple Notes…
    func begin() {
        ActivityLog.screen("Import from Apple Notes")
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
        let access = await source.requestAccess()
        ActivityLog.log(access == .granted ? .info : .warn, "perm", "Apple Notes access: \(access)")
        switch access {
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
            refreshStorageAccess()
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

    /// Whether Full Disk Access is on. Only called from this import (never at launch).
    func refreshStorageAccess() {
        storageAccess = storage?.hasAccess() ?? false
        ActivityLog.change("perm", key: "fda", "Full Disk Access: \(storage == nil ? "not used (App Store edition)" : storageAccess ? "granted" : "not granted")")
    }

    /// Opens System Settings › Privacy & Security › Full Disk Access (only when the person clicks).
    func openFullDiskAccessSettings() {
        ActivityLog.ui("Tapped Open Full Disk Access settings")
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles") {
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
        ActivityLog.ui("Tapped Import (Apple Notes)")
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
        refreshStorageAccess()
        if storageAccess && useStorage, let storage {
            do {
                reader = try storage.open()
                summary.usedStorage = true
            } catch {
                lastError = error.localizedDescription
            }
        }
        defer {
            reader?.close()
            reader = nil
            try? FileManager.default.removeItem(at: dir)
            scratch = nil
            ledger.save()
        }
        collections = (try? await core.collections()) ?? collections
        let trashed = Set(((try? await core.trash()) ?? []).map(\.id))
        folderCollection = [:]
        chosenIds = Set(chosen.map(\.id))
        usedCollections = []

        folders: for row in chosen {
            let folder = row.folder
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
                    await importNote(note, folder: folder, trashed: trashed)
                    done += 1
                }
                if page.count < Self.pageSize { break }
                start += page.count
                await Task.yield()
            }
            if cancelRequested { break }
        }
        resultCollectionId = usedCollections.count == 1 ? usedCollections.first ?? nil : nil
        phase = .done
        await onFinished()
    }

    /// Where a folder's notes go, decided when the first of them actually lands.
    private func target(for folder: NotesFolder) async throws -> String? {
        guard foldersAsCollections else { return targetCollectionId.isEmpty ? nil : targetCollectionId }
        return try await collection(for: folder)
    }

    /// The collection for a folder: an existing one with the same name at the same level, or a
    /// new one ("Only me", like every new collection). A folder nested in a chosen folder goes
    /// inside that folder's collection.
    private func collection(for folder: NotesFolder) async throws -> String? {
        if let known = folderCollection[folder.id] { return known }
        var parent: String?
        if let p = folder.parentId, chosenIds.contains(p), let pf = rows.first(where: { $0.id == p })?.folder, p != folder.id {
            parent = try await collection(for: pf)
        }
        let name = Self.collectionName(folder.name)
        if let existing = collections.first(where: { $0.parentId == parent && Self.sameName($0.name, name) }) {
            folderCollection[folder.id] = existing.id
            return existing.id
        }
        let id = try await core.createCollection(name: name, parentId: parent)
        collections.append(CollectionInfo(id: id, name: name, parentId: parent, colorIndex: 0, count: 0))
        summary.collectionsCreated += 1
        folderCollection[folder.id] = id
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

    private func importNote(_ note: NotesNote, folder: NotesFolder, trashed: Set<String>) async {
        if note.locked { summary.locked += 1; return }
        let (title, plainBody) = NoteText.clean(name: note.name, plaintext: note.plaintext)
        let body = NoteText.withTables(body: plainBody, html: note.html)
        let modified = note.modified ?? note.created ?? Date()

        // Imported before: skip, or update the favorite if the note changed in Notes since; and
        // bring in attachments that couldn't come before, now that Notes' storage can be read.
        if let entry = ledger[note.id] {
            let changed = modified.timeIntervalSince(entry.modified) > 1
            var favoriteGone = false
            if let fid = entry.favoriteId, changed || (reader != nil && (entry.pending ?? note.attachmentIds).isEmpty == false) {
                let exists = (try? await core.favorite(id: fid)) != nil
                favoriteGone = trashed.contains(fid) || !exists
            }
            var newEntry = entry
            if entry.favoriteId == nil, !body.isEmpty {
                // Nothing came in as text before (only attachments, or a table this version now
                // reads): the note's text comes in now.
                do {
                    let into = try await target(for: folder)
                    newEntry.favoriteId = try await core.createText(title: title.isEmpty ? nil : title, body: body, kind: NoteText.kind(body), collectionId: into)
                    usedCollections.insert(into)
                    summary.created += 1
                    newEntry.modified = modified
                } catch {
                    summary.failed += 1
                    lastError = error.localizedDescription
                    return
                }
            } else if !changed {
                summary.unchanged += 1
            } else if let fid = entry.favoriteId {
                if favoriteGone {
                    summary.deletedHere += 1
                } else {
                    let text = body.isEmpty ? title : body
                    do {
                        let current = try await core.favorite(id: fid)
                        if !text.isEmpty, current.body != text || current.summary.title != title {
                            try await core.update(id: fid, title: title.isEmpty ? nil : title, body: text, notes: nil)
                        }
                        summary.updated += 1
                    } catch {
                        summary.failed += 1
                        lastError = error.localizedDescription
                        return
                    }
                }
                newEntry.modified = modified
            } else {
                // Nothing came in as text before (only attachments); the note may have text now.
                if !body.isEmpty {
                    do {
                        let into = try await target(for: folder)
                        newEntry.favoriteId = try await core.createText(title: title.isEmpty ? nil : title, body: body, kind: NoteText.kind(body), collectionId: into)
                        usedCollections.insert(into)
                        summary.created += 1
                    } catch {
                        summary.failed += 1
                        lastError = error.localizedDescription
                        return
                    }
                } else {
                    summary.unchanged += 1
                }
                newEntry.modified = modified
            }
            if reader != nil, !favoriteGone {
                let toTry = (entry.pending ?? note.attachmentIds).filter { note.attachmentIds.contains($0) }
                if !toTry.isEmpty {
                    let r = await importAttachments(toTry, of: note, folder: folder)
                    newEntry.pending = r.pending
                    summary.attachmentsLeft += r.pending.count
                }
            }
            ledger[note.id] = newEntry
            return
        }

        // With Notes' storage, attachments bring the images themselves; the copies embedded in
        // the body would double them.
        let images = reader != nil && !note.attachmentIds.isEmpty ? [] : NoteText.inlineImages(html: note.html)
        let hasMedia = !images.isEmpty || !note.attachmentIds.isEmpty
        let text = body.isEmpty && !hasMedia ? title : body
        var favoriteId: String?
        do {
            if !text.isEmpty {
                let into = try await target(for: folder)
                favoriteId = try await core.createText(title: title.isEmpty ? nil : title, body: text, kind: NoteText.kind(text), collectionId: into)
                usedCollections.insert(into)
                summary.created += 1
            }
        } catch {
            summary.failed += 1
            lastError = error.localizedDescription
            return   // not in the ledger: the next import tries again
        }
        var imagesIn = 0
        let base = NoteText.fileName(title, fallback: String(localized: "Note"))
        for (i, image) in images.enumerated() {
            let name = images.count == 1 ? base : "\(base) \(i + 1)"
            switch await importData(image.data, named: "\(name).\(image.ext)", title: name, folder: folder) {
            case .added: imagesIn += 1; summary.images += 1
            case .alreadyHere: imagesIn += 1
            case .failed: break
            }
        }
        let r = await importAttachments(note.attachmentIds, of: note, folder: folder)
        // With Notes' storage we know when the attachments weren't files at all (an empty table):
        // such a note is simply empty.
        let nothingButNonFiles = reader != nil && hasMedia && r.imported == 0 && imagesIn == 0 && r.pending.isEmpty
        if text.isEmpty && (!hasMedia || nothingButNonFiles) { summary.empty += 1 }
        if text.isEmpty && hasMedia && r.imported == 0 && imagesIn == 0 && !nothingButNonFiles {
            summary.photosOnly += 1   // reported as a note, not again as its attachments
            onNothingCameIn?(note, note.attachmentIds.map { reader?.describe(attachmentId: $0) ?? "no storage" }.joined(separator: "; "))
        } else {
            summary.attachmentsLeft += max(0, r.pending.count - (reader == nil ? images.count : 0))
        }
        ledger[note.id] = NotesImportLedger.Entry(favoriteId: favoriteId, modified: modified, pending: r.pending)
    }

    /// Brings in a note's attachments: first what Notes exports itself (ordinary files), then,
    /// with Full Disk Access, the files from Notes' storage. Returns how many came in and the
    /// ids still to bring (not exported, or not on this Mac yet). Tables, link cards and other
    /// things that aren't files are dropped from the list.
    private func importAttachments(_ ids: [String], of note: NotesNote, folder: NotesFolder) async -> (imported: Int, pending: [String]) {
        var imported = 0
        var pending: [String] = []
        // Scans and drawings have no name of their own: name them after the note ("强积金 1.pdf").
        let noteTitle = NoteText.clean(name: note.name, plaintext: "").title
        var genericCount = 0
        for attachmentId in ids {
            guard let dir = scratch else { pending.append(attachmentId); continue }
            let index = note.attachmentIds.firstIndex(of: attachmentId) ?? -1
            let name = NoteText.fileName(note.attachmentNames[safe: index] ?? "", fallback: String(localized: "Attachment"))
            let slot = dir.appendingPathComponent(UUID().uuidString, isDirectory: true)
            try? FileManager.default.createDirectory(at: slot, withIntermediateDirectories: true)
            let exported = slot.appendingPathComponent(name)
            if source.saveAttachment(id: attachmentId, to: exported) {
                if await importFile(exported, folder: folder) { imported += 1 } else { pending.append(attachmentId) }
                continue
            }
            guard let reader else { pending.append(attachmentId); continue }
            switch reader.lookup(attachmentId: attachmentId) {
            case .notAFile:
                continue
            case .notDownloaded:
                pending.append(attachmentId)
            case .files(let files):
                var any = false
                for f in files {
                    var fileName = f.name
                    if f.generic, !noteTitle.isEmpty {
                        genericCount += 1
                        let ext = (f.name as NSString).pathExtension
                        fileName = noteTitle + (genericCount > 1 ? " \(genericCount)" : "") + (ext.isEmpty ? "" : "." + ext)
                    }
                    let copy = slot.appendingPathComponent(UUID().uuidString, isDirectory: true).appendingPathComponent(NoteText.fileName(fileName, fallback: "Attachment"))
                    do {
                        try FileManager.default.createDirectory(at: copy.deletingLastPathComponent(), withIntermediateDirectories: true)
                        try FileManager.default.copyItem(at: f.url, to: copy)
                    } catch {
                        summary.failed += 1
                        lastError = error.localizedDescription
                        continue
                    }
                    if await importFile(copy, folder: folder) { any = true }
                }
                if any { imported += 1 } else { pending.append(attachmentId) }
            }
        }
        return (imported, pending)
    }

    /// Saves one file into the folder's collection. A file whose exact bytes are already in
    /// FaveShare isn't saved twice (importing again stays safe).
    private func importFile(_ url: URL, title: String? = nil, folder: NotesFolder) async -> Bool {
        do {
            let into = try await target(for: folder)
            let r = try await core.importFile(at: url, title: title, collectionId: into)
            if r.alreadyIn != nil {
                try? await core.delete(ids: [r.favoriteId])
                try? await core.purge(ids: [r.favoriteId])
                summary.alreadyHere += 1
            } else {
                summary.files += 1
                usedCollections.insert(into)
            }
            return true
        } catch {
            summary.failed += 1
            lastError = error.localizedDescription
            return false
        }
    }

    private enum Saved { case added, alreadyHere, failed }

    private func importData(_ data: Data, named name: String, title: String, folder: NotesFolder) async -> Saved {
        guard let dir = scratch else { return .failed }
        let slot = dir.appendingPathComponent(UUID().uuidString, isDirectory: true)
        let url = slot.appendingPathComponent(NoteText.fileName(name, fallback: "Image"))
        do {
            try FileManager.default.createDirectory(at: slot, withIntermediateDirectories: true)
            try data.write(to: url)
        } catch {
            summary.failed += 1
            lastError = error.localizedDescription
            return .failed
        }
        let before = summary.files
        guard await importFile(url, title: title, folder: folder) else { return .failed }
        guard summary.files > before else { return .alreadyHere }
        summary.files -= 1   // counted as an image, not a file
        return .added
    }
}
