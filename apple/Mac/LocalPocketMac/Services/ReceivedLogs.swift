import Foundation
import LocalPocketKit

/// Activity logs that my other devices send here are kept as files in
/// `<data dir>/received-logs/<device name>/` instead of going to History and the clipboard, so a
/// person or an agent on this Mac can read them (docs/activity-log.md "Logs sent to the Mac").
///
/// A log is recognised by its export name, `FaveShare-log-<device>-<YYYY-MM-DD-HHmm>.txt`
/// (`ActivityLog.exportFileName`), whichever way it was sent: Settings › Send activity log on the
/// iPhone, or a shared log file sent with Send to … from any phone. The wire format is unchanged,
/// so an older Mac simply shows the file in History.
struct ReceivedLogs {
    static let folderName = "received-logs"

    /// `<data dir>/received-logs`.
    let root: URL
    /// Files kept per device; the oldest go first.
    var keepPerDevice = 20

    init(dataDirectory: URL) {
        root = dataDirectory.appendingPathComponent(Self.folderName, isDirectory: true)
    }

    /// True for `FaveShare-log-<device>-YYYY-MM-DD-HHmm.txt`.
    static func isLogName(_ name: String) -> Bool {
        name.range(of: #"^FaveShare-log-.+-[0-9]{4}-[0-9]{2}-[0-9]{2}-[0-9]{4}\.txt$"#, options: .regularExpression) != nil
    }

    /// The device's folder name: its name with characters unsafe in file names replaced.
    static func folderName(for device: String) -> String {
        let bad = CharacterSet(charactersIn: "/\\:*?\"<>|").union(.newlines).union(.controlCharacters)
        var name = device.trimmingCharacters(in: .whitespacesAndNewlines)
            .unicodeScalars.map { bad.contains($0) ? "-" : String($0) }.joined()
            .trimmingCharacters(in: .whitespaces)
        while name.hasPrefix(".") { name.removeFirst() }   // never a hidden folder, "." or ".."
        return name.isEmpty ? "device" : name
    }

    /// Whether any log has been received (Settings shows "Logs from my devices" then).
    var hasLogs: Bool {
        let fm = FileManager.default
        let devices = (try? fm.contentsOfDirectory(at: root, includingPropertiesForKeys: nil, options: .skipsHiddenFiles)) ?? []
        return devices.contains { dir in
            ((try? fm.contentsOfDirectory(atPath: dir.path)) ?? []).contains { $0.hasSuffix(".txt") }
        }
    }

    struct Outcome: Equatable {
        /// The files written, in arrival order.
        var saved: [URL]
        /// The other clip ids, for the usual arrival handling (History toast, clipboard).
        var rest: [String]
    }

    /// Keeps the activity logs among `clipIds` (items just sent here by `fromName`) as files and
    /// removes them from History. A log that can't be kept stays in History like any file.
    func take(clipIds: [String], fromName: String, core: any LocalPocketCore) async -> Outcome {
        guard !clipIds.isEmpty, let all = try? await core.history(search: "") else {
            return Outcome(saved: [], rest: clipIds)
        }
        var saved: [URL] = []
        var taken: [String] = []
        for id in clipIds {
            guard let clip = all.first(where: { $0.id == id }), Self.isLogName(clip.text),
                  case .file(let source)? = try? await core.clipContent(id: id) else { continue }
            do {
                saved.append(try save(source, named: clip.text, from: fromName))
                taken.append(id)
            } catch {
                ActivityLog.warn("log", "Couldn't keep an activity log from \(fromName): \(error.localizedDescription)")
            }
        }
        guard !taken.isEmpty else { return Outcome(saved: [], rest: clipIds) }
        do {
            try await core.removeClips(ids: taken)
        } catch {
            ActivityLog.warn("log", "Received activity log kept, but not removed from History: \(error.localizedDescription)")
        }
        for url in saved {
            ActivityLog.info("log", "Received activity log from \(fromName): \(Self.folderName)/\(url.deletingLastPathComponent().lastPathComponent)/\(url.lastPathComponent)")
        }
        return Outcome(saved: saved, rest: clipIds.filter { !taken.contains($0) })
    }

    /// Copies `source` to `<root>/<device>/<name>` (" 2", " 3"… when that name is taken), dated
    /// now so the newest received is the newest file, then drops the oldest past `keepPerDevice`.
    func save(_ source: URL, named name: String, from device: String) throws -> URL {
        let fm = FileManager.default
        let dir = root.appendingPathComponent(Self.folderName(for: device), isDirectory: true)
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        let stem = (name as NSString).deletingPathExtension
        var dest = dir.appendingPathComponent(name)
        var n = 2
        while fm.fileExists(atPath: dest.path) {
            dest = dir.appendingPathComponent("\(stem) \(n).txt")
            n += 1
        }
        try fm.copyItem(at: source, to: dest)
        try? fm.setAttributes([.modificationDate: Date()], ofItemAtPath: dest.path)
        prune(dir)
        return dest
    }

    private func prune(_ dir: URL) {
        let fm = FileManager.default
        let files = ((try? fm.contentsOfDirectory(at: dir, includingPropertiesForKeys: [.contentModificationDateKey], options: .skipsHiddenFiles)) ?? [])
            .filter { $0.pathExtension == "txt" }
            .map { ($0, (try? $0.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate) ?? .distantPast) }
            .sorted { $0.1 > $1.1 }
        for (url, _) in files.dropFirst(keepPerDevice) { try? fm.removeItem(at: url) }
    }
}
