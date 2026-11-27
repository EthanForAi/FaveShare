import AppKit
import CoreServices
import LocalPocketKit

// Reading Apple Notes for "Import from Apple Notes…".
//
// Apple Notes has no public framework; its AppleScript dictionary is the supported way for
// another app to read it (Automation permission, `NSAppleEventsUsageDescription`; the Mac App
// Store build carries a `temporary-exception.apple-events` entitlement for com.apple.Notes).
// It gives each note's name, plain text, HTML body and dates. Photos, scans and drawings are
// attachments that Notes does not hand out (its `save` command exports ordinary files only), so
// the import brings text, images embedded in the body, and file attachments Notes can export.

/// A folder in Apple Notes.
struct NotesFolder: Identifiable, Hashable, Sendable {
    var id: String
    var name: String
    /// The folder it is nested in; nil at the top level of its account.
    var parentId: String?
    var accountId: String
    var accountName: String
    var noteCount: Int
    /// Notes' own "Recently Deleted" folder (left unticked by default).
    var isRecentlyDeleted: Bool { NoteText.isRecentlyDeleted(name) }
}

/// One note as Apple Notes reports it.
struct NotesNote: Hashable, Sendable {
    var id: String
    var name: String
    var plaintext: String
    /// HTML body (only used for images embedded as `data:` URLs).
    var html: String
    var locked: Bool
    var created: Date?
    var modified: Date?
    var attachmentIds: [String] = []
    var attachmentNames: [String] = []
}

enum NotesAccess: Equatable, Sendable {
    case granted
    /// The person said no (or turned it off in System Settings › Privacy & Security › Automation).
    case denied
    /// Apple Notes is not installed.
    case notesMissing
    case failed(String)
}

enum NotesError: LocalizedError, Equatable {
    case notPermitted
    case script(Int, String)

    var errorDescription: String? {
        switch self {
        case .notPermitted: return String(localized: "FaveShare isn't allowed to read Apple Notes.")
        case .script(_, let message): return message.isEmpty ? String(localized: "Apple Notes didn't answer. Try again.") : message
        }
    }
}

/// Where notes come from: Apple Notes in the app, a fake in tests.
@MainActor
protocol NotesSource: AnyObject {
    /// Asks macOS for permission to read Notes (shows the system prompt the first time).
    func requestAccess() async -> NotesAccess
    func folders() throws -> [NotesFolder]
    /// Notes `start ..< start + count` of a folder (1-based, as AppleScript counts).
    func notes(inFolder folderId: String, from start: Int, count: Int) throws -> [NotesNote]
    /// Exports one attachment to `url`. False when Notes can't export it (photos, scans, drawings).
    func saveAttachment(id: String, to url: URL) -> Bool
}

let appleNotesBundleId = "com.apple.Notes"

/// Apple Notes through Apple Events.
@MainActor
final class AppleNotesSource: NotesSource {
    func requestAccess() async -> NotesAccess {
        guard let appURL = NSWorkspace.shared.urlForApplication(withBundleIdentifier: appleNotesBundleId) else { return .notesMissing }
        if NSRunningApplication.runningApplications(withBundleIdentifier: appleNotesBundleId).isEmpty {
            let config = NSWorkspace.OpenConfiguration()
            config.activates = false
            config.hides = true
            _ = try? await NSWorkspace.shared.openApplication(at: appURL, configuration: config)
            for _ in 0..<50 where NSRunningApplication.runningApplications(withBundleIdentifier: appleNotesBundleId).isEmpty {
                try? await Task.sleep(for: .milliseconds(100))
            }
        }
        // Blocks until the person answers the system prompt, so off the main thread.
        let status = await Task.detached { () -> OSStatus in
            let target = NSAppleEventDescriptor(bundleIdentifier: appleNotesBundleId)
            return AEDeterminePermissionToAutomateTarget(target.aeDesc, typeWildCard, typeWildCard, true)
        }.value
        switch Int(status) {
        case Int(noErr): return .granted
        case -1743, -1744: return .denied   // errAEEventNotPermitted, errAEEventWouldRequireUserConsent
        case -600: return .failed(String(localized: "Apple Notes didn't open. Open it once, then try again."))
        default: return .failed(String(localized: "Apple Notes didn't answer (\(Int(status))). Try again."))
        }
    }

