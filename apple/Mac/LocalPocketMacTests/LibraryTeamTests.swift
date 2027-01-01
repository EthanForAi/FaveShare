import XCTest
import AppKit
import LocalPocketKit
@testable import LocalPocketMac

/// Favorites screen logic not covered elsewhere: Team / Only me collections, collection editor and
/// delete wording, where a new favorite lands, Copy and Save Clipboard on a private pasteboard.
@MainActor
final class LibraryTeamTests: XCTestCase {
    private func make() -> (MockCore, ToastCenter, LibraryModel, NSPasteboard) {
        let core = MockCore(deviceName: "Mac", kind: .mac)
        core.syncDelay = .milliseconds(20)
        let toasts = ToastCenter()
        let lib = LibraryModel(core: core, toasts: toasts, status: SyncStatusModel(core: core))
        let pb = privatePasteboard()
        lib.pasteboard = pb
        return (core, toasts, lib, pb)
    }

    private func sales(_ lib: LibraryModel) async -> CollectionInfo {
        await lib.refreshCounts()
        return lib.collections.first { $0.name == "School" }!
    }

    func test_share_with_team_then_confirm_only_me() async {
        // Case: an Only me collection is shared with the team; then the user turns it back to Only me (asks first), confirms.
        // Expected: toast "“School” is shared with your team" and team true; the second toggle only asks (collectionToUnshare
        // set, still team); confirming makes it Only me with "“School” is Only me now".
        let (_, toasts, lib, _) = make()
        var c = await sales(lib)
        XCTAssertFalse(c.team)
        await lib.toggleTeam(c)
        XCTAssertEqual(toasts.current?.message, "“School” is shared with your team")
        c = await sales(lib)
        XCTAssertTrue(c.team)
        await lib.toggleTeam(c)
        XCTAssertEqual(lib.collectionToUnshare?.id, c.id)
        let still = await sales(lib)
        XCTAssertTrue(still.team, "nothing changes before the confirmation")
        await lib.setTeam(c, team: false)
        XCTAssertNil(lib.collectionToUnshare)
        XCTAssertEqual(toasts.current?.message, "“School” is Only me now")
        let after = await sales(lib)
        XCTAssertFalse(after.team)
    }

    func test_sub_collection_made_inside_a_team_collection_is_shared_and_follows() async throws {
        // Case: a sub-collection made under a Team collection; then the parent goes back to Only me.
        // Expected: the sub-collection starts as Team and becomes Only me with its parent.
        let (core, _, lib, _) = make()
        let parent = await sales(lib)
        await lib.setTeam(parent, team: true)
        let child = try await core.createCollection(name: "Brochures", parentId: parent.id)
        await lib.refreshCounts()
        XCTAssertEqual(lib.collections.first { $0.id == child }?.team, true)
        await lib.setTeam(parent, team: false)
        XCTAssertEqual(lib.collections.first { $0.id == child }?.team, false)
    }

    func test_team_toggle_on_deleted_collection_shows_error() async {
        // Case: the collection was deleted on another device before the toggle.
        // Expected: "This item no longer exists." error toast.
        let (_, toasts, lib, _) = make()
        let gone = CollectionInfo(id: "nope", name: "Gone", parentId: nil, colorIndex: 0, count: 0)
        await lib.setTeam(gone, team: true)
        XCTAssertEqual(toasts.current?.message, text(.notFound))
    }

    func test_collection_editor_create_rename_and_blank() async {
        // Case: create "  Flyers  ", rename it to "Posters", then commit a blank name.
        // Expected: created (trimmed) and opened in the sidebar with "Collection “Flyers” created"; renamed; the blank
        // commit changes nothing and closes the editor.
        let (_, toasts, lib, _) = make()
        lib.beginCreateCollection()
        lib.collectionEditor?.name = "  Flyers  "
        await lib.commitCollectionEditor()
        XCTAssertNil(lib.collectionEditor)
        XCTAssertEqual(toasts.current?.message, "Collection “Flyers” created")
        let flyers = lib.collections.first { $0.name == "Flyers" }!
        XCTAssertEqual(lib.sidebar, .collection(flyers.id))
        lib.beginRename(flyers)
        XCTAssertEqual(lib.collectionEditor?.name, "Flyers")
        lib.collectionEditor?.name = "Posters"
        await lib.commitCollectionEditor()
        await lib.refreshCounts()
        XCTAssertEqual(lib.collections.first { $0.id == flyers.id }?.name, "Posters")
        lib.beginRename(lib.collections.first { $0.id == flyers.id }!)
        lib.collectionEditor?.name = "   "
        await lib.commitCollectionEditor()
        XCTAssertNil(lib.collectionEditor)
        await lib.refreshCounts()
        XCTAssertEqual(lib.collections.first { $0.id == flyers.id }?.name, "Posters")
    }

    func test_delete_collection_wording_and_sidebar() async throws {
        // Case: delete an empty collection that is open in the sidebar; delete School (4 favorites) with its contents.
        // Expected: "Collection deleted" and the sidebar goes back to All; then "Collection deleted. Its favorites are in
        // Recently deleted." with 4 favorites in the trash.
        let (core, toasts, lib, _) = make()
        let empty = try await core.createCollection(name: "Empty", parentId: nil)
        await lib.refreshCounts()
        lib.sidebar = .collection(empty)
        await lib.deleteCollection(lib.collections.first { $0.id == empty }!, deleteContents: false)
        XCTAssertEqual(toasts.current?.message, "Collection deleted")
        XCTAssertEqual(lib.sidebar, .all)
        await lib.deleteCollection(await sales(lib), deleteContents: true)
        XCTAssertEqual(toasts.current?.message, "Collection deleted. Its favorites are in Recently deleted.")
        let trash = try await core.trash()
        XCTAssertEqual(trash.count, 4)
    }

