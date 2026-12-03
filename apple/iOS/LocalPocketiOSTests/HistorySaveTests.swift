import XCTest
import LocalPocketKit
@testable import LocalPocketiOS

/// History → Favorites on the iPhone: star decisions, picker entries, saving and turning the star off.
@MainActor
final class HistorySaveTests: XCTestCase {
    private func clip(_ id: String, favorited: Bool = false, team: Bool = false, missing: Bool = false,
                      received: ReceivedFile? = nil, from: String? = nil) -> HistoryClip {
        HistoryClip(id: id, kind: .image, text: id, sourceApp: nil, copiedAt: Date(), byteSize: nil, storedAs: "", pinned: false,
                    sourceMissing: missing, favorited: favorited, fromDevice: from, receivedFile: received, favoriteTeam: team)
    }
    private let later = Date().addingTimeInterval(1800)

    func test_star_action() {
        // Case: not a favorite; Only me favorite; Team favorite; missing original; missing but favorited.
        // Expected: .save, .unfavorite(false), .unfavorite(true), .sourceMissing, .unfavorite(false).
        XCTAssertEqual(HistorySave.starAction(clip("a")), .save)
        XCTAssertEqual(HistorySave.starAction(clip("a", favorited: true)), .unfavorite(confirm: false))
        XCTAssertEqual(HistorySave.starAction(clip("a", favorited: true, team: true)), .unfavorite(confirm: true))
        XCTAssertEqual(HistorySave.starAction(clip("a", missing: true)), .sourceMissing)
        XCTAssertEqual(HistorySave.starAction(clip("a", favorited: true, missing: true)), .unfavorite(confirm: false))
    }

    func test_can_save_and_from_device_and_order() {
        // Case: local clip, not-downloaded from "Mac", downloaded from "iPad"; selection {c, b, a}.
        // Expected: canSave true/false/true; fromDevice "Mac"; ordered in list order [a, b, c]; nil device without a not-downloaded one.
        let a = clip("a"), b = clip("b", received: ReceivedFile(requested: false, downloaded: false, expiresAt: later), from: "Mac")
        let c = clip("c", received: ReceivedFile(requested: true, downloaded: true, expiresAt: later), from: "iPad")
        XCTAssertTrue(HistorySave.canSaveToCollection(a))
        XCTAssertFalse(HistorySave.canSaveToCollection(b))
        XCTAssertTrue(HistorySave.canSaveToCollection(c))
        XCTAssertEqual(HistorySave.fromDevice(["c", "b", "a"], in: [a, b, c]), "Mac")
        XCTAssertNil(HistorySave.fromDevice(["a", "c"], in: [a, b, c]))
        XCTAssertEqual(HistorySave.ordered(["c", "b", "a"], in: [a, b, c]), ["a", "b", "c"])
    }

    func test_destinations_unsorted_first() {
        // Case: collections Recipes (Only me), Family (Team).
        // Expected: [Unsorted(nil), Recipes, Family(team)].
        let d = HistorySave.destinations([CollectionInfo(id: "r", name: "Recipes", parentId: nil, colorIndex: 0, count: 0),
                                          CollectionInfo(id: "f", name: "Family", parentId: nil, colorIndex: 1, count: 0, team: true)])
        XCTAssertEqual(d, [.init(id: nil, name: "Unsorted", team: false), .init(id: "r", name: "Recipes", team: false),
                           .init(id: "f", name: "Family", team: true)])
    }

    func test_save_unfavorite_undo_and_paywall() async throws {
        // Case: the iPhone mock's History clip saved to Recipes; then star off; Undo; then unpaid save.
        // Expected: toast "Saved to “Recipes”" and starred; "Removed from Favorites" with "Undo" and unstarred;
        // Undo → starred again; unpaid → paywall shown, returns false, nothing changes.
        let core = MockCore(deviceName: "iPhone", kind: .iphone)
        let model = AppTest.model(core)
        let clips = try await core.history(search: "")
        let c = try XCTUnwrap(clips.first)
        let rec = HistorySave.Destination(id: "c0000000000000000000000000000002", name: "Recipes", team: false)
        let ok = await model.saveClips([c.id], to: rec, clips: clips)
        XCTAssertTrue(ok)
        XCTAssertEqual(model.toast?.message, "Saved to “Recipes”")
        var now = try await core.history(search: "")
        XCTAssertTrue(now[0].favorited)
        await model.unfavoriteClip(now[0])
        XCTAssertEqual(model.toast?.message, "Removed from Favorites")
        XCTAssertEqual(model.toast?.actionTitle, "Undo")
        now = try await core.history(search: "")
        XCTAssertFalse(now[0].favorited)
        model.toast?.action?()
        await AppTest.eventually("restored") { try await core.history(search: "")[0].favorited }
        let unpaid = AppTest.model(core, launch: AppTest.launch { $0.subscription = "inactive" })
        let paid = await unpaid.saveClips([c.id], to: .init(id: nil, name: "Unsorted", team: false), clips: clips)
        XCTAssertFalse(paid)
        XCTAssertTrue(unpaid.showPaywall)
    }
}
