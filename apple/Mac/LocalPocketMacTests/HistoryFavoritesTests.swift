import XCTest
import AppKit
import LocalPocketKit
@testable import LocalPocketMac

/// History → Favorites: "Save to collection" (one clip or a selection), the star turned off
/// (Only me at once, Team after a confirmation, Undo), the star following Favorites, the paywall.
@MainActor
final class HistoryFavoritesTests: XCTestCase {
    private let school = "c0000000000000000000000000000001"
    private let recipes = "c0000000000000000000000000000002"
    private let photos = "c0000000000000000000000000000003"
    private let birthday = "Happy birthday, Grandpa! We all miss you and can't wait to see you this summer."

    private func make() -> (MockCore, ToastCenter, HistoryModel) {
        let core = MockCore(deviceName: "MacBook", kind: .mac)
        let toasts = ToastCenter()
        return (core, toasts, HistoryModel(core: core, toasts: toasts, status: SyncStatusModel(core: core)))
    }

    private func collection(_ core: MockCore, _ id: String) async throws -> CollectionInfo {
        let all = try await core.collections()
        return try XCTUnwrap(all.first { $0.id == id })
    }

    private func clipNamed(_ h: HistoryModel, _ text: String) throws -> HistoryClip {
        try XCTUnwrap(h.clips.first { $0.text == text })
    }

    /// The live favorite made from text/title `title` (exact match).
    private func favorite(_ core: MockCore, _ title: String) async throws -> FavoriteSummary? {
        try await core.favorites(FavoriteQuery()).first { $0.title == title || $0.subtitle == title }
    }

    private func liveCount(_ core: MockCore) async throws -> Int { try await core.favorites(FavoriteQuery()).count }

    // MARK: Save to collection

    func test_single_clip_saved_to_a_collection() async throws {
        // Case: "Save to collection" › Recipes on the birthday text clip (sample History, 8 favorites before).
        // Expected: success toast exactly "Saved to “Recipes”"; the clip is starred, Only me (Recipes isn't Team);
        // one new favorite (9), in Recipes.
        let (core, toasts, h) = make()
        await h.refresh()
        let text = try clipNamed(h, birthday)
        await h.saveClips(ids: [text.id], to: try await collection(core, recipes))
        XCTAssertEqual(toasts.current?.message, "Saved to “Recipes”")
        XCTAssertEqual(toasts.current?.style, .success)
        let after = try clipNamed(h, birthday)
        XCTAssertTrue(after.favorited)
        XCTAssertFalse(after.favoriteTeam)
        let n = try await liveCount(core)
        XCTAssertEqual(n, 9)
        let inRecipes = try await core.favorites(FavoriteQuery(collectionId: recipes)).map(\.collectionId)
        XCTAssertEqual(inRecipes.count, 3, "Recipes had 2 sample favorites, now 3")
    }

    func test_single_clip_saved_to_unsorted() async throws {
        // Case: "Save to collection" › Unsorted (collection nil) on the code clip "ping 10.0.0.1".
        // Expected: toast "Saved to “Unsorted”" (success); starred; 9 favorites, the new one in no collection.
        let (core, toasts, h) = make()
        await h.refresh()
        let code = try clipNamed(h, "ping 10.0.0.1")
        await h.saveClips(ids: [code.id], to: nil)
        XCTAssertEqual(toasts.current?.message, "Saved to “Unsorted”")
        XCTAssertEqual(toasts.current?.style, .success)
        XCTAssertTrue(try clipNamed(h, "ping 10.0.0.1").favorited)
        let unsorted = try await core.favorites(FavoriteQuery(unsortedOnly: true))
        XCTAssertEqual(unsorted.count, 1)
        let n = try await liveCount(core)
        XCTAssertEqual(n, 9)
    }