    func test_new_favorite_lands_where_the_user_can_see_it() async {
        // Case: create a note while History is shown; from School into Tech help; from Unsorted into Tech help;
        // from School into School.
        // Expected: All, All, All, then School stays; the new note is selected each time.
        let (_, _, lib, _) = make()
        await lib.refreshCounts()
        let salesId = "c0000000000000000000000000000001", snippets = "c0000000000000000000000000000004"
        let rows: [(SidebarItem, String?, SidebarItem)] = [
            (.history, nil, .all),
            (.collection(salesId), snippets, .all),
            (.unsorted, snippets, .all),
            (.collection(salesId), salesId, .collection(salesId)),
        ]
        for (from, into, expected) in rows {
            lib.sidebar = from
            let id = await lib.createText(title: "", body: "note \(UUID().uuidString)", collectionId: into)
            XCTAssertEqual(lib.sidebar, expected, "from \(from)")
            XCTAssertEqual(lib.selection, [id!], "from \(from)")
        }
    }

    func test_body_and_title_edits() async throws {
        // Case: save a blank body; rename to "  " and to the same title; set a new title and notes.
        // Expected: "Write something first." warning and no change; blank/same rename ignored; the new title and notes saved.
        let (core, toasts, lib, _) = make()
        await lib.reload()
        let id = lib.items.first { $0.kind == .text && !$0.pinned }!.id
        lib.selection = [id]
        await lib.loadDetail()
        let start = lib.detail!
        let title = start.summary.title
        await lib.updateBody(id: id, body: " \n ")
        XCTAssertEqual(toasts.current?.message, "Write something first.")
        await lib.rename(from: start, title: "  ")
        await lib.rename(from: start, title: title)
        var d = try await core.favorite(id: id)
        XCTAssertEqual(d.summary.title, title)
        await lib.rename(from: start, title: " New title ")
        await lib.updateNotes(id: id, notes: "call back Monday")
        d = try await core.favorite(id: id)
        XCTAssertEqual(d.summary.title, "New title")
        XCTAssertEqual(d.notes, "call back Monday")
    }

    func test_copy_favorites_to_the_pasteboard() async throws {
        // Case: copy one text favorite; copy it with a link; copy a file whose bytes are not on this Mac (unknown id only).
        // Expected: "Copied “…”. Paste it anywhere." with the text; "Copied 2 items." with one pasteboard item holding
        // both texts one per line in list order (the pinned "School pickup" first, then the link; ClipCopyPlan);
        // nothing copyable → "This file isn't on this Mac yet." and false.
        let (_, toasts, lib, pb) = make()
        await lib.reload()
        let text = lib.items.first { $0.title == "School pickup" }!
        let link = lib.items.first { $0.kind == .link }!
        let one = await lib.copy(ids: [text.id])
        XCTAssertTrue(one)
        XCTAssertEqual(toasts.current?.message, "Copied “School pickup”. Paste it anywhere.")
        XCTAssertTrue(pb.string(forType: .string)?.hasPrefix("Pickup is at 3:15") ?? false)
        let two = await lib.copy(ids: [text.id, link.id])
        XCTAssertTrue(two)
        XCTAssertEqual(toasts.current?.message, "Copied 2 items.")
        XCTAssertEqual(pb.pasteboardItems?.count, 1)
        XCTAssertEqual(pb.string(forType: .string),
                       "Pickup is at 3:15 at the north gate. Grandma has the pickup card on Tuesdays and Thursdays, and Leo has swimming on Fridays.\nhttps://uniforms.example/pricing")
        let none = await lib.copy(ids: ["missing"])
        XCTAssertFalse(none)
        XCTAssertEqual(toasts.current?.message, "This file isn't on this Mac yet.")
    }

    func test_save_clipboard_text_image_and_empty() async throws {
        // Case: Save Clipboard with an empty pasteboard, with a link, and with a PNG.
        // Expected: "The clipboard is empty."; a new link favorite; a new image favorite named "Pasted image <stamp>.png".
        let (core, toasts, lib, pb) = make()
        pb.clearContents()
        await lib.saveClipboard()
        XCTAssertEqual(toasts.current?.message, "The clipboard is empty.")
        pb.clearContents(); pb.setString("https://uniforms.example/new", forType: .string)
        await lib.saveClipboard()
        let links = try await core.favorites(FavoriteQuery(text: "uniforms.example/new"))
        XCTAssertEqual(links.map(\.kind), [.link])
        pb.clearContents(); pb.setData(pngData(8, 6), forType: .png)
        await lib.saveClipboard()
        let images = try await core.favorites(FavoriteQuery(text: "Pasted image"))
        XCTAssertEqual(images.count, 1)
        XCTAssertTrue(images[0].title.hasSuffix(".png"), images[0].title)
    }

    func test_import_folder_is_refused() async throws {
        // Case: a folder dropped on the list.
        // Expected: warning "Folders can't be saved yet. Drop the files inside it."; nothing saved.
        let (core, toasts, lib, _) = make()
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("lp-folder-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        await lib.importFiles([dir])
        XCTAssertEqual(toasts.current?.message, "Folders can't be saved yet. Drop the files inside it.")
        let n = try await core.favorites(FavoriteQuery()).count
        XCTAssertEqual(n, 8)
    }
}
