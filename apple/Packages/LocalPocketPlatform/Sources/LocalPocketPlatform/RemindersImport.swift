import Foundation
import EventKit
import Observation
import LocalPocketKit

// "Import from Reminders" on iPhone and Mac: reminders become favorites, lists become
// collections. EventKit is Apple's public interface for Reminders (full-access permission,
// `NSRemindersFullAccessUsageDescription`; the Mac needs the
// `com.apple.security.personal-information.calendars` entitlement). Due dates, alerts and
// checkboxes have no place in a favorite, so a reminder comes in as text: its title, notes, link
// and due date. User-visible strings resolve in the app's own catalog (Bundle.main).

/// A Reminders list.
public struct ReminderList: Identifiable, Hashable, Sendable {
    public var id: String
    public var title: String
    /// The account it lives in ("iCloud", "On My iPhone").
    public var accountTitle: String
    public var openCount: Int
    public var completedCount: Int
    public init(id: String, title: String, accountTitle: String, openCount: Int, completedCount: Int) {
        self.id = id; self.title = title; self.accountTitle = accountTitle
        self.openCount = openCount; self.completedCount = completedCount
    }
}

/// One reminder as EventKit reports it.
public struct ReminderItem: Hashable, Sendable {
    public var id: String
    public var title: String
    public var notes: String?
    public var url: URL?
    public var completed: Bool
    public var completionDate: Date?
    /// Due date; `hasTime` false for an all-day due date.
    public var due: Date?
    public var dueHasTime: Bool
    public var created: Date?
    public var modified: Date?
    public init(id: String, title: String, notes: String? = nil, url: URL? = nil, completed: Bool = false, completionDate: Date? = nil,
                due: Date? = nil, dueHasTime: Bool = false, created: Date? = nil, modified: Date? = nil) {
        self.id = id; self.title = title; self.notes = notes; self.url = url; self.completed = completed
        self.completionDate = completionDate; self.due = due; self.dueHasTime = dueHasTime; self.created = created; self.modified = modified
    }
}

public enum RemindersAccess: Equatable, Sendable {
    case granted
    /// Said no, or turned off later in Settings › Privacy & Security › Reminders.
    case denied
    /// Not allowed on this device (Screen Time or a device profile).
    case restricted
    case failed(String)
}

/// Where reminders come from: EventKit in the apps, a fake in tests, sample lists in demo mode.
@MainActor
public protocol RemindersSource: AnyObject {
    func requestAccess() async -> RemindersAccess
    func lists() async throws -> [ReminderList]
    func reminders(inList listId: String, includeCompleted: Bool) async throws -> [ReminderItem]
}

/// Reminders through EventKit.
@MainActor
public final class EventKitRemindersSource: RemindersSource {
    private var store = EKEventStore()

    public init() {}

    public func requestAccess() async -> RemindersAccess {
        switch EKEventStore.authorizationStatus(for: .reminder) {
        case .fullAccess: return .granted
        case .restricted: return .restricted
        case .denied, .writeOnly: return .denied
        case .notDetermined: break
        @unknown default: break
        }
        do {
            let ok = try await store.requestFullAccessToReminders()
            // A store made before access was granted can miss lists until it is recreated.
            if ok { store = EKEventStore() }
            return ok ? .granted : .denied
        } catch {
            return .failed(error.localizedDescription)
        }
    }

    public func lists() async throws -> [ReminderList] {
        let calendars = store.calendars(for: .reminder)
        let all = await fetch(store.predicateForReminders(in: calendars))
        var open: [String: Int] = [:], done: [String: Int] = [:]
        for r in all {
            if r.completed { done[r.listId, default: 0] += 1 } else { open[r.listId, default: 0] += 1 }
        }
        return calendars.map { c in
            ReminderList(id: c.calendarIdentifier, title: c.title, accountTitle: c.source?.title ?? "",
                         openCount: open[c.calendarIdentifier] ?? 0, completedCount: done[c.calendarIdentifier] ?? 0)
        }
    }

