import XCTest
import LocalPocketKit
@testable import LocalPocketMac

@MainActor
private func makeEnv() -> (MockCore, ToastCenter, SyncStatusModel, LibraryModel) {
    let core = MockCore(deviceName: "MacBook", kind: .mac)
    core.syncDelay = .milliseconds(20)
    let toasts = ToastCenter()
    let status = SyncStatusModel(core: core)
    return (core, toasts, status, LibraryModel(core: core, toasts: toasts, status: status))
}

@MainActor
final class ToastCenterTests: XCTestCase {
    func testShowReplaceAndDismiss() async throws {
        // Case: show "One", then "Two", then wait past the 80 ms duration.
        // Expected: the newer toast replaces the older one, and none is left afterwards.
        let t = ToastCenter()
        t.duration = .milliseconds(80)
        t.show("One")
        XCTAssertEqual(t.current?.message, "One")
        t.show("Two")
        XCTAssertEqual(t.current?.message, "Two")
        try await Task.sleep(for: .milliseconds(250))
        XCTAssertNil(t.current)
    }

    func testUndoRunsOnceAndHides() async {
        // Case: a toast with Undo; Undo pressed twice.
        // Expected: the undo action runs once and the toast is gone.
        let t = ToastCenter()
        var runs = 0
        t.show("Deleted", undo: { runs += 1 })
        XCTAssertTrue(t.current?.hasUndo ?? false)
        await t.performUndo()
        await t.performUndo()
        XCTAssertEqual(runs, 1)
        XCTAssertNil(t.current)
    }

    func testNewToastDropsOldUndo() async {
        // Case: a toast with Undo replaced by a plain one, then Undo.
        // Expected: the old undo action never runs.
        let t = ToastCenter()
        var runs = 0
        t.show("Deleted", undo: { runs += 1 })
        t.show("Copied")
        await t.performUndo()
        XCTAssertEqual(runs, 0)
    }
}

@MainActor
final class LibraryModelTests: XCTestCase {
    func testFiltersCollectionsAndSearch() async {
        // Case: sample library: kind chips, the Sales kit collection, then a Chinese search under All.
        // Expected: 8 items with the pinned one first and preselected; kind filters as listed; Sales kit has 4; "课程" finds only 课程介绍（家长版）.
        let (_, _, _, lib) = makeEnv()
        await lib.reload()
        XCTAssertEqual(lib.items.count, 8)
        XCTAssertTrue(lib.items.first?.pinned ?? false)
        XCTAssertEqual(lib.selection.count, 1, "first item is preselected like the prototype")
        lib.kindFilter = .images
        await lib.reload()
        XCTAssertEqual(lib.items.map(\.kind), [.image])
        lib.kindFilter = .files
        await lib.reload()
        XCTAssertEqual(Set(lib.items.map(\.kind)), [.file, .video])
        lib.kindFilter = .text
        await lib.reload()
        XCTAssertTrue(lib.items.allSatisfy { $0.kind == .text || $0.kind == .code })

        lib.sidebar = .collection("c0000000000000000000000000000001")   // Sales kit
        await lib.reload()
        XCTAssertEqual(lib.items.count, 4)
        XCTAssertEqual(lib.title, "Sales kit")
        lib.search = "课程"
        lib.sidebar = .all
        lib.search = "课程"
        await lib.reload()
        XCTAssertEqual(lib.items.map(\.title), ["课程介绍（家长版）"])
    }

    func testUnsortedIsFilteredLocally() async {
        // Case: a note saved with no collection, then the Unsorted sidebar item.
        // Expected: Unsorted lists only that note; counts: unsorted 1, all 9.
        let (_, _, _, lib) = makeEnv()
        let id = await lib.createText(title: "Loose note", body: "Not in any collection", collectionId: nil)
        lib.sidebar = .unsorted
        await lib.reload()
        XCTAssertEqual(lib.items.map(\.id), [id!])
        XCTAssertEqual(lib.unsortedCount, 1)
        XCTAssertEqual(lib.allCount, 9)
    }