    func test_batch_save_every_kind_with_not_downloaded_and_missing() async throws {
        // Case: select link, text, image, video, code (samples), a recorded PDF file, a 300 MB photo from "iPhone 17"
        // not downloaded yet (over the 200 MB a Mac downloads by itself), and the sample whose original is missing (8 clips); Save to collection › School.
        // Expected: warning toast exactly "6 of 8 saved to “School”"; the six saveable clips are starred, the
        // not-downloaded and missing ones are not; 8 + 6 = 14 favorites; School holds 3 + 6 = 9.
        let (core, toasts, h) = make()
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("Report-\(UUID().uuidString).pdf")
        try Data("pdf".utf8).write(to: url)
        defer { try? FileManager.default.removeItem(at: url) }
        _ = try await core.recordClip(NewClip(content: .file(url: url, bookmark: nil, nameOnly: false), sourceApp: "Finder"))
        let remote = core.simulateReceivedClip(kind: .image, text: "Beach.jpg", data: pngData(), from: "iPhone 17",
                                              byteSize: 300 * 1_048_576)
        await h.refresh()
        XCTAssertEqual(h.clips.count, 8)
        let schoolBefore = try await core.favorites(FavoriteQuery(collectionId: school)).count
        await h.saveClips(ids: Set(h.clips.map(\.id)), to: try await collection(core, school))
        XCTAssertEqual(toasts.current?.message, "6 of 8 saved to “School”")
        XCTAssertEqual(toasts.current?.style, .warning)
        let starred = Set(h.clips.filter(\.favorited).map(\.kind))
        XCTAssertEqual(starred, [.link, .text, .image, .video, .code, .file])
        XCTAssertEqual(h.clips.filter(\.favorited).count, 6)
        XCTAssertFalse(try XCTUnwrap(h.clips.first { $0.id == remote }).favorited, "not downloaded: skipped")
        XCTAssertFalse(try XCTUnwrap(h.clips.first(where: \.sourceMissing)).favorited, "missing original: skipped")
        let n = try await liveCount(core)
        XCTAssertEqual(n, 14)
        let schoolAfter = try await core.favorites(FavoriteQuery(collectionId: school)).count
        XCTAssertEqual(schoolAfter, schoolBefore + 6)
    }

    func test_batch_all_saved_and_none_saved_toasts() async throws {
        // Case: (1) link + text to Recipes; (2) only a not-downloaded 300 MB photo from "iPhone 17" (over the
        // 200 MB auto-download limit) to Recipes;
        // (3) only the missing-original file to Recipes.
        // Expected: (1) success "2 saved to “Recipes”"; (2) warning "Download it first: it's still on iPhone 17.";
        // (3) warning with the core's missing-original text; (2) and (3) create nothing.
        let (core, toasts, h) = make()
        let remote = core.simulateReceivedClip(kind: .image, text: "Beach.jpg", data: pngData(), from: "iPhone 17",
                                              byteSize: 300 * 1_048_576)
        await h.refresh()
        let rec = try await collection(core, recipes)
        let link = try XCTUnwrap(h.clips.first { $0.kind == .link })
        let words = try clipNamed(h, birthday)
        await h.saveClips(ids: [link.id, words.id], to: rec)
        XCTAssertEqual(toasts.current?.message, "2 saved to “Recipes”")
        XCTAssertEqual(toasts.current?.style, .success)
        await h.saveClips(ids: [remote], to: rec)
        XCTAssertEqual(toasts.current?.message, "Download it first: it's still on iPhone 17.")
        XCTAssertEqual(toasts.current?.style, .warning)
        let missing = try XCTUnwrap(h.clips.first(where: \.sourceMissing))
        await h.saveClips(ids: [missing.id], to: rec)
        XCTAssertEqual(toasts.current?.message, text(.sourceMissing))
        XCTAssertEqual(toasts.current?.style, .warning)
        let n = try await liveCount(core)
        XCTAssertEqual(n, 10)
    }

    func test_only_me_and_team_collections_set_favorite_team() async throws {
        // Case: Photos made a Team collection; save the image clip to Photos and the code clip to Recipes (Only me).
        // Expected: both starred; the image's favoriteTeam is true, the code's false; toast names the collection.
        let (core, toasts, h) = make()
        try await core.setCollectionTeam(id: photos, team: true)
        await h.refresh()
        let image = try XCTUnwrap(h.clips.first { $0.kind == .image })
        let code = try XCTUnwrap(h.clips.first { $0.kind == .code })
        await h.saveClips(ids: [image.id], to: try await collection(core, photos))
        XCTAssertEqual(toasts.current?.message, "Saved to “Photos”")
        await h.saveClips(ids: [code.id], to: try await collection(core, recipes))
        XCTAssertEqual(toasts.current?.message, "Saved to “Recipes”")
        let i = try XCTUnwrap(h.clips.first { $0.id == image.id }), c = try XCTUnwrap(h.clips.first { $0.id == code.id })
        XCTAssertTrue(i.favorited); XCTAssertTrue(i.favoriteTeam)
        XCTAssertTrue(c.favorited); XCTAssertFalse(c.favoriteTeam)
    }

