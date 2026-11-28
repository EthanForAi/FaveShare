import XCTest
import LocalPocketKit
import LocalPocketPlatform
import LocalPocketRustCore
@testable import LocalPocketMac

/// Reminders stand-in: lists and reminders in memory.
@MainActor
final class FakeReminders: RemindersSource {
    var access: RemindersAccess = .granted
    var listOrder: [ReminderList] = []
    var items: [String: [ReminderItem]] = [:]
    var listsError: Error?
    var listErrors: [String: Error] = [:]
    /// Runs when a list's reminders are read (e.g. to press Stop).
    var onRead: ((String) -> Void)?

    func requestAccess() async -> RemindersAccess { access }

    func lists() async throws -> [ReminderList] {
        if let listsError { throw listsError }
        return listOrder.map { l in
            var l = l
            l.openCount = (items[l.id] ?? []).filter { !$0.completed }.count
            l.completedCount = (items[l.id] ?? []).filter(\.completed).count
            return l
        }
    }

    func reminders(inList listId: String, includeCompleted: Bool) async throws -> [ReminderItem] {
        onRead?(listId)
        if let e = listErrors[listId] { throw e }
        return (items[listId] ?? []).filter { includeCompleted || !$0.completed }
    }

    func list(_ id: String, _ title: String, account: String = "iCloud") {
        listOrder.append(ReminderList(id: id, title: title, accountTitle: account, openCount: 0, completedCount: 0))
    }

    @discardableResult
    func add(_ list: String, _ title: String, notes: String? = nil, url: String? = nil, completed: Bool = false,
             due: Date? = nil, modified: Date = Date(timeIntervalSince1970: 1_790_000_000)) -> String {
        let id = "\(list)-\((items[list]?.count ?? 0) + 1)"
        items[list, default: []].append(ReminderItem(id: id, title: title, notes: notes, url: url.flatMap(URL.init(string:)),
                                                     completed: completed, completionDate: completed ? modified : nil,
                                                     due: due, dueHasTime: false, created: modified, modified: modified))
        return id
    }

    func edit(_ list: String, _ id: String, notes: String, modified: Date) {
        guard let i = items[list]?.firstIndex(where: { $0.id == id }) else { return }
        items[list]![i].notes = notes
        items[list]![i].modified = modified
    }
}

struct SomeError: LocalizedError { var errorDescription: String? { "List went away." } }

@MainActor
final class RemindersImportTests: XCTestCase {
    private var dir: URL!
    private var core: RustCore!
    private var src: FakeReminders!

    override func setUp() async throws {
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("lp-reminders-tests-\(UUID().uuidString)", isDirectory: true)
        core = try RustCore.make(dataDirectory: dir, deviceName: "Test Mac", kind: .mac, profile: .desktop,
                                 secrets: InMemorySecretStore(), options: .init(networkAllowed: false, thumbnails: false, testMode: true))
        src = FakeReminders()
    }

    override func tearDown() async throws {
        await core?.shutdown()
        core = nil
        try? FileManager.default.removeItem(at: dir)
    }

    private func model() -> RemindersImportModel {
        RemindersImportModel(core: core, source: src, ledgerURL: dir.appendingPathComponent("reminders-import.json"))
    }

    private func ready(_ m: RemindersImportModel) async {
        m.begin()
        await m.connect()
    }

    private func all() async throws -> [FavoriteSummary] { try await core.favorites(FavoriteQuery(limit: 1000)) }
    private func coll(_ name: String) async throws -> CollectionInfo? { try await core.collections().first { $0.name == name } }
    private func body(_ id: String) async throws -> String? { try await core.favorite(id: id).body }