    func testCreateTextDetectsKindAndSelects() async {
        // Case: save a URL as a new favorite, then a blank body.
        // Expected: the URL becomes a link, selected, toast "Saved to Favorites"; the blank body is refused with an error toast.
        let (_, toasts, _, lib) = makeEnv()
        let id = await lib.createText(title: "", body: "https://northwind.example/catalog", collectionId: nil)
        XCTAssertNotNil(id)
        XCTAssertEqual(lib.selection, [id!])
        XCTAssertEqual(lib.items.first { $0.id == id }?.kind, .link)
        XCTAssertEqual(toasts.current?.message, "Saved to Favorites")
        let none = await lib.createText(title: "x", body: "   ", collectionId: nil)
        XCTAssertNil(none)
        XCTAssertEqual(toasts.current?.style, .error)
    }

    func testDeleteConfirmThenUndoRestores() async throws {   // TC37 wording + undo
        // Case: delete the first favorite with confirmation, then Undo in the toast.
        // Expected: it goes to Recently deleted, the toast has Undo, Undo restores it and selects it.
        let (core, toasts, _, lib) = makeEnv()
        await lib.reload()
        let id = lib.items[0].id
        lib.requestDelete(ids: [id])
        XCTAssertEqual(lib.pendingDelete, [id])
        XCTAssertTrue(lib.pendingDeleteTitle.hasPrefix("Delete “"))
        await lib.confirmDelete()
        XCTAssertNil(lib.pendingDelete)
        let trash = try await core.trash()
        XCTAssertEqual(trash.map(\.id), [id])
        XCTAssertTrue(toasts.current?.hasUndo ?? false)
        await toasts.performUndo()
        let after = try await core.trash()
        XCTAssertTrue(after.isEmpty)
        XCTAssertEqual(lib.selection, [id])
    }

    func testMoveTagsPinAndPurge() async throws {
        // Case: move a favorite to Snippets, set tags with # and duplicates, pin it, delete and purge it.
        // Expected: collection changed, tags [demo, promo], pinned; after purge it no longer exists.
        let (core, _, _, lib) = makeEnv()
        await lib.reload()
        let id = lib.items.first { !$0.pinned }!.id
        await lib.move(ids: [id], to: "c0000000000000000000000000000004")
        await lib.setTags(id: id, tags: ["#demo", "demo", " promo "])
        await lib.togglePin(id: id)
        let d = try await core.favorite(id: id)
        XCTAssertEqual(d.summary.collectionId, "c0000000000000000000000000000004")
        XCTAssertEqual(d.tags, ["demo", "promo"])
        XCTAssertTrue(d.summary.pinned)
        try await core.delete(ids: [id])
        lib.requestPurge(ids: [id])
        await lib.confirmPurge()
        let gone = try? await core.favorite(id: id)
        XCTAssertNil(gone)
    }

    func testDeleteCollectionMovesToUnsorted() async throws {
        // Case: delete the Sales kit collection keeping its favorites.
        // Expected: all 8 favorites stay, 4 are now Unsorted, the collection is gone.
        let (core, _, _, lib) = makeEnv()
        await lib.refreshCounts()
        let sales = lib.collections.first { $0.name == "Sales kit" }!
        await lib.deleteCollection(sales, deleteContents: false)
        let all = try await core.favorites(FavoriteQuery())
        XCTAssertEqual(all.count, 8)
        XCTAssertEqual(lib.unsortedCount, 4)
        XCTAssertFalse(lib.collections.contains { $0.id == sales.id })
    }

    func testImportShowsAlreadySavedHint() async throws {   // PRD §4.5
        // Case: import a PDF twice, then a file from FaveShare's own drag-out folder.
        // Expected: "Saved to Favorites", then "Already saved in …", then "That's already in your favorites.".
        let (_, toasts, _, lib) = makeEnv()
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("lp-\(UUID().uuidString)/Brochure.pdf")
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("brochure".utf8).write(to: url)
        await lib.importFiles([url])
        XCTAssertEqual(toasts.current?.message, "Saved to Favorites")
        await lib.importFiles([url])
        XCTAssertTrue(toasts.current?.message.contains("Already saved in") ?? false)
        // Files we created for drag-out are never re-imported.
        await lib.importFiles([DragOut.root.appendingPathComponent("x/Brochure.pdf")])
        XCTAssertEqual(toasts.current?.message, "That's already in your favorites.")
    }

