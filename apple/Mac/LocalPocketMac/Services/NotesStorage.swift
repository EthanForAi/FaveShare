import Foundation
import SQLite3
import PDFKit
import AppKit

// Apple Notes' own storage, for attachments Notes won't export through Apple Events (PDFs,
// photos, scans, drawings). Direct-download build only: reading another app's container needs
// Full Disk Access, which the person turns on in System Settings, and the Mac App Store
// sandbox blocks it regardless.
//
// Layout (undocumented; described from what macOS 13–26 write, found at run time rather than
// hard-coded where it varies):
//   ~/Library/Group Containers/group.com.apple.notes/
//     NoteStore.sqlite                     Core Data store; one table ZICCLOUDSYNCINGOBJECT holds
//                                          accounts, folders, notes, attachments and media rows
//     Accounts/<account>/Media/<media id>/[<generation>/]<file name>
//     Accounts/<account>/FallbackPDFs/<attachment id>/[<generation>/]….pdf   (scans, drawings)
//     Accounts/<account>/FallbackImages/<attachment id>[/<generation>]/….png  (drawings)
// Scanned documents are `com.apple.paper.doc.scan` (a ready PDF in FallbackPDFs) or, from older
// Notes, `com.apple.notes.gallery` whose pages are child image attachments (combined here into
// one PDF). Apple Events list only top-level attachments, never a gallery's pages.
// Apple Events name an attachment `x-coredata://<store>/ICAttachment/p<Z_PK>`, so the row is
// found by primary key. The database is copied first and only ever opened read-only.

struct NotesAttachmentFile: Equatable, Sendable {
    var url: URL
    /// File name to save it under (with extension).
    var name: String
    /// A made-up name ("Scan.pdf", "Drawing.png"): the import names it after the note instead.
    var generic = false
}

enum NotesAttachmentLookup: Equatable, Sendable {
    case files([NotesAttachmentFile])
    /// A file belongs here but isn't on this Mac (iCloud hasn't downloaded it yet).
    case notDownloaded
    /// Not a file at all (a table, link card, hashtag, mention…).
    case notAFile
}

/// An open, read-only snapshot of Notes' storage.
protocol NotesAttachmentFiles: AnyObject {
    func lookup(attachmentId: String) -> NotesAttachmentLookup
    func close()
    /// Debug: the attachment's type and what lookup finds (no content).
    func describe(attachmentId: String) -> String
}

extension NotesAttachmentFiles {
    func describe(attachmentId: String) -> String { "\(lookup(attachmentId: attachmentId))" }
}

/// Notes' storage on this Mac.
@MainActor
protocol NotesStorage: AnyObject {
    /// True when FaveShare may read it (Full Disk Access is on).
    func hasAccess() -> Bool
    func open() throws -> NotesAttachmentFiles
}

enum NotesStorageError: LocalizedError {
    case noAccess, noDatabase, unreadable(String)
    var errorDescription: String? {
        switch self {
        case .noAccess: return String(localized: "FaveShare needs Full Disk Access to read attachments from Notes.")
        case .noDatabase: return String(localized: "Notes' storage wasn't found on this Mac.")
        case .unreadable(let m): return String(localized: "Couldn't read Notes' storage: \(m)")
        }
    }
}

@MainActor
final class AppleNotesStorage: NotesStorage {
    let root: URL

    init(root: URL = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Group Containers/group.com.apple.notes", isDirectory: true)) {
        self.root = root
    }

    func hasAccess() -> Bool {
        (try? FileManager.default.contentsOfDirectory(atPath: root.path)) != nil
    }

    func open() throws -> NotesAttachmentFiles {
        guard hasAccess() else { throw NotesStorageError.noAccess }
        return try NotesStoreSnapshot(root: root)
    }
}

/// A copy of NoteStore.sqlite plus the folders the files live in.
final class NotesStoreSnapshot: NotesAttachmentFiles {
    private let root: URL
    private let copy: URL
    private var db: OpaquePointer?
    private let columns: Set<String>
    private let attachmentEntity: Int
    private let mediaEntity: Int
    private let parentColumns: [String]
    private let mediaColumn: String?
    private let fileNameColumn: String?
    private let titleColumn: String?
    /// Accounts/<account> folders.
    private let accountDirs: [URL]