    func testListsBecomeCollectionsAndRemindersBecomeFavorites() async throws {
        // Case: Groceries (2) and Work (a link and a reminder with notes).
        // Expected: collections "Groceries" and "Work" (Only me), 4 favorites with titles/text, the
        // link-only reminder saved as a link.
        src.list("g", "Groceries"); src.list("w", "Work")
        src.add("g", "Oat milk"); src.add("g", "Apples", notes: "Small sweet ones")
        src.add("w", "Slides", url: "https://example.com/deck"); src.add("w", "Expenses", notes: "Before Friday")
        let m = model()
        await ready(m)
        XCTAssertEqual(m.phase, .choose)
        XCTAssertEqual(m.selectedCount, 4)
        await m.startImport()
        XCTAssertEqual(m.phase, .done)
        XCTAssertEqual(m.summary.created, 4)
        XCTAssertEqual(m.summary.collectionsCreated, 2)
        XCTAssertNil(m.resultCollectionId)
        let groceries = try await coll("Groceries")
        XCTAssertEqual(groceries?.team, false)
        let favs = try await all()
        XCTAssertEqual(Set(favs.map(\.title)), ["Oat milk", "Apples", "Slides", "Expenses"])
        let milk = try XCTUnwrap(favs.first { $0.title == "Oat milk" })
        XCTAssertEqual(milk.collectionId, groceries?.id)
        let milkBody = try await body(milk.id)
        XCTAssertEqual(milkBody, "Oat milk")
        let slides = try XCTUnwrap(favs.first { $0.title == "Slides" })
        XCTAssertEqual(slides.kind, .link)
        let apples = try XCTUnwrap(favs.first { $0.title == "Apples" })
        let applesBody = try await body(apples.id)
        XCTAssertEqual(applesBody, "Small sweet ones")
    }

    func testCompletedRemindersOnlyWhenAsked() async throws {
        // Expected: off → only open ones (count 1); on → count 2 and the completed one says so.
        src.list("g", "Groceries")
        src.add("g", "Bread"); src.add("g", "Eggs", completed: true)
        let m = model()
        await ready(m)
        XCTAssertEqual(m.selectedCount, 1)
        m.includeCompleted = true
        XCTAssertEqual(m.selectedCount, 2)
        m.includeCompleted = false
        await m.startImport()
        let titles = try await all().map(\.title)
        XCTAssertEqual(titles, ["Bread"])

        let m2 = model()
        await ready(m2)
        m2.includeCompleted = true
        await m2.startImport()
        XCTAssertEqual(m2.summary.created, 1)
        XCTAssertEqual(m2.summary.unchanged, 1)
        let v1 = try await all().first { $0.title == "Eggs" }
        let eggs = try XCTUnwrap(v1)
        let eggsBody = try await body(eggs.id) ?? ""
        XCTAssertTrue(eggsBody.hasPrefix("Completed"), eggsBody)
    }

    func testExistingCollectionIsReusedAndEverythingCanGoIntoOne() async throws {
        // Case: a collection "groceries" exists; the list "Groceries " with "Milk" is imported.
        // Expected: no new collection; the result collection is the existing one.
        let existing = try await core.createCollection(name: "groceries", parentId: nil)
        src.list("g", "Groceries ")
        src.add("g", "Milk")
        let m = model()
        await ready(m)
        await m.startImport()
        XCTAssertEqual(m.summary.collectionsCreated, 0)
        XCTAssertEqual(m.resultCollectionId, existing)
        // Case: then list "Work" with "Report", lists as collections off.
        // Expected: no collection "Work"; "Report" is in no collection (Unsorted).
        src.list("w", "Work"); src.add("w", "Report")
        let m2 = model()
        await ready(m2)
        m2.listsAsCollections = false
        await m2.startImport()
        let v2 = try await coll("Work")
        XCTAssertNil(v2)
        let v3 = try await all().first { $0.title == "Report" }
        let report = try XCTUnwrap(v3)
        XCTAssertNil(report.collectionId)
        // Case: then "Laptop charger" into the chosen collection "Kit".
        // Expected: created 1; the result collection is Kit; "Laptop charger" is in Kit.
        let kit = try await core.createCollection(name: "Kit", parentId: nil)
        src.add("w", "Laptop charger")
        let m3 = model()
        await ready(m3)
        m3.listsAsCollections = false
        m3.targetCollectionId = kit
        await m3.startImport()
        XCTAssertEqual(m3.summary.created, 1)
        XCTAssertEqual(m3.resultCollectionId, kit)
        let v4 = try await all().first { $0.title == "Laptop charger" }
        let charger = try XCTUnwrap(v4)
        XCTAssertEqual(charger.collectionId, kit)
    }