    func testPagingLoadsMore() async {
        // Case: 230 notes, first page then load more.
        // Expected: 200 then 230 rows; hasMore true then false.
        let core = MockCore(deviceName: "MacBook", kind: .mac, seed: false)
        for i in 0..<(LibraryModel.pageSize + 30) { _ = try? await core.createText(title: "Note \(i)", body: "Body \(i)", kind: .text, collectionId: nil) }
        let toasts = ToastCenter(), status = SyncStatusModel(core: core)
        let lib = LibraryModel(core: core, toasts: toasts, status: status)
        await lib.reload()
        XCTAssertEqual(lib.items.count, LibraryModel.pageSize)
        XCTAssertTrue(lib.hasMore)
        await lib.loadMore()
        XCTAssertEqual(lib.items.count, LibraryModel.pageSize + 30)
        XCTAssertFalse(lib.hasMore)
    }
}

@MainActor
final class HistoryModelTests: XCTestCase {
    private func make() -> (MockCore, ToastCenter, HistoryModel) {
        let core = MockCore(deviceName: "MacBook", kind: .mac)
        let toasts = ToastCenter()
        return (core, toasts, HistoryModel(core: core, toasts: toasts, status: SyncStatusModel(core: core)))
    }

    func testStarTextAndMissingSource() async throws {   // TC05
        // Case: star a text clip twice, then the clip whose file is missing.
        // Expected: one favorite made, then "Already in Favorites"; the missing one shows an error and creates nothing (9 favorites).
        let (core, toasts, h) = make()
        await h.refresh()
        let text = h.clips.first { $0.kind == .text }!
        await h.star(text)
        await h.refresh()
        XCTAssertTrue(h.clips.first { $0.id == text.id }!.favorited)
        let favs = try await core.favorites(FavoriteQuery(text: "Thanks for reaching out"))
        XCTAssertEqual(favs.count, 1)
        await h.star(h.clips.first { $0.id == text.id }!)
        XCTAssertEqual(toasts.current?.message, "Already in Favorites")
        let missing = h.clips.first(where: \.sourceMissing)!
        await h.star(missing)
        XCTAssertEqual(toasts.current?.style, .error)
        let count = try await core.favorites(FavoriteQuery()).count
        XCTAssertEqual(count, 9, "nothing is created for a missing source")
    }

    func testAppStoreBuildNeedsFilePickForFiles() async {   // TC44
        // Case: needsFilePick for a video and a text clip in the App Store and Direct builds.
        // Expected: only the App Store video needs a pick.
        let (_, _, h) = make()
        await h.refresh()
        let video = h.clips.first { $0.kind == .video }!
        let text = h.clips.first { $0.kind == .text }!
        h.fullFileAccess = false
        XCTAssertTrue(h.needsFilePick(video))
        XCTAssertFalse(h.needsFilePick(text))
        h.fullFileAccess = true
        XCTAssertFalse(h.needsFilePick(video))
    }

    func testClearKeepsPinnedAndFiltersPinnedFirst() async {
        // Case: pin the oldest clip, then Clear History.
        // Expected: the pinned clip is listed first and is the only one left.
        let (_, _, h) = make()
        await h.refresh()
        let last = h.clips.last!
        await h.togglePin(last)
        await h.refresh()
        XCTAssertEqual(h.visibleClips.first?.id, last.id)
        await h.clear()
        await h.refresh()
        XCTAssertEqual(h.clips.map(\.id), [last.id])
    }

    func testRecordMarksFreshAndSubtitle() async {
        // Case: record a text from Messages; subtitle of a Finder video reference.
        // Expected: the new clip is fresh, subtitle "Just now · Messages"; the reference ends "Finder · Reference only · 0 bytes copied".
        let (_, _, h) = make()
        await h.refresh()
        await h.record(NewClip(content: .text("Your order ships tomorrow morning."), sourceApp: "Messages"))
        await h.refresh()
        let new = h.clips.first!
        XCTAssertTrue(h.freshIds.contains(new.id))
        XCTAssertEqual(HistoryModel.subtitle(new), "Just now · Messages")
        let ref = HistoryClip(id: "x", kind: .video, text: "a.mov", sourceApp: "Finder", copiedAt: Date(), byteSize: 1, storedAs: "Reference only · 0 bytes copied",
                              pinned: false, sourceMissing: false, favorited: false)
        XCTAssertTrue(HistoryModel.subtitle(ref).hasSuffix("Finder · Reference only · 0 bytes copied"))
    }
}

