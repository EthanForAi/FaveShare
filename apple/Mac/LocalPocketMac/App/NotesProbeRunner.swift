#if DEBUG
import AppKit
import LocalPocketKit
import LocalPocketPlatform

/// Debug: `-LPNotesProbe <file.json>` imports the real Apple Notes into a temporary library
/// (never the real one), imports again to check nothing doubles, writes counts only (no note
/// content) and quits.
@MainActor
enum NotesProbeRunner {
    static func run(into path: String, env: AppEnvironment) {
        Task { @MainActor in
            var r: [String: Any] = ["library": LaunchOptions.dataDirectory.path, "sandboxed": ProcessInfo.processInfo.environment["APP_SANDBOX_CONTAINER_ID"] != nil]
            let ledger = LaunchOptions.dataDirectory.appendingPathComponent("notes-import.json")
            let storage: (any NotesStorage)? = BuildFlavor.fullFileAccess ? AppleNotesStorage() : nil
            let m = NotesImportModel(core: env.core, source: AppleNotesSource(), ledgerURL: ledger, storage: storage)
            var nothing: [String] = []
            m.onNothingCameIn = { note, d in
                nothing.append("attachments=\(note.attachmentIds.count) bodyHasTable=\(note.html.range(of: "<table", options: .caseInsensitive) != nil) plainChars=\(note.plaintext.count - note.name.count) :: \(d)")
            }
            let t0 = Date()
            m.begin()
            await m.connect()
            r["phase_after_connect"] = "\(m.phase)"
            r["folders"] = m.rows.count
            r["folders_ticked"] = m.rows.filter(\.selected).count
            r["recently_deleted_unticked"] = m.rows.filter { $0.folder.isRecentlyDeleted && !$0.selected }.count
            r["notes_chosen"] = m.selectedNoteCount
            r["storage_access"] = m.storageAccess
            if m.phase == .choose { await m.startImport() }
            r["seconds"] = Date().timeIntervalSince(t0)
            r["phase"] = "\(m.phase)"
            r["done_of_total"] = "\(m.done)/\(m.total)"
            let s = m.summary
            r["summary"] = ["created": s.created, "updated": s.updated, "images": s.images, "files": s.files, "unchanged": s.unchanged,
                            "locked": s.locked, "empty": s.empty, "attachmentsLeft": s.attachmentsLeft, "photosOnly": s.photosOnly, "alreadyHere": s.alreadyHere, "usedStorage": s.usedStorage, "failed": s.failed,
                            "collectionsCreated": s.collectionsCreated]
            r["lastError"] = m.lastError ?? ""
            r["nothing_came_in"] = nothing
            let favs = (try? await env.core.favorites(FavoriteQuery(limit: 100_000))) ?? []
            r["favorites"] = favs.count
            r["favorites_by_kind"] = Dictionary(grouping: favs, by: \.kind.rawValue).mapValues(\.count)
            r["collections"] = (try? await env.core.collections().count) ?? -1
            r["unsorted"] = (try? await env.core.counts().unsorted) ?? -1
            var perCollection: [String: Int] = [:]
            let colls = (try? await env.core.collections()) ?? []
            for c in colls { perCollection["collection_\(colls.firstIndex(of: c)!)"] = favs.filter { $0.collectionId == c.id }.count }
            r["favorites_per_collection"] = perCollection
            r["empty_collections"] = colls.filter { c in !favs.contains { $0.collectionId == c.id } }.count
            r["file_extensions"] = Dictionary(grouping: favs.filter { $0.kind != .text && $0.kind != .link }, by: { ($0.title as NSString).pathExtension.lowercased() }).mapValues(\.count)

            let m2 = NotesImportModel(core: env.core, source: AppleNotesSource(), ledgerURL: ledger, storage: storage)
            m2.begin()
            await m2.connect()
            if m2.phase == .choose { await m2.startImport() }
            r["rerun"] = ["created": m2.summary.created, "updated": m2.summary.updated, "unchanged": m2.summary.unchanged,
                          "collectionsCreated": m2.summary.collectionsCreated, "failed": m2.summary.failed,
                          "files": m2.summary.files, "alreadyHere": m2.summary.alreadyHere, "attachmentsLeft": m2.summary.attachmentsLeft]
            r["favorites_after_rerun"] = ((try? await env.core.favorites(FavoriteQuery(limit: 100_000))) ?? []).count
            if let data = try? JSONSerialization.data(withJSONObject: r, options: [.prettyPrinted, .sortedKeys]) {
                try? data.write(to: URL(fileURLWithPath: path))
            }
            NSApp.terminate(nil)
        }
    }
}
#endif

#if DEBUG

/// Debug: `-LPRemindersProbe <file.json>` imports the real Reminders (open and completed) into a
/// temporary library, imports again, writes counts only and quits.
@MainActor
enum RemindersProbeRunner {
    static func run(into path: String, env: AppEnvironment) {
        Task { @MainActor in
            var r: [String: Any] = ["sandboxed": ProcessInfo.processInfo.environment["APP_SANDBOX_CONTAINER_ID"] != nil]
            let ledger = LaunchOptions.dataDirectory.appendingPathComponent("reminders-import.json")
            let m = RemindersImportModel(core: env.core, source: EventKitRemindersSource(), ledgerURL: ledger)
            let t0 = Date()
            m.begin()
            await m.connect()
            r["phase_after_connect"] = "\(m.phase)"
            r["lists"] = m.rows.count
            r["open"] = m.selectedCount
            m.includeCompleted = true
            r["open_and_completed"] = m.selectedCount
            if m.phase == .choose { await m.startImport() }
            r["seconds"] = Date().timeIntervalSince(t0)
            r["phase"] = "\(m.phase)"
            r["done_of_total"] = "\(m.done)/\(m.total)"
            let s = m.summary
            r["summary"] = ["created": s.created, "updated": s.updated, "unchanged": s.unchanged, "empty": s.empty,
                            "failed": s.failed, "collectionsCreated": s.collectionsCreated]
            r["lastError"] = m.lastError ?? ""
            let favs = (try? await env.core.favorites(FavoriteQuery(limit: 100_000))) ?? []
            r["favorites"] = favs.count
            r["favorites_by_kind"] = Dictionary(grouping: favs, by: \.kind.rawValue).mapValues(\.count)
            r["collections"] = (try? await env.core.collections().count) ?? -1
            let m2 = RemindersImportModel(core: env.core, source: EventKitRemindersSource(), ledgerURL: ledger)
            m2.begin()
            await m2.connect()
            m2.includeCompleted = true
            if m2.phase == .choose { await m2.startImport() }
            r["rerun"] = ["created": m2.summary.created, "updated": m2.summary.updated, "unchanged": m2.summary.unchanged,
                          "failed": m2.summary.failed]
            if let data = try? JSONSerialization.data(withJSONObject: r, options: [.prettyPrinted, .sortedKeys]) {
                try? data.write(to: URL(fileURLWithPath: path))
            }
            NSApp.terminate(nil)
        }
    }
}
#endif