    func testImportingAgainSkipsUnchangedUpdatesChangedAndNeverRevivesDeleted() async throws {
        // Case: import 3; edit one in Reminders; delete another's favorite in FaveShare, then edit it too.
        // Expected: second import: unchanged 1, updated 1, deletedHere 1, nothing created, the
        // edited text updated in place; the deleted favorite stays in Recently Deleted only.
        src.list("f", "Family")
        let a = src.add("f", "Dentist", notes: "Tuesday")
        let b = src.add("f", "School trip", notes: "Pay")
        src.add("f", "Gift")
        let m = model()
        await ready(m)
        await m.startImport()
        let before = try await all()
        XCTAssertEqual(before.count, 3)
        let trip = try XCTUnwrap(before.first { $0.title == "School trip" })
        try await core.delete(ids: [trip.id])
        src.edit("f", a, notes: "Tuesday 9:00", modified: Date(timeIntervalSince1970: 1_790_000_900))
        src.edit("f", b, notes: "Pay 20", modified: Date(timeIntervalSince1970: 1_790_000_900))

        let m2 = model()
        await ready(m2)
        await m2.startImport()
        XCTAssertEqual(m2.summary.created, 0)
        XCTAssertEqual(m2.summary.updated, 1)
        XCTAssertEqual(m2.summary.unchanged, 1)
        XCTAssertEqual(m2.summary.deletedHere, 1)
        let after = try await all()
        XCTAssertEqual(after.count, 2)
        let dentist = try XCTUnwrap(after.first { $0.title == "Dentist" })
        XCTAssertEqual(dentist.id, before.first { $0.title == "Dentist" }?.id, "same favorite, updated in place")
        let dentistBody = try await body(dentist.id)
        XCTAssertEqual(dentistBody, "Tuesday 9:00")
        let trash = try await core.trash().map(\.id)
        XCTAssertEqual(trash, [trip.id])
    }

    func testEmptyRemindersAreSkipped() async throws {
        // Case: Groceries with a blank reminder "  " and "Milk"; import twice.
        // Expected: first import: empty 1, created 1; second import: unchanged 2, empty 0.
        src.list("g", "Groceries")
        src.add("g", "  "); src.add("g", "Milk")
        let m = model()
        await ready(m)
        await m.startImport()
        XCTAssertEqual(m.summary.empty, 1)
        XCTAssertEqual(m.summary.created, 1)
        // Importing again: both remembered.
        let m2 = model()
        await ready(m2)
        await m2.startImport()
        XCTAssertEqual(m2.summary.unchanged, 2)
        XCTAssertEqual(m2.summary.empty, 0)
    }

    func testTeamCollectionKeepsSharingNewOnesAreOnlyMe() async throws {
        // Case: an existing Team collection "Family"; lists Family ("Dentist") and Private ("Diary").
        // Expected: "Dentist" is Team; "Diary" is not; the new collection Private is Only me.
        let family = try await core.createCollection(name: "Family", parentId: nil)
        try await core.setCollectionTeam(id: family, team: true)
        src.list("f", "Family"); src.list("p", "Private")
        src.add("f", "Dentist"); src.add("p", "Diary")
        let m = model()
        await ready(m)
        await m.startImport()
        let favs = try await all()
        let dentist = try XCTUnwrap(favs.first { $0.title == "Dentist" })
        let diary = try XCTUnwrap(favs.first { $0.title == "Diary" })
        let dentistTeam = try await core.favorite(id: dentist.id).team
        let diaryTeam = try await core.favorite(id: diary.id).team
        XCTAssertTrue(dentistTeam, "a Team collection shares what is imported into it")
        XCTAssertFalse(diaryTeam)
        let priv = try await coll("Private")
        XCTAssertEqual(priv?.team, false)
    }

    func testStopKeepsWhatCameInAndTheNextImportContinues() async throws {
        // Case: list A with 3 reminders and B with 2; Stop while B is read; then import again.
        // Expected: phase done, created 3, done 3 of 5; the second import creates 2 and leaves 3
        // unchanged: 5 favorites.
        src.list("a", "A"); src.list("b", "B")
        for t in ["1", "2", "3"] { src.add("a", "A\(t)") }
        for t in ["1", "2"] { src.add("b", "B\(t)") }
        let m = model()
        await ready(m)
        src.onRead = { [weak m] id in if id == "b" { m?.cancel() } }
        await m.startImport()
        XCTAssertEqual(m.phase, .done)
        XCTAssertEqual(m.summary.created, 3)
        XCTAssertEqual(m.done, 3)
        XCTAssertEqual(m.total, 5)
        src.onRead = nil
        let m2 = model()
        await ready(m2)
        await m2.startImport()
        XCTAssertEqual(m2.summary.created, 2)
        XCTAssertEqual(m2.summary.unchanged, 3)
        let count = try await all().count
        XCTAssertEqual(count, 5)
    }

