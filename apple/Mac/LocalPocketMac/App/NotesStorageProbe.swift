#if DEBUG
import AppKit
import SQLite3

/// Debug: `-LPNotesStorageProbe <file.json>` describes Apple Notes' on-disk storage (needs Full
/// Disk Access): table columns, attachment types and counts, folder layout, and whether
/// attachment files can be found. Never reads or writes note content. Quits when done.
@MainActor
enum NotesStorageProbe {
    static func run(into path: String) {
        var r: [String: Any] = [:]
        let root = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Group Containers/group.com.apple.notes")
        let fm = FileManager.default
        do {
            r["root_entries"] = try fm.contentsOfDirectory(atPath: root.path).filter { !$0.hasPrefix(".") }.sorted()
            r["access"] = true
        } catch {
            r["access"] = false
            r["error"] = "\(error)"
            write(r, path); return
        }
        let accounts = root.appendingPathComponent("Accounts")
        var layout: [String: Any] = [:]
        for a in (try? fm.contentsOfDirectory(atPath: accounts.path)) ?? [] where !a.hasPrefix(".") {
            var sub: [String: Int] = [:]
            for s in (try? fm.contentsOfDirectory(atPath: accounts.appendingPathComponent(a).path)) ?? [] where !s.hasPrefix(".") {
                sub[s] = ((try? fm.contentsOfDirectory(atPath: accounts.appendingPathComponent(a).appendingPathComponent(s).path)) ?? []).count
            }
            layout[a.count == 36 ? "uuid-account" : a] = sub
        }
        r["accounts_layout"] = layout

        // Work on a copy of the database.
        let tmp = fm.temporaryDirectory.appendingPathComponent("notes-probe-\(UUID().uuidString)", isDirectory: true)
        try? fm.createDirectory(at: tmp, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: tmp) }
        for ext in ["", "-wal", "-shm"] {
            let src = root.appendingPathComponent("NoteStore.sqlite" + ext)
            if fm.fileExists(atPath: src.path) { try? fm.copyItem(at: src, to: tmp.appendingPathComponent("NoteStore.sqlite" + ext)) }
        }
        var db: OpaquePointer?
        guard sqlite3_open_v2(tmp.appendingPathComponent("NoteStore.sqlite").path, &db, SQLITE_OPEN_READONLY, nil) == SQLITE_OK else {
            r["db"] = "open failed"; write(r, path); return
        }
        defer { sqlite3_close(db) }
        func rows(_ sql: String) -> [[String]] {
            var st: OpaquePointer?
            guard sqlite3_prepare_v2(db, sql, -1, &st, nil) == SQLITE_OK else { return [["ERR", String(cString: sqlite3_errmsg(db))]] }
            defer { sqlite3_finalize(st) }
            var out: [[String]] = []
            while sqlite3_step(st) == SQLITE_ROW {
                out.append((0..<sqlite3_column_count(st)).map { i in sqlite3_column_text(st, i).map { String(cString: $0) } ?? "NULL" })
            }
            return out
        }
        r["tables"] = rows("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name").map { $0[0] }
        r["entities"] = rows("SELECT Z_ENT, Z_NAME FROM Z_PRIMARYKEY ORDER BY Z_ENT").map { "\($0[0])=\($0[1])" }
        r["object_columns"] = rows("PRAGMA table_info(ZICCLOUDSYNCINGOBJECT)").map { $0[1] }
        let attEnt = rows("SELECT Z_ENT FROM Z_PRIMARYKEY WHERE Z_NAME='ICAttachment'").first?.first ?? "0"
        let mediaEnt = rows("SELECT Z_ENT FROM Z_PRIMARYKEY WHERE Z_NAME='ICMedia'").first?.first ?? "0"
        r["attachment_types"] = Dictionary(uniqueKeysWithValues: rows("SELECT ZTYPEUTI, COUNT(*) FROM ZICCLOUDSYNCINGOBJECT WHERE Z_ENT=\(attEnt) GROUP BY ZTYPEUTI").map { ($0[0], $0[1]) })
        let cols = Set(r["object_columns"] as? [String] ?? [])
        r["media_ref_columns"] = cols.filter { $0.hasPrefix("ZMEDIA") }.sorted()
        r["parent_columns"] = cols.filter { $0.hasPrefix("ZPARENTATTACHMENT") }.sorted()
        r["filename_columns"] = cols.filter { $0.hasPrefix("ZFILENAME") }.sorted()
        r["note_ref_columns"] = cols.filter { $0.hasPrefix("ZNOTE") }.sorted()
        r["generation_columns"] = cols.filter { $0.contains("GENERATION") }.sorted()
        // How attachment files are laid out: for each type, how many have a media file on disk.
        var found: [String: [String: Int]] = [:]
        let mediaCol = (r["media_ref_columns"] as? [String])?.first ?? "ZMEDIA"
        for row in rows("SELECT a.ZTYPEUTI, m.ZIDENTIFIER, a.ZIDENTIFIER FROM ZICCLOUDSYNCINGOBJECT a LEFT JOIN ZICCLOUDSYNCINGOBJECT m ON m.Z_PK = a.\(mediaCol) AND m.Z_ENT=\(mediaEnt) WHERE a.Z_ENT=\(attEnt)") {
            let uti = row[0]; let media = row[1]; let att = row[2]
            var c = found[uti] ?? [:]
            c["total"] = (c["total"] ?? 0) + 1
            if media != "NULL" { c["has_media_row"] = (c["has_media_row"] ?? 0) + 1 }
            for a in (try? fm.contentsOfDirectory(atPath: accounts.path)) ?? [] {
                let base = accounts.appendingPathComponent(a)
                for kind in ["Media", "FallbackPDFs", "FallbackImages", "Previews"] {
                    let key = kind == "Media" ? media : att
                    guard key != "NULL" else { continue }
                    let dir = base.appendingPathComponent(kind)
                    let hits = ((try? fm.contentsOfDirectory(atPath: dir.path)) ?? []).filter { $0.hasPrefix(key) }
                    if !hits.isEmpty {
                        c["in_\(kind)"] = (c["in_\(kind)"] ?? 0) + 1
                        // depth and extensions of files under it
                        if let e = fm.enumerator(at: dir.appendingPathComponent(hits[0]), includingPropertiesForKeys: [.isRegularFileKey]) {
                            for case let u as URL in e where (try? u.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile) == true {
                                let depth = u.pathComponents.count - dir.appendingPathComponent(hits[0]).pathComponents.count
                                c["\(kind)_depth\(depth)_.\(u.pathExtension.lowercased())"] = (c["\(kind)_depth\(depth)_.\(u.pathExtension.lowercased())"] ?? 0) + 1
                            }
                        }
                    }
                }
            }
            found[uti] = c
        }
        r["attachment_files"] = found
        write(r, path)
    }

    private static func write(_ r: [String: Any], _ path: String) {
        if let data = try? JSONSerialization.data(withJSONObject: r, options: [.prettyPrinted, .sortedKeys]) {
            try? data.write(to: URL(fileURLWithPath: path))
        }
        NSApp.terminate(nil)
    }
}
#endif