    /// Types that are never files.
    static let notFileTypes: Set<String> = ["public.url", "com.apple.notes.table", "com.apple.notes.inlinetextattachment.hashtag",
                                            "com.apple.notes.inlinetextattachment.mention", "com.apple.notes.inlinetextattachment.link",
                                            "com.apple.notes.inlinetextattachment.calculateresult", "com.apple.notes.inlinetextattachment.calculategraphexpression"]
    static let galleryType = "com.apple.notes.gallery"

    init(root: URL) throws {
        self.root = root
        let fm = FileManager.default
        let src = root.appendingPathComponent("NoteStore.sqlite")
        guard fm.fileExists(atPath: src.path) else { throw NotesStorageError.noDatabase }
        copy = fm.temporaryDirectory.appendingPathComponent("FaveShare-NoteStore-\(UUID().uuidString)", isDirectory: true)
        try fm.createDirectory(at: copy, withIntermediateDirectories: true)
        for ext in ["", "-wal", "-shm"] {
            let s = root.appendingPathComponent("NoteStore.sqlite" + ext)
            if fm.fileExists(atPath: s.path) { try fm.copyItem(at: s, to: copy.appendingPathComponent("NoteStore.sqlite" + ext)) }
        }
        var handle: OpaquePointer?
        guard sqlite3_open_v2(copy.appendingPathComponent("NoteStore.sqlite").path, &handle, SQLITE_OPEN_READONLY, nil) == SQLITE_OK else {
            let msg = handle.map { String(cString: sqlite3_errmsg($0)) } ?? "open"
            sqlite3_close(handle)
            try? fm.removeItem(at: copy)
            throw NotesStorageError.unreadable(msg)
        }
        db = handle
        func entity(_ name: String) -> Int {
            Self.query(handle, "SELECT Z_ENT FROM Z_PRIMARYKEY WHERE Z_NAME = ?", [name]).first?.first.flatMap { Int($0 ?? "") } ?? -1
        }
        attachmentEntity = entity("ICAttachment")
        mediaEntity = entity("ICMedia")
        let cols = Set(Self.query(handle, "PRAGMA table_info(ZICCLOUDSYNCINGOBJECT)", []).compactMap { $0.count > 1 ? $0[1] : nil })
        columns = cols
        // Core Data adds a number when a relationship name repeats across entities (ZMEDIA, ZNOTE1…).
        func pick(_ base: String) -> String? { cols.contains(base) ? base : cols.filter { $0.hasPrefix(base) && $0.dropFirst(base.count).allSatisfy(\.isNumber) }.sorted().first }
        parentColumns = cols.filter { $0.hasPrefix("ZPARENTATTACHMENT") && $0.dropFirst(17).allSatisfy(\.isNumber) }.sorted()
        mediaColumn = pick("ZMEDIA")
        fileNameColumn = pick("ZFILENAME")
        titleColumn = pick("ZTITLE")
        accountDirs = ((try? fm.contentsOfDirectory(at: root.appendingPathComponent("Accounts"), includingPropertiesForKeys: nil)) ?? [])
            .filter { !$0.lastPathComponent.hasPrefix(".") }
        if attachmentEntity < 0 || !cols.contains("ZIDENTIFIER") || !cols.contains("ZTYPEUTI") {
            close()
            throw NotesStorageError.unreadable("unknown layout")
        }
    }

    deinit { close() }

    func close() {
        if let db { sqlite3_close(db) }
        db = nil
        try? FileManager.default.removeItem(at: copy)
    }

    /// `x-coredata://…/ICAttachment/p81` → 81.
    static func primaryKey(_ attachmentId: String) -> Int? {
        guard let last = attachmentId.split(separator: "/").last, last.first == "p" else { return nil }
        return Int(last.dropFirst())
    }

