import Foundation
import LocalPocketKit
import LocalPocketInbox

/// Moves items the Share Extension wrote to `AppGroup/inbox/` into the library (architecture §10.2).
///
/// - A folder is processed only when its `manifest.json` exists (the extension writes it last).
/// - Text and links go through `createText`, files through `importFile` (streamed and hashed by the core).
/// - The folder is deleted only after the core accepted the item. A `.imported` marker is written
///   first, so if deletion fails the next run just deletes the folder instead of importing twice.
/// - Permanent problems (bad manifest, missing payload, invalid content) drop the folder; transient
///   ones (no space, core busy) keep it for the next run.
/// - Folders without a manifest older than `staleAfter` are abandoned extension writes and are removed.
/// - Safe to call repeatedly and concurrently: overlapping calls coalesce into one more pass.
public actor InboxIngestor {
    public struct Imported: Equatable, Sendable {
        public var favoriteId: String
        public var type: InboxItemType
        /// Set when the same file was already saved (core de-duplication).
        public var alreadyIn: String?
    }

    public struct Failure: Sendable {
        public var folder: String
        public var error: Error
        /// True when the folder was kept for a retry.
        public var kept: Bool
    }

    public struct Report: Sendable {
        public var imported: [Imported] = []
        public var failures: [Failure] = []
        /// Folders still being written by the extension.
        public var pending = 0
        public var isEmpty: Bool { imported.isEmpty && failures.isEmpty }
    }

    static let importedMarker = ".imported"

    private let group: AppGroup
    private let importer: InboxImporting
    private let staleAfter: TimeInterval
    private let now: @Sendable () -> Date
    private var running = false
    private var rerun = false

    public init(group: AppGroup, importer: InboxImporting, staleAfter: TimeInterval = 3600, now: @escaping @Sendable () -> Date = { Date() }) {
        self.group = group
        self.importer = importer
        self.staleAfter = staleAfter
        self.now = now
    }

    /// Imports every complete inbox item. Returns what happened in this call (empty if another
    /// call was already running; that call then runs one more pass).
    @discardableResult
    public func ingest() async -> Report {
        if running { rerun = true; return Report() }
        running = true
        defer { running = false }
        var report = Report()
        repeat {
            rerun = false
            await pass(into: &report)
        } while rerun
        return report
    }

    private func pass(into report: inout Report) async {
        let fm = FileManager.default
        guard let entries = try? fm.contentsOfDirectory(at: group.inboxURL, includingPropertiesForKeys: [.isDirectoryKey, .contentModificationDateKey],
                                                       options: [.skipsHiddenFiles]) else { return }
        var items: [(URL, InboxManifest)] = []
        for dir in entries where (try? dir.resourceValues(forKeys: [.isDirectoryKey]).isDirectory) == true {
            if fm.fileExists(atPath: dir.appendingPathComponent(Self.importedMarker).path) {
                try? fm.removeItem(at: dir)
                continue
            }
            let manifestURL = dir.appendingPathComponent(InboxManifest.fileName)
            guard let data = try? Data(contentsOf: manifestURL) else {
                let modified = (try? dir.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate) ?? .distantPast
                if now().timeIntervalSince(modified) > staleAfter { try? fm.removeItem(at: dir) } else { report.pending += 1 }
                continue
            }
            guard let manifest = try? InboxManifest.decode(data) else {
                try? fm.removeItem(at: dir)
                report.failures.append(Failure(folder: dir.lastPathComponent, error: CoreError.invalid(CoreText.l("Unreadable shared item.")), kept: false))
                continue
            }
            items.append((dir, manifest))
        }
        for (dir, manifest) in items.sorted(by: { $0.1.createdAt < $1.1.createdAt }) {
            do {
                let result = try await importItem(dir: dir, manifest: manifest)
                try? Data(result.favoriteId.utf8).write(to: dir.appendingPathComponent(Self.importedMarker))
                try? fm.removeItem(at: dir)
                report.imported.append(result)
            } catch {
                let permanent = Self.isPermanent(error)
                if permanent { try? fm.removeItem(at: dir) }
                report.failures.append(Failure(folder: dir.lastPathComponent, error: error, kept: !permanent))
            }
        }
    }

    private func importItem(dir: URL, manifest m: InboxManifest) async throws -> Imported {
        func run(_ collection: String?) async throws -> Imported {
            switch m.type {
            case .text:
                let id = try await importer.createText(title: m.title, body: m.text ?? "", kind: .text, collectionId: collection)
                return Imported(favoriteId: id, type: .text, alreadyIn: nil)
            case .link:
                let id = try await importer.createText(title: m.title, body: m.url ?? m.text ?? "", kind: .link, collectionId: collection)
                return Imported(favoriteId: id, type: .link, alreadyIn: nil)
            case .image, .movie, .file:
                guard let name = m.payloadFile else { throw CoreError.sourceMissing }
                let payload = dir.appendingPathComponent(InboxWriter.sanitizedFilename(name))
                guard FileManager.default.fileExists(atPath: payload.path) else { throw CoreError.sourceMissing }
                let r = try await importer.importFile(at: payload, title: m.title, collectionId: collection)
                return Imported(favoriteId: r.favoriteId, type: m.type, alreadyIn: r.alreadyIn)
            }
        }
        do {
            return try await run(m.collectionId)
        } catch CoreError.notFound where m.collectionId != nil {
            // The chosen collection was deleted since the share; save to Unsorted instead.
            return try await run(nil)
        }
    }

    /// Errors that will not go away by retrying.
    static func isPermanent(_ error: Error) -> Bool {
        guard let e = error as? CoreError else { return false }
        switch e {
        case .sourceMissing, .invalid, .corrupt, .notFound: return true
        default: return false
        }
    }
}
