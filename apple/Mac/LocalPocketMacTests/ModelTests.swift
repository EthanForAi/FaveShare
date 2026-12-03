import XCTest
import LocalPocketPlatform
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
        // Case: sample library: kind chips, the School collection, then a Chinese search under All.
        // Expected: 8 items with the pinned one first and preselected; kind filters as listed; School has 4; "红烧" finds only 红烧肉（外婆版）.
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

        lib.sidebar = .collection("c0000000000000000000000000000001")   // School
        await lib.reload()
        XCTAssertEqual(lib.items.count, 4)
        XCTAssertEqual(lib.title, "School")
        lib.search = "红烧"
        lib.sidebar = .all
        lib.search = "红烧"
        await lib.reload()
        XCTAssertEqual(lib.items.map(\.title), ["红烧肉（外婆版）"])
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
        let id = await lib.createText(title: "", body: "https://uniforms.example/catalog", collectionId: nil)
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

    func testDeleteAndPurgeStillWorkWhenTheDialogClearedItsBindingFirst() async throws {
        // Case: as in the app, the confirmation dialog clears pendingDelete / pendingPurge before the
        // button's Task runs; the button passes the ids it showed.
        // Expected: Delete still moves the favorite to Recently deleted; Delete permanently still erases it.
        let (core, _, _, lib) = makeEnv()
        await lib.reload()
        let id = lib.items[0].id
        lib.requestDelete(ids: [id])
        let shownDelete = lib.pendingDelete
        lib.pendingDelete = nil
        await lib.confirmDelete(shownDelete)
        let trash = try await core.trash()
        XCTAssertEqual(trash.map(\.id), [id])
        lib.requestPurge(ids: [id])
        let shownPurge = lib.pendingPurge
        lib.pendingPurge = nil
        await lib.confirmPurge(shownPurge)
        let gone = try? await core.favorite(id: id)
        XCTAssertNil(gone)
    }

    func testMoveTagsPinAndPurge() async throws {
        // Case: move a favorite to Tech help, set tags with # and duplicates, pin it, delete and purge it.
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
        // Case: delete the School collection keeping its favorites.
        // Expected: all 8 favorites stay, 4 are now Unsorted, the collection is gone.
        let (core, _, _, lib) = makeEnv()
        await lib.refreshCounts()
        let sales = lib.collections.first { $0.name == "School" }!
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
        // Expected: one favorite made; the second tap turns the star off (History → Favorites: "Removed from Favorites"
        // replaced "Already in Favorites"), leaving 8 live favorites; the missing one shows an error and creates nothing.
        let (core, toasts, h) = make()
        await h.refresh()
        let text = h.clips.first { $0.kind == .text }!
        await h.star(text)
        await h.refresh()
        XCTAssertTrue(h.clips.first { $0.id == text.id }!.favorited)
        let favs = try await core.favorites(FavoriteQuery(text: "Happy birthday, Grandpa"))
        XCTAssertEqual(favs.count, 1)
        await h.star(h.clips.first { $0.id == text.id }!)
        XCTAssertEqual(toasts.current?.message, "Removed from Favorites")
        let missing = h.clips.first(where: \.sourceMissing)!
        await h.star(missing)
        XCTAssertEqual(toasts.current?.style, .error)
        let count = try await core.favorites(FavoriteQuery()).count
        XCTAssertEqual(count, 8, "nothing is created for a missing source (the starred one was removed)")
    }

    func testOnlyNameOnlyClipsNeedAFilePick() async {   // TC44
        // Case: needsFilePick for a video clip, a text clip and a name-only file clip (in either build:
        // Finder copies keep a bookmark in the App Store build too).
        // Expected: only the name-only clip needs a pick; the video and the text are saved directly.
        let (core, _, h) = make()
        await h.refresh()
        let video = h.clips.first { $0.kind == .video }!
        let text = h.clips.first { $0.kind == .text }!
        XCTAssertFalse(h.needsFilePick(video))
        XCTAssertFalse(h.needsFilePick(text))
        let gone = FileManager.default.temporaryDirectory.appendingPathComponent("gone-\(UUID().uuidString).docx")
        _ = try? await core.recordClip(NewClip(content: .file(url: gone, bookmark: nil, nameOnly: true), sourceApp: "Finder"))
        await h.refresh()
        XCTAssertTrue(h.needsFilePick(try! XCTUnwrap(h.clips.first { $0.nameOnly })))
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
        XCTAssertEqual(q.results.map(\.title), ["Uniform price list 2026 Q4.pdf"])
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

    func testPillTellsSubscriptionOffNetworkAndAwayApart() async {
        // Case: a Mac in a group with its iPhone away (core phase .offline, which on a Mac also
        // means "off the network" and "no subscription"), read through a running coordinator:
        // (1) on Wi-Fi and subscribed, (2) subscription ended, (3) subscribed but Wi-Fi gone.
        // Expected: (1) pill "iPhone away", menu "Your iPhone is away" (not "Offline" / "Waiting for
        // Wi-Fi or Ethernet": the Mac is fine); (2) "Sync paused" / "Sync is paused" (no network
        // wording); (3) "Offline" / "Waiting for Wi-Fi or Ethernet". Without a coordinator (tests,
        // previews) .offline keeps meaning off the network.
        let core = MockCore(deviceName: "MacBook", kind: .mac)
        let s = SyncStatusModel(core: core)
        s.apply(status: SyncStatus(phase: .offline, onlinePeers: 0, totalPeers: 1, pendingChanges: 0),
                group: GroupState(hasGroup: true, members: [member("MacBook", .mac, this: true, online: true), member("iPhone", .iphone, this: false, online: false)],
                                  passwordChangeRecommended: false, removedFromGroup: false))
        XCTAssertEqual(s.pill.text, "Offline")
        let net = PillFakeMonitor()
        let sync = SyncCoordinator(core: CoreAdapter(core), monitor: net, advertiser: PillFakeAdvertiser(), browser: PillFakeBrowser())
        sync.start()
        s.sync = sync
        net.set(true)
        XCTAssertEqual(s.pill.text, "iPhone away")
        XCTAssertEqual(s.menuTitle, "Your iPhone is away")
        sync.syncEntitled = false
        XCTAssertEqual(s.pill.text, "Sync paused")
        XCTAssertEqual(s.menuTitle, "Sync is paused")
        sync.syncEntitled = true
        net.set(false)
        XCTAssertEqual(s.pill.text, "Offline")
        XCTAssertEqual(s.menuTitle, "Waiting for Wi-Fi or Ethernet")
        sync.shutdown()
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

    func testRemoveMyDeviceFlow() async {   // TC18
        // Case: a Mac linked with its iPhone removes the iPhone from Devices.
        // Expected: the iPhone leaves the list and there is no password nudge in the app (it asks for none).
        let mac = MockCore(deviceName: "MacBook", kind: .mac)
        let phone = MockCore(deviceName: "iPhone", kind: .iphone)
        MockCore.link(mac, phone)
        let toasts = ToastCenter()
        let d = DevicesModel(core: mac, toasts: toasts)
        await d.refresh()
        XCTAssertEqual(d.others.map(\.name), ["iPhone"])
        d.memberToRemove = d.others.first
        await d.confirmRemove()
        XCTAssertTrue(d.others.isEmpty)
        XCTAssertEqual(toasts.current?.message, "iPhone removed from your sync group")
        withExtendedLifetime(phone) {}
    }
}

/// "Show in Finder" for favorites (detail panel button and right-click menu).
@MainActor
final class FavoriteShowInFinderTests: XCTestCase {
    private func make(kind: DeviceKind = .mac) -> (MockCore, ToastCenter, LibraryModel, () -> [[URL]]) {
        let core = MockCore(deviceName: kind == .mac ? "MacBook" : "iPhone", kind: kind)
        let toasts = ToastCenter()
        let lib = LibraryModel(core: core, toasts: toasts, status: SyncStatusModel(core: core))
        var calls: [[URL]] = []
        lib.revealInFinder = { calls.append($0) }
        return (core, toasts, lib, { calls })
    }

    func testRevealsALocalFileUnderItsOwnName() async throws {
        // Case: one image or file favorite that is on this Mac.
        // Expected: Finder is asked once, for exactly that file; the file exists and keeps the favorite's
        // file name; no warning toast.
        let (core, toasts, lib, calls) = make()
        await lib.reload()
        let item = try XCTUnwrap(lib.items.first { !$0.kind.isTextual && $0.localState == .local })
        await lib.showInFinder(ids: [item.id])
        XCTAssertEqual(calls().count, 1)
        let url = try XCTUnwrap(calls().first?.first)
        XCTAssertEqual(calls().first?.count, 1)
        XCTAssertTrue(FileManager.default.fileExists(atPath: url.path))
        let expected = try await core.fileURL(favoriteId: item.id)
        XCTAssertEqual(url, expected)
        XCTAssertNil(toasts.current)
    }

    func testDoubleClickOpensAFileAndCopiesText() async throws {
        // Case: Favorites list: double-click (primary action) one picture or file on this Mac, then one text
        // favorite, then the file and the text together.
        // Expected: the file opens in its app once (the favorite's own file, which exists) and nothing is
        // copied; the text is copied and nothing opens; two items together are copied, not opened.
        let (core, _, lib, _) = make()
        let pb = privatePasteboard()
        lib.pasteboard = pb
        var opened: [URL] = []
        lib.openFile = { opened.append($0) }
        await lib.reload()
        let file = try XCTUnwrap(lib.items.first { !$0.kind.isTextual && $0.localState == .local })
        let text = try XCTUnwrap(lib.items.first { $0.kind == .text })
        pb.clearContents()
        await lib.primaryAction(ids: [file.id])
        XCTAssertEqual(opened.count, 1)
        let expected = try await core.fileURL(favoriteId: file.id)
        XCTAssertEqual(opened.first, expected)
        XCTAssertTrue(FileManager.default.fileExists(atPath: try XCTUnwrap(opened.first).path))
        XCTAssertNil(pb.string(forType: .string))
        await lib.primaryAction(ids: [text.id])
        XCTAssertEqual(opened.count, 1)
        XCTAssertNotNil(pb.string(forType: .string))
        pb.clearContents()
        await lib.primaryAction(ids: [file.id, text.id])
        XCTAssertEqual(opened.count, 1)
        XCTAssertFalse((pb.pasteboardItems ?? []).isEmpty)
    }

    func testDetailOffersTheButtonOnlyForLocalFiles() async throws {
        // Case: open the detail of a local file, then of a text favorite.
        // Expected: the file's detail has a fileURL (so Open and Show in Finder appear); the text's has none.
        let (_, _, lib, _) = make()
        await lib.reload()
        let file = try XCTUnwrap(lib.items.first { !$0.kind.isTextual && $0.localState == .local })
        let text = try XCTUnwrap(lib.items.first { $0.kind.isTextual })
        lib.selection = [file.id]; await lib.loadDetail()
        XCTAssertNotNil(lib.detail?.fileURL)
        lib.selection = [text.id]; await lib.loadDetail()
        XCTAssertNil(lib.detail?.fileURL)
    }

    func testMixedSelectionRevealsOnlyTheFiles() async throws {
        // Case: right-click a selection of one text favorite and every local file favorite.
        // Expected: one Finder call selecting all the files, in selection order, and none for the text.
        let (_, toasts, lib, calls) = make()
        await lib.reload()
        let files = lib.items.filter { !$0.kind.isTextual && $0.localState == .local }
        let text = try XCTUnwrap(lib.items.first { $0.kind.isTextual })
        XCTAssertGreaterThanOrEqual(files.count, 2, "seed needs two files")
        await lib.showInFinder(ids: [text.id] + files.map(\.id))
        XCTAssertEqual(calls().count, 1)
        XCTAssertEqual(calls().first?.count, files.count)
        XCTAssertNil(toasts.current)
    }

    func testTextOnlyOrMissingFileWarnsAndDoesNotOpenFinder() async throws {
        // Case: (a) only text favorites, (b) an id that no longer exists.
        // Expected: Finder is never asked; the warning "This file isn't on this Mac yet." is shown.
        let (_, toasts, lib, calls) = make()
        await lib.reload()
        let text = try XCTUnwrap(lib.items.first { $0.kind.isTextual })
        await lib.showInFinder(ids: [text.id])
        XCTAssertTrue(calls().isEmpty)
        XCTAssertEqual(toasts.current?.message, "This file isn't on this Mac yet.")
        toasts.dismiss()
        await lib.showInFinder(ids: ["no-such-favorite"])
        XCTAssertTrue(calls().isEmpty)
        XCTAssertEqual(toasts.current?.message, "This file isn't on this Mac yet.")
    }

    func testFileNotDownloadedYetWarns() async throws {
        // Case: a large file that is only a record on this device (localState .remote, as on a phone).
        // Expected: no Finder call and the "isn't on this Mac yet" warning, also while it downloads;
        // once the download finishes, Finder is asked for it.
        let (core, toasts, lib, calls) = make(kind: .iphone)
        await lib.reload()
        let remote = try XCTUnwrap(lib.items.first { $0.localState == .remote }, "seed needs a remote file")
        await lib.showInFinder(ids: [remote.id])
        XCTAssertTrue(calls().isEmpty)
        XCTAssertEqual(toasts.current?.message, "This file isn't on this Mac yet.")
        try await core.setKeepOffline(favoriteId: remote.id, keep: true)
        toasts.dismiss()
        await lib.showInFinder(ids: [remote.id])
        XCTAssertTrue(calls().isEmpty, "still downloading")
        XCTAssertEqual(toasts.current?.message, "This file isn't on this Mac yet.")
        for _ in 0..<50 where (try? await core.favorite(id: remote.id))?.summary.localState != .local {
            try await Task.sleep(for: .milliseconds(100))
        }
        await lib.reload()
        await lib.showInFinder(ids: [remote.id])
        XCTAssertEqual(calls().count, 1)
    }
}

@MainActor
private final class PillFakeMonitor: NetworkPathProviding {
    var isAllowed = false
    private var onChange: (@MainActor (Bool) -> Void)?
    func start(onChange: @escaping @MainActor (Bool) -> Void) { self.onChange = onChange; onChange(isAllowed) }
    func stop() { onChange = nil }
    func set(_ allowed: Bool) { isAllowed = allowed; onChange?(allowed) }
}

private final class PillFakeAdvertiser: ServiceAdvertising {
    func update(_ info: DiscoveryInfo?) {}
}

@MainActor
private final class PillFakeBrowser: ServiceBrowsing {
    var onResults: (([DiscoveredService]) -> Void)?
    var onStateChange: ((BrowserState) -> Void)?
    func start(serviceType: String) {}
    func stop() {}
}