    func test_already_favorited_clip_moves_into_the_collection() async throws {
        // Case: star the birthday text (Unsorted), then Save to collection › Recipes, then the same again.
        // Expected: still one favorite for it (9 in all), now in Recipes; both toasts "Saved to “Recipes”" (success).
        let (core, toasts, h) = make()
        await h.refresh()
        await h.star(try clipNamed(h, birthday))
        await h.refresh()
        let unsortedBefore = try await core.favorites(FavoriteQuery(unsortedOnly: true)).count
        XCTAssertEqual(unsortedBefore, 1)
        let rec = try await collection(core, recipes)
        await h.saveClips(ids: [try clipNamed(h, birthday).id], to: rec)
        XCTAssertEqual(toasts.current?.message, "Saved to “Recipes”")
        XCTAssertEqual(toasts.current?.style, .success)
        let unsortedAfter = try await core.favorites(FavoriteQuery(unsortedOnly: true)).count
        XCTAssertEqual(unsortedAfter, 0, "moved out of Unsorted")
        await h.saveClips(ids: [try clipNamed(h, birthday).id], to: rec)
        XCTAssertEqual(toasts.current?.message, "Saved to “Recipes”")
        let n = try await liveCount(core)
        XCTAssertEqual(n, 9)
        let inRecipes = try await core.favorites(FavoriteQuery(collectionId: recipes)).count
        XCTAssertEqual(inRecipes, 3)
    }

    // MARK: Star off

    func test_unfavorite_only_me_at_once_and_undo_restores() async throws {
        // Case: star the birthday text, then tap the (now on) star; then Undo on the toast.
        // Expected: no confirmation; the star goes off, 8 favorites, the favorite is in Recently Deleted; toast
        // exactly "Removed from Favorites" with Undo. Undo → star on again, 9 favorites, trash empty of it.
        let (core, toasts, h) = make()
        await h.refresh()
        await h.star(try clipNamed(h, birthday))
        await h.refresh()
        let on = try clipNamed(h, birthday)
        XCTAssertTrue(on.favorited)
        await h.star(on)
        XCTAssertNil(h.pendingUnfavorite)
        XCTAssertFalse(try clipNamed(h, birthday).favorited)
        XCTAssertEqual(toasts.current?.message, "Removed from Favorites")
        XCTAssertEqual(toasts.current?.hasUndo, true)
        var n = try await liveCount(core)
        XCTAssertEqual(n, 8)
        var trash = try await core.trash()
        XCTAssertEqual(trash.count, 1)
        await toasts.performUndo()
        XCTAssertTrue(try clipNamed(h, birthday).favorited)
        n = try await liveCount(core)
        XCTAssertEqual(n, 9)
        trash = try await core.trash()
        XCTAssertEqual(trash.count, 0)
    }

    func test_unfavorite_team_asks_first_cancel_keeps_it() async throws {
        // Case: Photos is Team; the image clip saved there; tap its star; cancel; tap again and confirm.
        // Expected: first tap → pendingUnfavorite is that clip, still starred, still 9 favorites, toast still the
        // save toast; cancel → nothing changes; confirm → star off, toast "Removed from Favorites" with Undo, 8 favorites.
        let (core, toasts, h) = make()
        try await core.setCollectionTeam(id: photos, team: true)
        await h.refresh()
        let image = try XCTUnwrap(h.clips.first { $0.kind == .image })
        await h.saveClips(ids: [image.id], to: try await collection(core, photos))
        let on = try XCTUnwrap(h.clips.first { $0.id == image.id })
        XCTAssertTrue(on.favoriteTeam)
        await h.star(on)
        XCTAssertEqual(h.pendingUnfavorite?.id, image.id)
        XCTAssertTrue(try XCTUnwrap(h.clips.first { $0.id == image.id }).favorited)
        XCTAssertEqual(toasts.current?.message, "Saved to “Photos”")
        h.pendingUnfavorite = nil   // Cancel
        await h.refresh()
        XCTAssertTrue(try XCTUnwrap(h.clips.first { $0.id == image.id }).favorited)
        var n = try await liveCount(core)
        XCTAssertEqual(n, 9)
        await h.star(try XCTUnwrap(h.clips.first { $0.id == image.id }))
        let pending = try XCTUnwrap(h.pendingUnfavorite)
        await h.unfavorite(pending)   // "Remove for everyone"
        XCTAssertNil(h.pendingUnfavorite)
        XCTAssertFalse(try XCTUnwrap(h.clips.first { $0.id == image.id }).favorited)
        XCTAssertEqual(toasts.current?.message, "Removed from Favorites")
        XCTAssertEqual(toasts.current?.hasUndo, true)
        n = try await liveCount(core)
        XCTAssertEqual(n, 8)
    }