    func lookup(attachmentId: String) -> NotesAttachmentLookup {
        guard let pk = Self.primaryKey(attachmentId) else { return .notAFile }
        return lookup(pk: pk, depth: 0)
    }

    func describe(attachmentId: String) -> String {
        guard let pk = Self.primaryKey(attachmentId) else { return "bad id" }
        guard let a = attachment(pk) else { return "no row p\(pk)" }
        var d = "\(a.type) media=\(a.media.map(String.init) ?? "nil")"
        if a.type == Self.galleryType, !parentColumns.isEmpty {
            let match = parentColumns.map { "\($0) = ?" }.joined(separator: " OR ")
            let kids = Self.query(db, "SELECT ZTYPEUTI, ZMEDIA FROM ZICCLOUDSYNCINGOBJECT WHERE (\(match))", parentColumns.map { _ in String(pk) })
            d += " children=\(kids.count) [\(kids.map { "\($0[0] ?? "?"):\($0[1] ?? "nil")" }.joined(separator: ","))]"
        }
        switch lookup(pk: pk, depth: 0) {
        case .files(let f): d += " -> files(\(f.count))"
        case .notDownloaded: d += " -> notDownloaded"
        case .notAFile: d += " -> notAFile"
        }
        return d
    }

    private struct Row { var identifier: String; var type: String; var media: Int?; var title: String? }

    private func attachment(_ pk: Int) -> Row? {
        var cols = ["ZIDENTIFIER", "ZTYPEUTI"]
        cols.append(mediaColumn ?? "NULL")
        cols.append(titleColumn ?? "NULL")
        let r = Self.query(db, "SELECT \(cols.joined(separator: ", ")) FROM ZICCLOUDSYNCINGOBJECT WHERE Z_PK = ? AND Z_ENT = ?", [String(pk), String(attachmentEntity)])
        guard let row = r.first, let id = row[0] else { return nil }
        return Row(identifier: id, type: row[1] ?? "", media: row[2].flatMap { Int($0) }, title: row[3])
    }

    private func lookup(pk: Int, depth: Int) -> NotesAttachmentLookup {
        guard depth < 3, let a = attachment(pk) else { return .notAFile }
        if Self.notFileTypes.contains(a.type) || a.type.hasPrefix("com.apple.notes.inlinetextattachment") { return .notAFile }
        let isDrawing = a.type == "com.apple.paper" || a.type.contains("drawing")
        // Older scans: the PDF Notes keeps of the whole document, else its pages combined into one.
        if a.type == Self.galleryType {
            if let pdf = files(in: "FallbackPDFs", prefix: a.identifier).first(where: { $0.pathExtension.lowercased() == "pdf" }) {
                return .files([NotesAttachmentFile(url: pdf, name: String(localized: "Scan") + ".pdf", generic: true)])
            }
            guard !parentColumns.isEmpty else { return .notDownloaded }
            let match = parentColumns.map { "\($0) = ?" }.joined(separator: " OR ")
            let children = Self.query(db, "SELECT Z_PK FROM ZICCLOUDSYNCINGOBJECT WHERE (\(match)) AND Z_ENT = ? ORDER BY Z_PK",
                                      parentColumns.map { _ in String(pk) } + [String(attachmentEntity)])
                .compactMap { $0.first.flatMap { Int($0 ?? "") } }
            guard !children.isEmpty else { return .notDownloaded }
            var pages: [URL] = []
            for c in children {
                switch lookup(pk: c, depth: depth + 1) {
                case .files(let f): pages += f.map(\.url)
                case .notDownloaded: return .notDownloaded   // wait until every page is here
                case .notAFile: break
                }
            }
            guard !pages.isEmpty else { return .notAFile }
            if let pdf = combine(pages, name: a.identifier) {
                return .files([NotesAttachmentFile(url: pdf, name: String(localized: "Scan") + ".pdf", generic: true)])
            }
            return .files(pages.map { NotesAttachmentFile(url: $0, name: $0.lastPathComponent) })
        }
        // Files (documents, photos, recordings): the media row's folder.
        if let m = a.media {
            let mr = Self.query(db, "SELECT ZIDENTIFIER, \(fileNameColumn ?? "NULL") FROM ZICCLOUDSYNCINGOBJECT WHERE Z_PK = ?", [String(m)]).first
            if let mediaId = mr?[0] {
                let wanted = mr?[1] ?? nil
                let found = files(in: "Media", prefix: mediaId)
                if let f = found.first(where: { $0.lastPathComponent == wanted }) ?? found.max(by: { Self.size($0) < Self.size($1) }) {
                    let name = (wanted?.isEmpty == false ? wanted! : f.lastPathComponent)
                    return .files([NotesAttachmentFile(url: f, name: name)])
                }
                return .notDownloaded
            }
        }
        // Scans (a ready PDF) and drawings (an image; the PDF if there is no image). One file each.
        let pdfs = files(in: "FallbackPDFs", prefix: a.identifier).filter { $0.pathExtension.lowercased() == "pdf" }
        let images = files(in: "FallbackImages", prefix: a.identifier).filter { ["png", "jpg", "jpeg", "heic"].contains($0.pathExtension.lowercased()) }
        if let f = (isDrawing ? images.first ?? pdfs.first : pdfs.first ?? images.first) {
            let ext = f.pathExtension.lowercased()
            let base = isDrawing ? String(localized: "Drawing") : String(localized: "Scan")
            return .files([NotesAttachmentFile(url: f, name: base + "." + ext, generic: true)])
        }
        // A file Notes has (a scan, a recording…) that isn't on this Mac.
        return .notDownloaded
    }