    public func reminders(inList listId: String, includeCompleted: Bool) async throws -> [ReminderItem] {
        guard let cal = store.calendar(withIdentifier: listId) else { return [] }
        let predicate = includeCompleted
            ? store.predicateForReminders(in: [cal])
            : store.predicateForIncompleteReminders(withDueDateStarting: nil, ending: nil, calendars: [cal])
        return await fetch(predicate).map(\.item)
            .sorted { ($0.created ?? .distantPast, $0.id) < ($1.created ?? .distantPast, $1.id) }
    }

    private struct Fetched: Sendable { var listId: String; var item: ReminderItem; var completed: Bool { item.completed } }

    private func fetch(_ predicate: NSPredicate) async -> [Fetched] {
        await withCheckedContinuation { (c: CheckedContinuation<[Fetched], Never>) in
            store.fetchReminders(matching: predicate) { reminders in
                let items = (reminders ?? []).map { r -> Fetched in
                    let comps = r.dueDateComponents
                    var due: Date?
                    if let comps { due = (comps.calendar ?? Calendar.current).date(from: comps) }
                    let item = ReminderItem(id: r.calendarItemIdentifier, title: r.title ?? "", notes: r.notes, url: r.url,
                                            completed: r.isCompleted, completionDate: r.completionDate,
                                            due: due, dueHasTime: comps?.hour != nil, created: r.creationDate, modified: r.lastModifiedDate)
                    return Fetched(listId: r.calendar?.calendarIdentifier ?? "", item: item)
                }
                c.resume(returning: items)
            }
        }
    }
}

/// Sample lists for demo mode (MockCore) and screenshots: no permission, nothing real read.
@MainActor
public final class DemoRemindersSource: RemindersSource {
    public init() {}
    private let data: [(ReminderList, [ReminderItem])] = {
        let t = Date(timeIntervalSince1970: 1_790_000_000)
        return [
            (ReminderList(id: "demo-groceries", title: "Groceries", accountTitle: "iCloud", openCount: 4, completedCount: 2), [
                ReminderItem(id: "g1", title: "Oat milk", created: t, modified: t),
                ReminderItem(id: "g2", title: "Sourdough from the bakery on Elm St", created: t, modified: t),
                ReminderItem(id: "g3", title: "Apples", notes: "The small sweet ones the kids like", created: t, modified: t),
                ReminderItem(id: "g4", title: "Coffee beans", url: URL(string: "https://example.com/beans"), created: t, modified: t),
                ReminderItem(id: "g5", title: "Eggs", completed: true, completionDate: t, created: t, modified: t),
                ReminderItem(id: "g6", title: "Butter", completed: true, completionDate: t, created: t, modified: t),
            ]),
            (ReminderList(id: "demo-family", title: "Family", accountTitle: "iCloud", openCount: 3, completedCount: 0), [
                ReminderItem(id: "f1", title: "Book the dentist for Mia", due: t.addingTimeInterval(86_400 * 3), dueHasTime: false, created: t, modified: t),
                ReminderItem(id: "f2", title: "Pay school trip", notes: "Ref 2041-MIA", due: t.addingTimeInterval(86_400), dueHasTime: true, created: t, modified: t),
                ReminderItem(id: "f3", title: "Grandma's birthday gift", created: t, modified: t),
            ]),
            (ReminderList(id: "demo-work", title: "Work", accountTitle: "iCloud", openCount: 2, completedCount: 5), [
                ReminderItem(id: "w1", title: "Expense report", created: t, modified: t),
                ReminderItem(id: "w2", title: "Slides for Monday", url: URL(string: "https://example.com/deck"), created: t, modified: t),
            ]),
        ]
    }()

    public func requestAccess() async -> RemindersAccess { .granted }
    /// Counts come from the sample items themselves, so the list and the import always agree.
    public func lists() async throws -> [ReminderList] {
        data.map { list, items in
            var l = list
            l.openCount = items.filter { !$0.completed }.count
            l.completedCount = items.filter(\.completed).count
            return l
        }
    }
    public func reminders(inList listId: String, includeCompleted: Bool) async throws -> [ReminderItem] {
        (data.first { $0.0.id == listId }?.1 ?? []).filter { includeCompleted || !$0.completed }
    }
}

