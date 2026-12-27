import XCTest
import LocalPocketKit
@testable import LocalPocketiOS

/// "Move to" on the iPhone: what the menu lists, and what moving a favorite does.
@MainActor
final class MoveToTests: XCTestCase {
    /// The sample library: School, Recipes, Photos, Tech help; "School pickup" (f…1) is in School.
    private let school = "c0000000000000000000000000000001", recipes = "c0000000000000000000000000000002"
    private let pickup = String(format: "f%031d", 1), pie = String(format: "f%031d", 5)

    private func dest(_ id: String?, _ name: String) -> HistorySave.Destination { .init(id: id, name: name, team: false) }
    private func ids(_ core: MockCore, in collection: String?) async throws -> Set<String> {
        Set(try await core.favorites(FavoriteQuery(text: "", collectionId: collection, kind: .all, unsortedOnly: collection == nil)).map(\.id))
    }

    func test_entries_mark_the_current_collection() {
        // Case: collections Recipes (Only me) and Family (Team); a favorite in Recipes, then an unsorted one.
        // Expected: Unsorted, Recipes, Family in that order; only the one it is in is marked current.
        let cs = [CollectionInfo(id: "r", name: "Recipes", parentId: nil, colorIndex: 0, count: 0),
                  CollectionInfo(id: "f", name: "Family", parentId: nil, colorIndex: 1, count: 0, team: true)]
        let inRecipes = MoveTo.entries(cs, current: "r")
        XCTAssertEqual(inRecipes.map(\.destination.name), ["Unsorted", "Recipes", "Family"])
        XCTAssertEqual(inRecipes.map(\.current), [false, true, false])
        XCTAssertEqual(inRecipes.map(\.destination.team), [false, false, true])
        XCTAssertEqual(MoveTo.entries(cs, current: nil).map(\.current), [true, false, false])
    }

    func test_entries_with_nowhere_to_go() {
        // Case: no collections, an unsorted favorite; one collection, a favorite in it.
        // Expected: nothing (the row menu leaves "Move to" out); Unsorted can still be picked.
        XCTAssertEqual(MoveTo.entries([], current: nil), [])
        let one = [CollectionInfo(id: "r", name: "Recipes", parentId: nil, colorIndex: 0, count: 0)]
        XCTAssertEqual(MoveTo.entries(one, current: "r").filter { !$0.current }.map(\.destination.name), ["Unsorted"])
    }

    func test_move_to_another_collection_then_unsorted() async throws {
        // Case: "School pickup" (pinned, tagged) moved School → Recipes, then → Unsorted.
        // Expected: it leaves the old place and is in the new one only; toasts name the place; pin, tags and text stay.
        let core = MockCore(deviceName: "iPhone", kind: .iphone)
        let model = AppTest.model(core)
        let before = try await core.favorite(id: pickup)
        await model.moveFavorite(pickup, to: dest(recipes, "Recipes"))
        XCTAssertEqual(model.toast?.message, "Moved to “Recipes”")
        var old = try await ids(core, in: school), new = try await ids(core, in: recipes)
        XCTAssertFalse(old.contains(pickup)); XCTAssertTrue(new.contains(pickup))
        await model.moveFavorite(pickup, to: dest(nil, "Unsorted"))
        XCTAssertEqual(model.toast?.message, "Moved to “Unsorted”")
        old = try await ids(core, in: recipes); new = try await ids(core, in: nil)
        XCTAssertFalse(old.contains(pickup)); XCTAssertTrue(new.contains(pickup))
        let after = try await core.favorite(id: pickup)
        XCTAssertNil(after.summary.collectionId)
        XCTAssertEqual(after.summary.pinned, before.summary.pinned)
        XCTAssertEqual(after.tags, before.tags)
        XCTAssertEqual(after.body, before.body)
    }

    func test_move_in_and_out_of_a_team_collection() async throws {
        // Case: Recipes shared with the team; "School pickup" moved into it, then back to School (Only me).
        // Expected: shared with the team while it is in Recipes, Only me again after.
        let core = MockCore(deviceName: "iPhone", kind: .iphone)
        let model = AppTest.model(core)
        try await core.setCollectionTeam(id: recipes, team: true)
        await model.moveFavorite(pickup, to: dest(recipes, "Recipes"))
        let shared = try await core.favorite(id: pickup)
        XCTAssertTrue(shared.team)
        await model.moveFavorite(pickup, to: dest(school, "School"))
        let mine = try await core.favorite(id: pickup)
        XCTAssertFalse(mine.team)
    }

    func test_move_to_a_collection_deleted_meanwhile() async throws {
        // Case: the menu is open while Recipes is deleted on another device; then Recipes is picked.
        // Expected: an error toast (never "Moved to"), and the favorite stays in School.
        let core = MockCore(deviceName: "iPhone", kind: .iphone)
        let model = AppTest.model(core)
        try await core.deleteCollection(id: recipes, deleteContents: false)
        await model.moveFavorite(pickup, to: dest(recipes, "Recipes"))
        let toast = try XCTUnwrap(model.toast)
        XCTAssertFalse(toast.message.hasPrefix("Moved to"), toast.message)
        let s = try await core.favorite(id: pickup).summary
        XCTAssertEqual(s.collectionId, school)
    }

    func test_move_is_not_paywalled() async throws {
        // Case: subscription inactive; a favorite moved.
        // Expected: it moves, no paywall (like pin and delete).
        let core = MockCore(deviceName: "iPhone", kind: .iphone)
        let model = AppTest.model(core, launch: AppTest.launch { $0.subscription = "inactive" })
        await model.moveFavorite(pie, to: dest(school, "School"))
        XCTAssertFalse(model.showPaywall)
        let s = try await core.favorite(id: pie).summary
        XCTAssertEqual(s.collectionId, school)
    }

    func test_strings_are_translated() throws {
        // Case: the menu title and toast in Simplified Chinese.
        // Expected: 移到 and 已移到“%@”.
        let zh = try XCTUnwrap(Bundle.main.path(forResource: "zh-Hans", ofType: "lproj").flatMap(Bundle.init(path:)))
        XCTAssertEqual(zh.localizedString(forKey: "Move to", value: nil, table: nil), "移到")
        XCTAssertEqual(zh.localizedString(forKey: "Moved to “%@”", value: nil, table: nil), "已移到“%@”")
    }
}