    func testOneListFailingDoesNotStopTheOthers() async throws {
        // Case: lists A ("One") and B ("Two"); reading A fails with "List went away.".
        // Expected: phase done; only "Two" is imported; the last error is "List went away.".
        src.list("a", "A"); src.list("b", "B")
        src.add("a", "One"); src.add("b", "Two")
        src.listErrors["a"] = SomeError()
        let m = model()
        await ready(m)
        await m.startImport()
        XCTAssertEqual(m.phase, .done)
        let titles = try await all().map(\.title)
        XCTAssertEqual(titles, ["Two"])
        XCTAssertEqual(m.lastError, "List went away.")
    }

    func testPermissionAnswers() async throws {
        // Case: Reminders access denied, restricted, failed "Nope", then granted but listing fails, then
        // granted and listing works.
        // Expected: phases denied, restricted, failed("Nope"), failed("List went away."), then choose.
        let m = model()
        src.access = .denied
        await ready(m)
        XCTAssertEqual(m.phase, .denied)
        src.access = .restricted
        await m.connect()
        XCTAssertEqual(m.phase, .restricted)
        src.access = .failed("Nope")
        await m.connect()
        XCTAssertEqual(m.phase, .failed("Nope"))
        src.access = .granted
        src.listsError = SomeError()
        await m.connect()
        XCTAssertEqual(m.phase, .failed("List went away."))
        src.listsError = nil
        await m.connect()
        XCTAssertEqual(m.phase, .choose)
    }

    func testNeedsASubscription() async throws {
        // Case: no subscription; begin, connect and import one reminder.
        // Expected: begin returns false, the sheet is not shown, and nothing is imported.
        src.list("a", "A"); src.add("a", "One")
        let m = model()
        m.requirePaid = { false }
        XCTAssertFalse(m.begin())
        XCTAssertFalse(m.isPresented)
        await m.connect()
        await m.startImport()
        let count = try await all().count
        XCTAssertEqual(count, 0)
    }

    func testSelectionSurvivesReloadAndEmptySelectionDoesNothing() async throws {
        // Case: lists A ("One"), B ("Two") and an empty list; untick B and reload the lists; select none
        // and import; then tick only the empty list and import.
        // Expected: all selected at first; after the reload the ticks are [true, false, true]; none
        // gives 0 selected and Import stays at choose; only the empty list still gives 0 and stays at choose.
        src.list("a", "A"); src.list("b", "B"); src.list("e", "Empty")
        src.add("a", "One"); src.add("b", "Two")
        let m = model()
        await ready(m)
        XCTAssertTrue(m.allSelected)
        m.rows[1].selected = false
        await m.loadLists()
        XCTAssertEqual(m.rows.map(\.selected), [true, false, true], "choices kept when the lists reload")
        m.setAll(false)
        XCTAssertEqual(m.selectedCount, 0)
        await m.startImport()
        XCTAssertEqual(m.phase, .choose, "nothing chosen: Import does nothing")
        // Only the empty list chosen: still nothing to do.
        m.rows[2].selected = true
        XCTAssertEqual(m.selectedCount, 0)
        await m.startImport()
        XCTAssertEqual(m.phase, .choose)
    }

    func testTwoAccountsAreShownAndFinishingRefreshes() async throws {
        // Case: a "Groceries" list in iCloud ("Milk") and one On My Mac ("Bread"), with an onFinished
        // handler set.
        // Expected: accounts are shown; the handler runs once; only one collection, "Groceries"; the
        // result collection is Groceries.
        src.list("a", "Groceries"); src.list("b", "Groceries", account: "On My Mac")
        src.add("a", "Milk"); src.add("b", "Bread")
        let m = model()
        var refreshed = 0
        m.onFinished = { refreshed += 1 }
        await ready(m)
        XCTAssertTrue(m.showsAccounts)
        await m.startImport()
        XCTAssertEqual(refreshed, 1)
        let names = try await core.collections().map(\.name)
        XCTAssertEqual(names, ["Groceries"], "same-named lists share one collection")
        let v5 = try await coll("Groceries")?.id
        XCTAssertEqual(m.resultCollectionId, v5)
    }
}