    func folders() throws -> [NotesFolder] {
        let result = try run(Self.foldersScript)
        var seen = Set<String>()
        var out: [NotesFolder] = []
        for row in result.listItems {
            let f = row.listItems
            guard f.count >= 6, let id = f[0].text, seen.insert(id).inserted else { continue }
            let container = f[2].text ?? ""
            out.append(NotesFolder(id: id, name: f[1].text ?? "", parentId: container.contains("/ICFolder/") ? container : nil,
                                   accountId: f[3].text ?? "", accountName: f[4].text ?? "", noteCount: Int(f[5].int32Value)))
        }
        return out
    }

    func notes(inFolder folderId: String, from start: Int, count: Int) throws -> [NotesNote] {
        let source = Self.pageScript
            .replacingOccurrences(of: "%FOLDER%", with: Self.quoted(folderId))
            .replacingOccurrences(of: "%START%", with: String(start))
            .replacingOccurrences(of: "%END%", with: String(start + count - 1))
        let cols = try run(source).listItems
        guard cols.count >= 9 else { return [] }
        let ids = cols[0].listItems, names = cols[1].listItems, locks = cols[2].listItems
        let created = cols[3].listItems, modified = cols[4].listItems
        let texts: [NSAppleEventDescriptor]? = cols[5].isMissing ? nil : cols[5].listItems
        let bodies: [NSAppleEventDescriptor]? = cols[6].isMissing ? nil : cols[6].listItems
        let attIds = cols[7].listItems, attNames = cols[8].listItems
        var out: [NotesNote] = []
        for i in ids.indices {
            guard let id = ids[i].text else { continue }
            var note = NotesNote(id: id, name: names[safe: i]?.text ?? "", plaintext: texts?[safe: i]?.text ?? "",
                                 html: bodies?[safe: i]?.text ?? "", locked: locks[safe: i]?.booleanValue ?? false,
                                 created: created[safe: i]?.date, modified: modified[safe: i]?.date)
            note.attachmentIds = attIds[safe: i]?.listItems.compactMap(\.text) ?? []
            note.attachmentNames = attNames[safe: i]?.listItems.map { $0.text ?? "" } ?? []
            // A locked note makes the bulk read fail: read the others one by one.
            if (texts == nil || bodies == nil) && !note.locked, let one = try? run(Self.noteScript.replacingOccurrences(of: "%NOTE%", with: Self.quoted(id))) {
                let v = one.listItems
                note.plaintext = v[safe: 0]?.text ?? ""
                note.html = v[safe: 1]?.text ?? ""
            }
            out.append(note)
        }
        return out
    }

    func saveAttachment(id: String, to url: URL) -> Bool {
        let source = Self.saveScript
            .replacingOccurrences(of: "%ATT%", with: Self.quoted(id))
            .replacingOccurrences(of: "%PATH%", with: Self.quoted(url.path))
        guard (try? run(source)) != nil else { return false }
        let size = (try? FileManager.default.attributesOfItem(atPath: url.path)[.size] as? NSNumber)?.intValue ?? 0
        return size > 0
    }

    // MARK: AppleScript

    private func run(_ source: String) throws -> NSAppleEventDescriptor {
        guard let script = NSAppleScript(source: source) else { throw NotesError.script(0, "") }
        var error: NSDictionary?
        let result = script.executeAndReturnError(&error)
        if let error {
            let number = error[NSAppleScript.errorNumber] as? Int ?? 0
            if number == -1743 || number == -1744 { throw NotesError.notPermitted }
            throw NotesError.script(number, error[NSAppleScript.errorMessage] as? String ?? "")
        }
        return result
    }

    /// An AppleScript string literal.
    nonisolated static func quoted(_ s: String) -> String {
        "\"" + s.replacingOccurrences(of: "\\", with: "\\\\").replacingOccurrences(of: "\"", with: "\\\"") + "\""
    }

