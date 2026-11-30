import XCTest
import LocalPocketKit
@testable import LocalPocketPlatform

/// How a reminder becomes a favorite, and the import ledger (docs: Import from Reminders).
final class RemindersTextTests: XCTestCase {
    private let en = Locale(identifier: "en_US")
    private let utc = TimeZone(identifier: "UTC")!

    private func fav(_ r: ReminderItem) -> (title: String, body: String, kind: FavoriteKind) {
        ReminderText.favorite(for: r, locale: en, timeZone: utc)
    }

    private func date(_ s: String) -> Date { ISO8601DateFormatter().date(from: s)! }

    func testBareReminderKeepsItsTitleAsTheText() {
        // Case: a reminder titled "  Oat milk " with nothing else.
        // Expected: title and text "Oat milk" (trimmed), a text favorite.
        let f = fav(ReminderItem(id: "1", title: "  Oat milk "))
        XCTAssertEqual(f.title, "Oat milk")
        XCTAssertEqual(f.body, "Oat milk")
        XCTAssertEqual(f.kind, .text)
    }

    func testReminderThatIsOnlyALinkIsALink() {
        // Expected: a link favorite whose text is the URL, title kept.
        let f = fav(ReminderItem(id: "1", title: "Coffee beans", url: URL(string: "https://example.com/beans")))
        XCTAssertEqual(f.body, "https://example.com/beans")
        XCTAssertEqual(f.kind, .link)
        XCTAssertEqual(f.title, "Coffee beans")
        // A bare reminder whose title is a URL is a link too.
        XCTAssertEqual(fav(ReminderItem(id: "2", title: "https://example.com")).kind, .link)
    }

    func testNotesLinkAndDueDateBecomeTheText() {
        // Case: notes, a link and an all-day due date.
        // Expected: notes, link, "Due: Nov 30, 2026" separated by blank lines; a text favorite.
        let f = fav(ReminderItem(id: "1", title: "Pay school trip", notes: "Ref 2041\r\nCash only  ", url: URL(string: "https://school.example/pay"),
                                 due: date("2026-11-30T00:00:00Z"), dueHasTime: false))
        XCTAssertEqual(f.body, "Ref 2041\nCash only\n\nhttps://school.example/pay\n\nDue: Nov 30, 2026")
        XCTAssertEqual(f.kind, .text)
    }

    func testDueTimeIsShownWhenItHasOne() {
        // Case: "Dentist" due Nov 30, 2026 at 09:00 UTC, with a time.
        // Expected: the text starts with "Due: Nov 30, 2026" and contains "9:00".
        let f = fav(ReminderItem(id: "1", title: "Dentist", due: date("2026-11-30T09:00:00Z"), dueHasTime: true))
        XCTAssertTrue(f.body.hasPrefix("Due: Nov 30, 2026"), f.body)
        XCTAssertTrue(f.body.contains("9:00"), f.body)
    }

    func testLinkAlreadyInTheNotesIsNotRepeated() {
        // Case: notes "See https://example.com/a" and the link https://example.com/a.
        // Expected: the text is just "See https://example.com/a"; the link is not added again.
        let f = fav(ReminderItem(id: "1", title: "Read", notes: "See https://example.com/a", url: URL(string: "https://example.com/a")))
        XCTAssertEqual(f.body, "See https://example.com/a")
    }

    func testCompletedRemindersSayWhen() {
        // Case: "Eggs" completed on Nov 28, 2026, and "Eggs" completed with no completion date.
        // Expected: texts "Completed: Nov 28, 2026" and "Completed".
        XCTAssertEqual(fav(ReminderItem(id: "1", title: "Eggs", completed: true, completionDate: date("2026-11-28T10:00:00Z"))).body,
                       "Completed: Nov 28, 2026")
        XCTAssertEqual(fav(ReminderItem(id: "2", title: "Eggs", completed: true)).body, "Completed")
    }

    func testEmptyReminderHasNoText() {
        // Expected: empty title and text (the import skips it as empty).
        let f = fav(ReminderItem(id: "1", title: "  ", notes: " \n "))
        XCTAssertEqual(f.body, "")
    }

    func testLedgerSurvivesARestartAndIgnoresABrokenFile() throws {
        // Case: a new ledger saves r1 (favorite f1, modified at 100) and r2 (no favorite, at 200);
        // a second ledger reads the same file; then the file is overwritten with "not json".
        // Expected: empty before any file; the second ledger has r1 exactly as saved, r2 with no
        // favorite, 2 entries; a ledger read from the broken file is empty.
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("ledger-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let url = dir.appendingPathComponent("sub/reminders-import.json")
        let a = ImportLedger(url: url)
        XCTAssertTrue(a.entries.isEmpty, "no file yet")
        a["r1"] = .init(favoriteId: "f1", modified: Date(timeIntervalSince1970: 100))
        a["r2"] = .init(favoriteId: nil, modified: Date(timeIntervalSince1970: 200))
        a.save()
        let b = ImportLedger(url: url)
        XCTAssertEqual(b["r1"], .init(favoriteId: "f1", modified: Date(timeIntervalSince1970: 100)))
        XCTAssertEqual(b["r2"]?.favoriteId, nil)
        XCTAssertEqual(b.entries.count, 2)
        try Data("not json".utf8).write(to: url)
        XCTAssertTrue(ImportLedger(url: url).entries.isEmpty, "a broken file starts over instead of failing")
    }

    @MainActor
    func testDemoListsImportIntoTheDemoCore() async throws {
        // The iPhone and Mac demo mode: sample lists into MockCore.
        // Expected: 9 open reminders in 3 new collections; completed ones only when asked.
        let core = MockCore(deviceName: "iPhone", kind: .iphone, seed: false)
        let ledger = FileManager.default.temporaryDirectory.appendingPathComponent("demo-\(UUID().uuidString).json")
        defer { try? FileManager.default.removeItem(at: ledger) }
        let m = RemindersImportModel(core: core, source: DemoRemindersSource(), ledgerURL: ledger)
        XCTAssertTrue(m.begin())
        await m.connect()
        XCTAssertEqual(m.phase, .choose)
        XCTAssertEqual(m.selectedCount, 9)
        await m.startImport()
        XCTAssertEqual(m.summary.created, 9)
        XCTAssertEqual(m.summary.collectionsCreated, 3)
        let names = try await core.collections().map(\.name)
        XCTAssertEqual(Set(names), ["Groceries", "Family", "Work"])
        m.includeCompleted = true
        XCTAssertEqual(m.selectedCount, 11)
        m.begin()
        await m.connect()
        m.includeCompleted = true
        await m.startImport()
        XCTAssertEqual(m.summary.created, 2, "the two completed groceries")
        XCTAssertEqual(m.summary.unchanged, 9)
    }
}