    /// Page images → one PDF in the snapshot's own temporary folder.
    private func combine(_ pages: [URL], name: String) -> URL? {
        let doc = PDFDocument()
        for (i, u) in pages.enumerated() {
            guard let image = NSImage(contentsOf: u), let page = PDFPage(image: image) else { return nil }
            doc.insert(page, at: i)
        }
        let out = copy.appendingPathComponent("pages-\(name).pdf")
        return doc.write(to: out) ? out : nil
    }

    /// Regular files under Accounts/*/<kind>/<prefix>… (the item itself or anything below it).
    private func files(in kind: String, prefix: String) -> [URL] {
        let fm = FileManager.default
        var out: [URL] = []
        for acc in accountDirs {
            let dir = acc.appendingPathComponent(kind)
            for name in (try? fm.contentsOfDirectory(atPath: dir.path)) ?? [] where name.hasPrefix(prefix) {
                let item = dir.appendingPathComponent(name)
                var isDir: ObjCBool = false
                guard fm.fileExists(atPath: item.path, isDirectory: &isDir) else { continue }
                if !isDir.boolValue { out.append(item); continue }
                if let e = fm.enumerator(at: item, includingPropertiesForKeys: [.isRegularFileKey], options: [.skipsHiddenFiles]) {
                    for case let u as URL in e where (try? u.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile) == true { out.append(u) }
                }
            }
        }
        return out.sorted { $0.path < $1.path }
    }

    private static func size(_ u: URL) -> Int { (try? u.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? 0 }

    static func query(_ db: OpaquePointer?, _ sql: String, _ args: [String]) -> [[String?]] {
        var st: OpaquePointer?
        guard sqlite3_prepare_v2(db, sql, -1, &st, nil) == SQLITE_OK else { return [] }
        defer { sqlite3_finalize(st) }
        let transient = unsafeBitCast(-1, to: sqlite3_destructor_type.self)
        for (i, a) in args.enumerated() { sqlite3_bind_text(st, Int32(i + 1), a, -1, transient) }
        var out: [[String?]] = []
        while sqlite3_step(st) == SQLITE_ROW {
            out.append((0..<sqlite3_column_count(st)).map { i in sqlite3_column_text(st, i).map { String(cString: $0) } })
        }
        return out
    }
}

/// Demo mode and screenshots: Full Disk Access is off (shows how to turn it on).
@MainActor
final class DemoNotesStorage: NotesStorage {
    func hasAccess() -> Bool { false }
    func open() throws -> NotesAttachmentFiles { throw NotesStorageError.noAccess }
}