    /// Every folder, nested ones too: {id, name, container id, account id, account name, note count}.
    static let foldersScript = """
    on walk(fs, aid, an, out)
      tell application id "com.apple.Notes"
        repeat with f in fs
          set cid to ""
          try
            set cid to id of container of f
          end try
          set end of out to {id of f, name of f, cid, aid, an, (count of notes of f)}
          set subs to folders of f
          if (count of subs) > 0 then set out to my walk(subs, aid, an, out)
        end repeat
      end tell
      return out
    end walk

    on run
      set out to {}
      tell application id "com.apple.Notes" to set accs to accounts
      repeat with a in accs
        tell application id "com.apple.Notes"
          set aid to id of a
          set an to name of a
          set fs to folders of a
        end tell
        set out to my walk(fs, aid, an, out)
      end repeat
      return out
    end run
    """

    /// One page of a folder's notes as columns: ids, names, locked, created, modified,
    /// plain texts (missing value if a locked note blocks the bulk read), bodies, attachment ids, names.
    static let pageScript = """
    with timeout of 300 seconds
      tell application id "com.apple.Notes"
        set f to folder id %FOLDER%
        set n to count of notes of f
        if n < %START% then return {{}, {}, {}, {}, {}, {}, {}, {}, {}}
        set e to %END%
        if e > n then set e to n
        set ns to a reference to (notes %START% thru e of f)
        set ids to id of ns
        set nms to name of ns
        set lks to password protected of ns
        set cds to creation date of ns
        set mds to modification date of ns
        set pts to missing value
        set bds to missing value
        try
          set pts to plaintext of ns
          set bds to body of ns
        on error
          set pts to missing value
          set bds to missing value
        end try
        set aids to id of attachments of ns
        set anms to name of attachments of ns
        return {ids, nms, lks, cds, mds, pts, bds, aids, anms}
      end tell
    end timeout
    """

    static let noteScript = """
    tell application id "com.apple.Notes"
      set nt to note id %NOTE%
      return {plaintext of nt, body of nt}
    end tell
    """

    static let saveScript = """
    with timeout of 120 seconds
      tell application id "com.apple.Notes"
        save attachment id %ATT% in (POSIX file %PATH%)
      end tell
    end timeout
    """
}

// MARK: - Turning notes into favorites

enum NoteText {
    /// The favorite's title and text for a note. Notes' plain text starts with the title line and
    /// holds U+FFFC where an attachment sits; both are dropped. A note that is only a title keeps
    /// the title as its text (unless it has attachments, which then carry it).
    static func clean(name: String, plaintext: String) -> (title: String, body: String) {
        let title = name.trimmingCharacters(in: .whitespacesAndNewlines)
        var text = plaintext
            .replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
            .replacingOccurrences(of: "\u{2028}", with: "\n")
            .replacingOccurrences(of: "\u{2029}", with: "\n")
            .replacingOccurrences(of: "\u{FFFC}", with: "")
        var lines = text.components(separatedBy: "\n")
        while let first = lines.first, first.trimmingCharacters(in: .whitespaces).isEmpty { lines.removeFirst() }
        if let first = lines.first, !title.isEmpty, first.trimmingCharacters(in: .whitespaces) == title { lines.removeFirst() }
        text = lines.map { $0.replacingOccurrences(of: "\\s+$", with: "", options: .regularExpression) }.joined(separator: "\n")
        return (title, text.trimmingCharacters(in: .whitespacesAndNewlines))
    }

    /// Tables in the HTML body as text: one line per row, cells separated by " | ", tables
    /// separated by a blank line. Notes leaves tables out of a note's plain text.
    static func tableText(html: String) -> String {
        guard html.range(of: "<table", options: .caseInsensitive) != nil else { return "" }
        func matches(_ pattern: String, in text: String) -> [String] {
            guard let re = try? NSRegularExpression(pattern: pattern, options: [.caseInsensitive, .dotMatchesLineSeparators]) else { return [] }
            let ns = text as NSString
            return re.matches(in: text, range: NSRange(location: 0, length: ns.length)).map { ns.substring(with: $0.range(at: 1)) }
        }
        var tables: [String] = []
        for table in matches("<table[^>]*>(.*?)</table>", in: html) {
            var rows: [String] = []
            for row in matches("<tr[^>]*>(.*?)</tr>", in: table) {
                let cells = matches("<t[dh][^>]*>(.*?)</t[dh]>", in: row).map(cellText)
                if cells.contains(where: { !$0.isEmpty }) { rows.append(cells.joined(separator: " | ")) }
            }
            if !rows.isEmpty { tables.append(rows.joined(separator: "\n")) }
        }
        return tables.joined(separator: "\n\n")
    }