@MainActor
final class QuickPanelModelTests: XCTestCase {
    func testKeysMoveWithinBoundsAndPick() async {
        // Case: quick panel keys with no results, then with 8 results, moving past both ends.
        // Expected: none without results; index stays within 0…7; Enter picks the last; Esc closes.
        let q = QuickPanelModel(core: MockCore(deviceName: "MacBook", kind: .mac))
        XCTAssertEqual(q.handle(.down), .none, "no results yet")
        await q.search()
        XCTAssertEqual(q.results.count, QuickPanelModel.maxResults)
        XCTAssertEqual(q.handle(.up), .moved)
        XCTAssertEqual(q.index, 0)
        for _ in 0..<20 { _ = q.handle(.down) }
        XCTAssertEqual(q.index, q.results.count - 1)
        XCTAssertEqual(q.handle(.enter), .pick(q.results.last!))
        XCTAssertEqual(q.handle(.escape), .close)
    }

    func testQueryResetsIndexAndFilters() async {
        // Case: move down, then type "price".
        // Expected: index back to 0 and only the price list is found.
        let q = QuickPanelModel(core: MockCore(deviceName: "MacBook", kind: .mac))
        await q.search()
        _ = q.handle(.down)
        q.query = "price"
        XCTAssertEqual(q.index, 0)
        await q.search()
        XCTAssertEqual(q.results.map(\.title), ["Price list 2026 Q4.pdf"])
    }

    func testKeyMapping() {
        // Case: key codes for arrows, Return, Enter, Esc, ⌃N and a plain letter.
        // Expected: down/up/enter/enter/escape/down and nil for the letter.
        XCTAssertEqual(QuickPanelController.key(keyCode: 125, control: false, characters: nil), .down)
        XCTAssertEqual(QuickPanelController.key(keyCode: 126, control: false, characters: nil), .up)
        XCTAssertEqual(QuickPanelController.key(keyCode: 36, control: false, characters: nil), .enter)
        XCTAssertEqual(QuickPanelController.key(keyCode: 76, control: false, characters: nil), .enter)
        XCTAssertEqual(QuickPanelController.key(keyCode: 53, control: false, characters: nil), .escape)
        XCTAssertEqual(QuickPanelController.key(keyCode: 45, control: true, characters: "n"), .down)
        XCTAssertNil(QuickPanelController.key(keyCode: 0, control: false, characters: "a"))
    }
}

@MainActor
final class SyncStatusAndDevicesTests: XCTestCase {
    private func member(_ name: String, _ kind: DeviceKind, this: Bool, online: Bool) -> DeviceInfo {
        DeviceInfo(id: name, name: name, kind: kind, isThisDevice: this, online: online, status: "", favoriteCount: nil)
    }

    func testPillAndMessages() {
        // Case: an iPhone nearby, then away with 2 changes waiting, then no group.
        // Expected: "iPhone nearby"/"On its way…", "iPhone away"/"…on Wi-Fi."/"2 changes waiting…", "Sync not set up"/"Saved to Favorites".
        let s = SyncStatusModel(core: MockCore(deviceName: "MacBook", kind: .mac))
        let mac = member("MacBook", .mac, this: true, online: true)
        s.apply(status: SyncStatus(phase: .idle, onlinePeers: 1, totalPeers: 1, pendingChanges: 0),
                group: GroupState(hasGroup: true, members: [mac, member("iPhone", .iphone, this: false, online: true)], passwordChangeRecommended: false, removedFromGroup: false))
        XCTAssertEqual(s.pill.text, "iPhone nearby")
        XCTAssertEqual(s.savedMessage, "Saved. On its way to your iPhone.")
        s.apply(status: SyncStatus(phase: .idle, onlinePeers: 0, totalPeers: 1, pendingChanges: 2),
                group: GroupState(hasGroup: true, members: [mac, member("iPhone", .iphone, this: false, online: false)], passwordChangeRecommended: false, removedFromGroup: false))
        XCTAssertEqual(s.pill.text, "iPhone away")
        XCTAssertEqual(s.savedMessage, "Saved. It will reach your iPhone on Wi-Fi.")
        XCTAssertEqual(s.menuTitle, "2 changes waiting for your iPhone")
        s.apply(status: SyncStatus(phase: .noGroup, onlinePeers: 0, totalPeers: 0, pendingChanges: 0),
                group: GroupState(hasGroup: false, members: [], passwordChangeRecommended: false, removedFromGroup: false))
        XCTAssertEqual(s.pill.text, "Sync not set up")
        XCTAssertEqual(s.savedMessage, "Saved to Favorites")
    }