// MARK: - Turning reminders into favorites

public enum ReminderText {
    /// The favorite for a reminder: its title, and as text its notes, link, due date (and when it
    /// was completed, for completed ones). A bare reminder ("Oat milk") keeps its title as the text;
    /// a reminder that is only a link is saved as a link.
    public static func favorite(for r: ReminderItem, locale: Locale = .current, timeZone: TimeZone = .current) -> (title: String, body: String, kind: FavoriteKind) {
        let title = r.title.trimmingCharacters(in: .whitespacesAndNewlines)
        let notes = (r.notes ?? "")
            .replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "\n")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let link = r.url?.absoluteString.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        var lines: [String] = []
        if !notes.isEmpty { lines.append(notes) }
        if !link.isEmpty, !notes.contains(link) { lines.append(link) }
        if let due = r.due { lines.append(String(localized: "Due: \(format(due, time: r.dueHasTime, locale: locale, timeZone: timeZone))")) }
        if r.completed {
            lines.append(r.completionDate.map { String(localized: "Completed: \(format($0, time: false, locale: locale, timeZone: timeZone))") }
                         ?? String(localized: "Completed"))
        }
        if lines == [link], !link.isEmpty, isLink(link) { return (title, link, .link) }
        if lines.isEmpty { return (title, title, isLink(title) ? .link : .text) }
        return (title, lines.joined(separator: "\n\n"), .text)
    }

    static func format(_ d: Date, time: Bool, locale: Locale, timeZone: TimeZone) -> String {
        var style = Date.FormatStyle(date: .abbreviated, time: time ? .shortened : .omitted, locale: locale)
        style.timeZone = timeZone
        return d.formatted(style)
    }

    static func isLink(_ s: String) -> Bool {
        guard !s.contains(where: \.isWhitespace), let u = URL(string: s), let scheme = u.scheme?.lowercased() else { return false }
        return ["http", "https"].contains(scheme) && u.host?.isEmpty == false
    }
}

// MARK: - Ledger

/// What was imported already, so importing again adds only new items and updates changed ones.
/// One small JSON file per device (item id → favorite id + the item's modification date).
public final class ImportLedger {
    public struct Entry: Codable, Equatable, Sendable {
        public var favoriteId: String?
        public var modified: Date
        public init(favoriteId: String?, modified: Date) { self.favoriteId = favoriteId; self.modified = modified }
    }

    public let url: URL
    public private(set) var entries: [String: Entry] = [:]

    public init(url: URL) {
        self.url = url
        if let data = try? Data(contentsOf: url), let e = try? JSONDecoder().decode([String: Entry].self, from: data) { entries = e }
    }

    public subscript(id: String) -> Entry? {
        get { entries[id] }
        set { entries[id] = newValue }
    }

    public func save() {
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        if let data = try? JSONEncoder().encode(entries) { try? data.write(to: url, options: .atomic) }
    }
}

// MARK: - Import

/// Import from Reminders: ask for access, pick lists, copy reminders into Favorites.
@MainActor
@Observable
public final class RemindersImportModel {
    public enum Phase: Equatable, Sendable {
        case intro, connecting, denied, restricted, choose, importing, done
        case failed(String)
    }

    public struct ListRow: Identifiable, Equatable, Sendable {
        public var list: ReminderList
        public var selected: Bool
        public var id: String { list.id }
    }

    public struct Summary: Equatable, Sendable {
        public var created = 0
        /// Changed in Reminders since the last import: the favorite was updated.
        public var updated = 0
        public var unchanged = 0
        /// Imported before, then deleted in FaveShare: not brought back.
        public var deletedHere = 0
        /// Reminders without a title or anything else.
        public var empty = 0
        public var failed = 0
        public var collectionsCreated = 0
        public var imported: Int { created + updated }
        public init() {}
    }