    /// A table cell's HTML as one line of text.
    static func cellText(_ html: String) -> String {
        var t = html.replacingOccurrences(of: "<br[^>]*>|</div>|</p>", with: " ", options: [.regularExpression, .caseInsensitive])
        t = t.replacingOccurrences(of: "<[^>]+>", with: "", options: .regularExpression)
        for (entity, char) in [("&nbsp;", " "), ("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&#39;", "'"), ("&apos;", "'"), ("&amp;", "&")] {
            t = t.replacingOccurrences(of: entity, with: char)
        }
        if let re = try? NSRegularExpression(pattern: "&#(x?)([0-9A-Fa-f]+);") {
            let ns = t as NSString
            var out = ""
            var last = 0
            for m in re.matches(in: t, range: NSRange(location: 0, length: ns.length)) {
                out += ns.substring(with: NSRange(location: last, length: m.range.location - last))
                let hex = ns.substring(with: m.range(at: 1)) == "x"
                let code = UInt32(ns.substring(with: m.range(at: 2)), radix: hex ? 16 : 10)
                out += code.flatMap(Unicode.Scalar.init).map { String(Character($0)) } ?? ns.substring(with: m.range)
                last = m.range.location + m.range.length
            }
            out += ns.substring(from: last)
            t = out
        }
        return t.components(separatedBy: .whitespacesAndNewlines).filter { !$0.isEmpty }.joined(separator: " ")
    }

    /// The note's text with its tables, which Notes' plain text leaves out (unless the cells are
    /// already in the text).
    static func withTables(body: String, html: String) -> String {
        let tables = tableText(html: html)
        guard !tables.isEmpty else { return body }
        let cells = tables.components(separatedBy: CharacterSet(charactersIn: "|\n")).map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        if !cells.isEmpty, cells.allSatisfy({ body.contains($0) }) { return body }
        return body.isEmpty ? tables : body + "\n\n" + tables
    }

    /// Link when the whole text is one URL, else text (notes are prose; no code guessing).
    static func kind(_ body: String) -> FavoriteKind {
        ClipboardReader.isLink(body.trimmingCharacters(in: .whitespacesAndNewlines)) ? .link : .text
    }

    /// Images embedded in the HTML body as `data:image/...;base64,` URLs.
    static func inlineImages(html: String) -> [(data: Data, ext: String)] {
        guard html.contains("data:image") else { return [] }
        let pattern = #"<img[^>]*?src\s*=\s*["']data:image/([A-Za-z0-9.+-]+);base64,([^"']+)["']"#
        guard let re = try? NSRegularExpression(pattern: pattern, options: [.caseInsensitive]) else { return [] }
        let ns = html as NSString
        return re.matches(in: html, range: NSRange(location: 0, length: ns.length)).compactMap { m in
            let type = ns.substring(with: m.range(at: 1)).lowercased()
            let b64 = ns.substring(with: m.range(at: 2)).removingPercentEncoding ?? ns.substring(with: m.range(at: 2))
            guard let data = Data(base64Encoded: b64, options: .ignoreUnknownCharacters), !data.isEmpty else { return nil }
            let ext: String
            switch type {
            case "jpeg", "jpg", "pjpeg": ext = "jpg"
            case "svg+xml": ext = "svg"
            default: ext = type.filter { $0.isLetter || $0.isNumber }
            }
            return ext.isEmpty ? nil : (data, ext)
        }
    }

    /// A safe file name (no path separators or control characters, at most 100 characters).
    static func fileName(_ s: String, fallback: String) -> String {
        let bad = CharacterSet(charactersIn: "/:\\").union(.controlCharacters).union(.newlines)
        var name = s.components(separatedBy: bad).joined(separator: " ").trimmingCharacters(in: .whitespaces)
        while name.hasPrefix(".") { name.removeFirst() }
        if name.isEmpty { name = fallback }
        if name.count > 100 {
            let ext = (name as NSString).pathExtension
            let stem = String((name as NSString).deletingPathExtension.prefix(ext.isEmpty || ext.count > 10 ? 100 : 99 - ext.count))
            name = ext.isEmpty || ext.count > 10 ? stem : stem + "." + ext
        }
        return name
    }