    func testPasswordStrength() {
        // Case: short, repeated, common and good passwords and a suggestion.
        // Expected: tooShort, weak, weak, at least good, strong; the suggestion is not too short.
        XCTAssertEqual(PasswordStrength.evaluate("short"), .tooShort)
        XCTAssertEqual(PasswordStrength.evaluate("aaaaaaaaaaaa"), .weak)
        XCTAssertEqual(PasswordStrength.evaluate("password1234"), .weak)
        XCTAssertGreaterThanOrEqual(PasswordStrength.evaluate("harbor-maple-71"), .good)
        XCTAssertEqual(PasswordStrength.evaluate("Velvet-Otter-63-Lantern!"), .strong)
        XCTAssertGreaterThan(PasswordStrength.evaluate(PasswordStrength.suggestion()), .tooShort)
    }

    func testCreateGroupAndRemoveFlow() async {   // TC18, TC33 nudge
        // Case: a too-short password; remove the linked iPhone; change the password; Show.
        // Expected: error; nudge to change the password; nudge gone after the change; the new password is shown.
        let mac = MockCore(deviceName: "MacBook", kind: .mac)
        let phone = MockCore(deviceName: "iPhone", kind: .iphone)
        MockCore.link(mac, phone)
        let toasts = ToastCenter()
        let d = DevicesModel(core: mac, toasts: toasts)
        await d.refresh()
        XCTAssertEqual(d.others.map(\.name), ["iPhone"])
        let err = await d.createGroup(password: "short")
        XCTAssertNotNil(err)
        d.memberToRemove = d.others.first
        await d.confirmRemove()
        XCTAssertTrue(d.group.passwordChangeRecommended)
        let pwErr = await d.changePassword("sunny-kite-48")
        XCTAssertNil(pwErr)
        XCTAssertFalse(d.group.passwordChangeRecommended)
        await d.toggleReveal()
        XCTAssertEqual(d.revealedPassword, "sunny-kite-48")
        withExtendedLifetime(phone) {}
    }
}

final class UtilityTests: XCTestCase {
    func testDragOutNamesFileAfterOriginal() throws {   // TC23
        // Case: drag-out copy named "Price list: Q4/2026.pdf"; a name with dots and spaces; the same file again.
        // Expected: "Price list- Q4-2026.pdf" with the same bytes in our folder; "hidden"; the same URL back.
        let src = FileManager.default.temporaryDirectory.appendingPathComponent("lp-\(UUID().uuidString)")
        try Data("bytes".utf8).write(to: src)
        defer { try? FileManager.default.removeItem(at: src) }
        let named = try DragOut.namedFile(for: src, filename: "Price list: Q4/2026.pdf")
        XCTAssertEqual(named.lastPathComponent, "Price list- Q4-2026.pdf")
        XCTAssertEqual(try Data(contentsOf: named), Data("bytes".utf8))
        XCTAssertTrue(DragOut.isOurs(named))
        XCTAssertEqual(DragOut.sanitize("  ..hidden  "), "hidden")
        XCTAssertEqual(try DragOut.namedFile(for: named, filename: named.lastPathComponent), named)
    }

    func testHotKeyDisplay() {
        // Case: the default quick panel shortcut.
        // Expected: "⌘⇧V" in prototype order and "⇧⌘V" in macOS order.
        XCTAssertEqual(HotKeyShortcut.quickPanelDefault.prototypeDisplay, "⌘⇧V")
        XCTAssertEqual(HotKeyShortcut.quickPanelDefault.display, "⇧⌘V")
    }
}