    public var isPresented = false
    public private(set) var phase: Phase = .intro
    public var rows: [ListRow] = []
    /// Completed reminders too (off: only open ones).
    public var includeCompleted = false
    /// Each list becomes a collection of the same name (existing ones are reused).
    public var listsAsCollections = true
    /// With `listsAsCollections` off: where everything goes ("" = Unsorted).
    public var targetCollectionId = ""
    public private(set) var collections: [CollectionInfo] = []
    public private(set) var done = 0
    public private(set) var total = 0
    public private(set) var summary = Summary()
    /// The collection to show afterwards when everything went into one.
    public private(set) var resultCollectionId: String?
    public private(set) var lastError: String?

    @ObservationIgnored public let core: any LocalPocketCore
    @ObservationIgnored public let source: any RemindersSource
    @ObservationIgnored public let ledger: ImportLedger
    @ObservationIgnored public var requirePaid: () -> Bool = { true }
    @ObservationIgnored public var onFinished: () async -> Void = {}
    @ObservationIgnored private var cancelRequested = false

    public init(core: any LocalPocketCore, source: any RemindersSource, ledgerURL: URL) {
        self.core = core
        self.source = source
        self.ledger = ImportLedger(url: ledgerURL)
    }

    /// Opens the import (Mac sheet; the iPhone pushes it from Add). False without a subscription.
    @discardableResult
    public func begin() -> Bool {
        ActivityLog.screen("Import from Reminders")
        guard requirePaid() else { return false }
        guard phase != .importing else { isPresented = true; return true }
        phase = .intro
        rows = []
        summary = Summary()
        lastError = nil
        isPresented = true
        return true
    }

    public func close() {
        if phase == .importing { cancelRequested = true }
        isPresented = false
    }

    public func cancel() { cancelRequested = true }

    public func connect() async {
        phase = .connecting
        let access = await source.requestAccess()
        ActivityLog.log(access == .granted ? .info : .warn, "perm", "Reminders access: \(access)")
        switch access {
        case .granted: await loadLists()
        case .denied: phase = .denied
        case .restricted: phase = .restricted
        case .failed(let m): phase = .failed(m)
        }
    }

    public func loadLists() async {
        do {
            let lists = try await source.lists()
            let previous = Dictionary(rows.map { ($0.id, $0.selected) }, uniquingKeysWith: { a, _ in a })
            rows = lists.map { ListRow(list: $0, selected: previous[$0.id] ?? true) }
            collections = (try? await core.collections()) ?? []
            if !targetCollectionId.isEmpty, !collections.contains(where: { $0.id == targetCollectionId }) { targetCollectionId = "" }
            phase = .choose
        } catch {
            phase = .failed(error.localizedDescription)
        }
    }

    public func count(_ list: ReminderList) -> Int { list.openCount + (includeCompleted ? list.completedCount : 0) }
    public var selectedCount: Int { rows.filter(\.selected).reduce(0) { $0 + count($1.list) } }
    public var showsAccounts: Bool { Set(rows.map(\.list.accountTitle)).count > 1 }
    public var allSelected: Bool { !rows.isEmpty && rows.allSatisfy(\.selected) }
    public func setAll(_ on: Bool) { for i in rows.indices { rows[i].selected = on } }