    /// Apple Notes' name for its Recently Deleted folder in every language it ships (from
    /// NotesShared.framework's Localizable.loctable, macOS 26).
    static let recentlyDeletedNames: Set<String> = [
        "Recently Deleted", "最近删除", "最近刪除", "最近削除した項目", "최근 삭제된 항목", "Zuletzt gelöscht",
        "Recién eliminado", "Eliminadas", "Suppr. récentes", "Eliminate", "Recent verwijderd", "Ostatnio usunięte",
        "Apagadas", "Недавно удаленные", "Недавно видалені", "Son Silinenler", "المحذوفة مؤخرًا", "हालिया डिलीट किए गए",
        "Baru Dihapus", "Terbaru Dipadam", "ที่ลบล่าสุด", "Đã xóa gần đây", "נמחקו לאחרונה", "Nemrég törölt",
        "Äskettäin poistetut", "Πρόσφατες διαγραφές", "Eliminades fa poc", "Senast raderade", "Nylig slettet",
        "Slettet for nylig", "Nedávno smazané", "Nedávno vymazané", "Nedavno izbrisano", "Șterse recent", "Nedavno obrisano",
    ]

    static func isRecentlyDeleted(_ name: String) -> Bool {
        recentlyDeletedNames.contains(name.trimmingCharacters(in: .whitespaces))
    }
}

// MARK: - Apple Event descriptors

extension NSAppleEventDescriptor {
    /// 'msng' — AppleScript's `missing value`.
    var isMissing: Bool { descriptorType == typeType && typeCodeValue == 0x6D73_6E67 }

    var listItems: [NSAppleEventDescriptor] {
        guard !isMissing, numberOfItems > 0 else { return [] }
        return (1...numberOfItems).compactMap { atIndex($0) }
    }

    var text: String? { isMissing ? nil : stringValue }
    var date: Date? { isMissing ? nil : dateValue }
}

extension Array {
    subscript(safe i: Int) -> Element? { indices.contains(i) ? self[i] : nil }
}

// MARK: - Demo

/// Sample Notes for demo mode (MockCore) and screenshots: no Apple Events, nothing real read.
@MainActor
final class DemoNotesSource: NotesSource {
    private let folderList: [NotesFolder] = [
        NotesFolder(id: "demo-recipes", name: "Recipes", parentId: nil, accountId: "icloud", accountName: "iCloud", noteCount: 4),
        NotesFolder(id: "demo-family", name: "Family", parentId: nil, accountId: "icloud", accountName: "iCloud", noteCount: 3),
        NotesFolder(id: "demo-travel", name: "Travel", parentId: nil, accountId: "icloud", accountName: "iCloud", noteCount: 2),
        NotesFolder(id: "demo-japan", name: "Japan 2026", parentId: "demo-travel", accountId: "icloud", accountName: "iCloud", noteCount: 2),
        NotesFolder(id: "demo-deleted", name: "Recently Deleted", parentId: nil, accountId: "icloud", accountName: "iCloud", noteCount: 3),
    ]

    func requestAccess() async -> NotesAccess { .granted }
    func folders() throws -> [NotesFolder] { folderList }

    func notes(inFolder folderId: String, from start: Int, count: Int) throws -> [NotesNote] {
        guard let f = folderList.first(where: { $0.id == folderId }), start <= f.noteCount else { return [] }
        return (start...min(f.noteCount, start + count - 1)).map { i in
            let name = "\(f.name) \(i)"
            var n = NotesNote(id: "\(folderId)-\(i)", name: name, plaintext: i == 2 ? name : "\(name)\nA few lines from Notes.",
                              html: "", locked: false, created: nil, modified: Date(timeIntervalSince1970: 1_790_000_000))
            if i == 2 { n.attachmentIds = ["\(folderId)-photo"]; n.attachmentNames = ["IMG_0042.HEIC"] }
            return n
        }
    }

    func saveAttachment(id: String, to url: URL) -> Bool { false }
}