    func test_star_follows_delete_and_restore_in_favorites() async throws {
        // Case: started app environment; star the birthday text; delete its favorite in Favorites (core.delete,
        // which emits only libraryChanged); then restore it.
        // Expected: History's star goes off after the delete and on again after the restore, without any
        // History event.
        let core = MockCore(deviceName: "MacBook", kind: .mac)
        let env = startedEnv(core)
        await env.history.refresh()
        await env.history.star(try clipNamed(env.history, birthday))
        await waitUntil("starred") { (try? self.clipNamed(env.history, self.birthday).favorited) == true }
        let found = try await core.favorites(FavoriteQuery(text: "Happy birthday, Grandpa"))
        let fav = try XCTUnwrap(found.first)
        try await core.delete(ids: [fav.id])
        await waitUntil("star off after delete") { (try? self.clipNamed(env.history, self.birthday).favorited) == false }
        try await core.restore(ids: [fav.id])
        await waitUntil("star on after restore") { (try? self.clipNamed(env.history, self.birthday).favorited) == true }
    }

    // MARK: Paywall and rules

    func test_paywall_blocks_saving_but_not_unfavorite() async throws {
        // Case: star the text while paid; then paid features off: Save to collection (link + code), then tap the
        // text's star (on).
        // Expected: nothing saved (9 favorites, link and code unstarred, no new toast from it); unfavorite still
        // works: star off, "Removed from Favorites", 8 favorites.
        let (core, toasts, h) = make()
        await h.refresh()
        await h.star(try clipNamed(h, birthday))
        await h.refresh()
        h.requirePaid = { false }
        toasts.dismiss()
        let link = try XCTUnwrap(h.clips.first { $0.kind == .link }), code = try XCTUnwrap(h.clips.first { $0.kind == .code })
        await h.saveClips(ids: [link.id, code.id], to: try await collection(core, recipes))
        XCTAssertNil(toasts.current)
        await h.refresh()
        XCTAssertFalse(try XCTUnwrap(h.clips.first { $0.id == link.id }).favorited)
        XCTAssertFalse(try XCTUnwrap(h.clips.first { $0.id == code.id }).favorited)
        var n = try await liveCount(core)
        XCTAssertEqual(n, 9)
        await h.star(try clipNamed(h, birthday))
        XCTAssertFalse(try clipNamed(h, birthday).favorited)
        XCTAssertEqual(toasts.current?.message, "Removed from Favorites")
        n = try await liveCount(core)
        XCTAssertEqual(n, 8)
    }

    func test_can_save_to_collection_rules() {
        // Case: a local text, a received photo not downloaded, the same downloaded, a missing original.
        // Expected: true, false, true, true (the missing one is offered; the core reports it as not saved).
        let exp = Date().addingTimeInterval(1800)
        XCTAssertTrue(HistoryModel.canSaveToCollection(clip(kind: .text, text: "hi")))
        XCTAssertFalse(HistoryModel.canSaveToCollection(clip(received: ReceivedFile(requested: false, downloaded: false, expiresAt: exp))))
        XCTAssertTrue(HistoryModel.canSaveToCollection(clip(received: ReceivedFile(requested: true, downloaded: true, expiresAt: exp))))
        XCTAssertTrue(HistoryModel.canSaveToCollection(clip(kind: .file, missing: true)))
    }
}