    public func startImport() async {
        ActivityLog.ui("Tapped Import (Reminders)")
        guard phase == .choose, requirePaid() else { return }
        let chosen = rows.filter(\.selected).map(\.list)
        guard !chosen.isEmpty, selectedCount > 0 else { return }
        phase = .importing
        cancelRequested = false
        summary = Summary()
        lastError = nil
        done = 0
        total = chosen.reduce(0) { $0 + count($1) }
        defer { ledger.save() }
        collections = (try? await core.collections()) ?? collections
        let trashed = Set(((try? await core.trash()) ?? []).map(\.id))
        var used = Set<String?>()

        for list in chosen where count(list) > 0 {
            if cancelRequested { break }
            let target: String?
            if listsAsCollections {
                do { target = try await collection(named: list.title) } catch {
                    lastError = error.localizedDescription
                    summary.failed += count(list)
                    done += count(list)
                    continue
                }
            } else {
                target = targetCollectionId.isEmpty ? nil : targetCollectionId
            }
            used.insert(target)
            let items: [ReminderItem]
            do { items = try await source.reminders(inList: list.id, includeCompleted: includeCompleted) } catch {
                lastError = error.localizedDescription
                continue
            }
            for item in items {
                if cancelRequested { break }
                await importItem(item, into: target, trashed: trashed)
                done += 1
                if done % 50 == 0 { await Task.yield() }
            }
        }
        total = max(total, done)
        resultCollectionId = used.count == 1 ? used.first ?? nil : nil
        phase = .done
        await onFinished()
    }

    /// An existing top-level collection with the same name, or a new one ("Only me").
    private func collection(named title: String) async throws -> String {
        let trimmed = title.trimmingCharacters(in: .whitespacesAndNewlines)
        let name = trimmed.isEmpty ? String(localized: "Reminders") : trimmed
        if let existing = collections.first(where: {
            $0.parentId == nil && $0.name.trimmingCharacters(in: .whitespacesAndNewlines)
                .compare(name, options: [.caseInsensitive, .widthInsensitive]) == .orderedSame
        }) { return existing.id }
        let id = try await core.createCollection(name: name, parentId: nil)
        collections.append(CollectionInfo(id: id, name: name, parentId: nil, colorIndex: 0, count: 0))
        summary.collectionsCreated += 1
        return id
    }

    private func importItem(_ item: ReminderItem, into collectionId: String?, trashed: Set<String>) async {
        let fav = ReminderText.favorite(for: item)
        let modified = item.modified ?? item.created ?? .distantPast
        if let entry = ledger[item.id] {
            guard modified.timeIntervalSince(entry.modified) > 1 else { summary.unchanged += 1; return }
            guard let fid = entry.favoriteId, !trashed.contains(fid), let current = try? await core.favorite(id: fid) else {
                summary.deletedHere += 1
                ledger[item.id] = .init(favoriteId: entry.favoriteId, modified: modified)
                return
            }
            do {
                if !fav.body.isEmpty, current.body != fav.body || current.summary.title != fav.title {
                    try await core.update(id: fid, title: fav.title.isEmpty ? nil : fav.title, body: fav.body, notes: nil)
                }
                summary.updated += 1
                ledger[item.id] = .init(favoriteId: fid, modified: modified)
            } catch {
                summary.failed += 1
                lastError = error.localizedDescription
            }
            return
        }
        guard !fav.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            summary.empty += 1
            ledger[item.id] = .init(favoriteId: nil, modified: modified)
            return
        }
        do {
            let id = try await core.createText(title: fav.title.isEmpty ? nil : fav.title, body: fav.body, kind: fav.kind, collectionId: collectionId)
            summary.created += 1
            ledger[item.id] = .init(favoriteId: id, modified: modified)
        } catch {
            summary.failed += 1
            lastError = error.localizedDescription
        }
    }
}

public extension RemindersImportModel.Summary {
    /// The result's detail lines (non-zero counts only), in the app's language.
    var lines: [String] {
        var out: [String] = []
        if created > 0 { out.append(String(localized: "New favorites: \(created)")) }
        if updated > 0 { out.append(String(localized: "Updated because they changed in Reminders: \(updated)")) }
        if collectionsCreated > 0 { out.append(String(localized: "New collections: \(collectionsCreated)")) }
        if unchanged > 0 { out.append(String(localized: "Already imported, unchanged: \(unchanged)")) }
        if deletedHere > 0 { out.append(String(localized: "Deleted in FaveShare, not brought back: \(deletedHere)")) }
        if empty > 0 { out.append(String(localized: "Empty reminders skipped: \(empty)")) }
        return out
    }
}
