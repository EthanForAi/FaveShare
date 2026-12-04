import XCTest
import AppKit
import LocalPocketKit
@testable import LocalPocketMac

/// ⌘C / Edit › Copy / Copy on a selection of several items (`ClipCopyPlan`), in History and in
/// Favorites: texts joined in list order, files as one pasteboard item each, one picture with its
/// image data, mixed → files only, not-downloaded and missing ones skipped, FaveShare's own write
/// (never recorded again), the clipboard batch for files from my other devices, and a phone copy
/// older than the user's copy never replacing it.
@MainActor
final class SelectionCopyMacTests: XCTestCase {
    private var core: MockCore!
    private var toasts: ToastCenter!
    private var h: HistoryModel!
    private var pb: NSPasteboard { h.pasteboard }

    override func setUp() async throws {
        core = MockCore(deviceName: "Studio Mac", kind: .mac, seed: false)
        toasts = ToastCenter()
        h = HistoryModel(core: core, toasts: toasts, status: SyncStatusModel(core: core))
        h.pasteboard = privatePasteboard()
    }

    override func tearDown() async throws {
        pb.releaseGlobally()
    }

    private func record(_ c: NewClip.Content) async throws -> String {
        let id = try await core.recordClip(NewClip(content: c, sourceApp: "Notes"))
        return try XCTUnwrap(id)
    }

    private func fileURLs() -> [URL] {
        (pb.pasteboardItems ?? []).compactMap { $0.string(forType: .fileURL).flatMap(URL.init(string:)) }
    }

    private func ownWrite() -> Bool {
        (pb.pasteboardItems ?? []).allSatisfy { $0.types.contains(ClipboardReader.ownWriteType) } && PasteboardWriter.holdsOwnWrite(pb)
    }

    /// A received file from "iPhone 17", small enough to download by itself (downloaded = true).
    private func received(_ kind: FavoriteKind, _ name: String, _ data: Data) async -> String {
        let id = core.simulateReceivedClip(kind: kind, text: name, data: data, from: "iPhone 17")
        _ = await waitUntil("downloaded \(name)") {
            (try await self.core.history(search: "")).first { $0.id == id }?.receivedFile?.downloaded == true
        }
        return id
    }

    // MARK: Text

    func test_several_texts_are_joined_one_per_line_in_list_order() async throws {
        // Case: History (newest first): link "https://a.example/x", code "git pull", text "milk and eggs";
        // all three selected; ⌘C (copy(ids:)).
        // Expected: one pasteboard item whose string is exactly "https://a.example/x\ngit pull\nmilk and eggs"
        // (list order, not set order), no .URL (several items), own-write marked; success toast "Copied 3 items.".
        let t = try await record(.text("milk and eggs"))
        let c = try await record(.code("git pull"))
        let l = try await record(.link("https://a.example/x"))
        await h.refresh()
        XCTAssertEqual(h.visibleClips.map(\.id), [l, c, t])
        await h.copy(ids: [t, l, c])
        XCTAssertEqual(pb.pasteboardItems?.count, 1)
        XCTAssertEqual(pb.string(forType: .string), "https://a.example/x\ngit pull\nmilk and eggs")
        XCTAssertNil(pb.string(forType: .URL))
        XCTAssertTrue(ownWrite())
        XCTAssertEqual(toasts.current?.message, "Copied 3 items.")
        XCTAssertEqual(toasts.current?.style, .success)
    }

    func test_one_text_one_link_one_code_use_the_single_copy() async throws {
        // Case: one item selected at a time: text, then link, then code; ⌘C each time.
        // Expected: text → "milk" only (no .URL), toast "Copied. Paste it anywhere."; link → .string and .URL both
        // "https://a.example/x"; code → "git pull" as plain text, no .URL; each marked as own write.
        let t = try await record(.text("milk"))
        let l = try await record(.link("https://a.example/x"))
        let c = try await record(.code("git pull"))
        await h.refresh()
        await h.copy(ids: [t])
        XCTAssertEqual(pb.string(forType: .string), "milk")
        XCTAssertNil(pb.string(forType: .URL))
        XCTAssertEqual(toasts.current?.message, "Copied. Paste it anywhere.")
        XCTAssertTrue(ownWrite())
        await h.copy(ids: [l])
        XCTAssertEqual(pb.string(forType: .string), "https://a.example/x")
        XCTAssertEqual(pb.string(forType: .URL), "https://a.example/x")
        XCTAssertTrue(ownWrite())
        await h.copy(ids: [c])
        XCTAssertEqual(pb.string(forType: .string), "git pull")
        XCTAssertNil(pb.string(forType: .URL))
        XCTAssertTrue(ownWrite())
    }

    func test_no_selection_copies_nothing() async throws {
        // Case: History has a clip; the selection is empty (or holds an id no longer shown); ⌘C.
        // Expected: the pasteboard is untouched (same change count, still "before"); no toast.
        _ = try await record(.text("milk"))
        await h.refresh()
        pb.clearContents()
        pb.setString("before", forType: .string)
        let count = pb.changeCount
        await h.copy(ids: [])
        await h.copy(ids: ["gone"])
        XCTAssertEqual(pb.changeCount, count)
        XCTAssertEqual(pb.string(forType: .string), "before")
        XCTAssertNil(toasts.current)
    }

    // MARK: Files

    func test_one_received_image_goes_as_image_data_and_file() async throws {
        // Case: one picture "Beach.png" copied on "iPhone 17" (downloaded); ⌘C.
        // Expected: one pasteboard item with the file URL named "Beach.png" and PNG data equal to the sent bytes;
        // the core made a batch of 1 and heard the write's change count; toast "Copied “Beach.png”. Paste it anywhere.".
        let png = pngData(3, 3)
        let id = await received(.image, "Beach.png", png)
        await h.refresh()
        await h.copy(ids: [id])
        XCTAssertEqual(pb.pasteboardItems?.count, 1)
        XCTAssertEqual(fileURLs().map(\.lastPathComponent), ["Beach.png"])
        XCTAssertEqual(pb.pasteboardItems?.first?.data(forType: .png), png)
        XCTAssertEqual(core.clipboardLog, ["batch 1", "written \(pb.changeCount)"])
        XCTAssertEqual(toasts.current?.message, "Copied “Beach.png”. Paste it anywhere.")
        XCTAssertTrue(ownWrite())
    }

    func test_several_files_are_one_item_each_in_list_order_without_image_data() async throws {
        // Case: own file "Lease.pdf" (Finder), then received "Kids.png" and "Budget.xlsx" from "iPhone 17";
        // all three selected; ⌘C.
        // Expected: 3 pasteboard items in list order (newest first: Budget.xlsx, Kids.png, Lease.pdf), each a file URL,
        // no PNG/TIFF data (several files); the received two are one batch ("batch 2") whose change count the core
        // heard; own-write marked; success toast "Copied 3 items.".
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("lp-copy-\(UUID().uuidString)/Lease.pdf")
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("%PDF".utf8).write(to: url)
        let lease = try await record(.file(url: url, bookmark: nil, nameOnly: false))
        try await Task.sleep(for: .milliseconds(5))
        let kids = await received(.image, "Kids.png", pngData())
        try await Task.sleep(for: .milliseconds(5))
        let budget = await received(.file, "Budget.xlsx", Data("xlsx".utf8))
        await h.refresh()
        XCTAssertEqual(h.visibleClips.map(\.id), [budget, kids, lease])
        await h.copy(ids: [lease, kids, budget])
        XCTAssertEqual(pb.pasteboardItems?.count, 3)
        XCTAssertEqual(fileURLs().map(\.lastPathComponent), ["Budget.xlsx", "Kids.png", "Lease.pdf"])
        for item in pb.pasteboardItems ?? [] {
            XCTAssertNil(item.data(forType: .png))
            XCTAssertNil(item.data(forType: .tiff))
        }
        XCTAssertEqual(core.clipboardLog, ["batch 2", "written \(pb.changeCount)"])
        XCTAssertTrue(ownWrite())
        XCTAssertTrue(PasteboardWriter.holdsOwnBatchWrite(pb))
        XCTAssertEqual(toasts.current?.message, "Copied 3 items.")
        XCTAssertEqual(toasts.current?.style, .success)
    }

    func test_mixed_text_and_files_copies_the_files_only() async throws {
        // Case: text "Dinner at 7", received "Menu.pdf" and link "https://a.example/m" selected; ⌘C.
        // Expected: one pasteboard item, the file "Menu.pdf"; no .string text; warning toast
        // "Copied the files. Text isn't copied with them: copy it on its own.".
        _ = try await record(.text("Dinner at 7"))
        try await Task.sleep(for: .milliseconds(5))
        _ = await received(.file, "Menu.pdf", Data("%PDF".utf8))
        try await Task.sleep(for: .milliseconds(5))
        _ = try await record(.link("https://a.example/m"))
        await h.refresh()
        await h.copy(ids: Set(h.clips.map(\.id)))
        XCTAssertEqual(fileURLs().map(\.lastPathComponent), ["Menu.pdf"])
        XCTAssertEqual(pb.pasteboardItems?.count, 1)
        XCTAssertNil(pb.string(forType: .string))
        XCTAssertEqual(toasts.current?.message, "Copied the files. Text isn't copied with them: copy it on its own.")
        XCTAssertEqual(toasts.current?.style, .warning)
    }

    func test_not_downloaded_and_name_only_are_skipped() async throws {
        // Case: a 300 MB photo from "iPhone 17" not downloaded (over the 200 MB limit), a name-only file
        // "Secret.key", and two texts "a" and "b"; all four selected; ⌘C.
        // Expected: the texts only, "b\na" (newest first); warning toast "Copied 2 of 4. The others aren't on this Mac.";
        // the core made no batch.
        _ = core.simulateReceivedClip(kind: .image, text: "Big.jpg", data: pngData(), from: "iPhone 17", copiedAt: Date().addingTimeInterval(-60),
                                      byteSize: 300 * 1_048_576)
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("Secret.key")
        _ = try await record(.file(url: url, bookmark: nil, nameOnly: true))
        _ = try await record(.text("a"))
        _ = try await record(.text("b"))
        await h.refresh()
        XCTAssertEqual(h.clips.count, 4)
        await h.copy(ids: Set(h.clips.map(\.id)))
        XCTAssertEqual(pb.string(forType: .string), "b\na")
        XCTAssertEqual(toasts.current?.message, "Copied 2 of 4. The others aren't on this Mac.")
        XCTAssertEqual(toasts.current?.style, .warning)
        XCTAssertEqual(core.clipboardLog, [])
    }

    func test_nothing_here_says_so_and_leaves_the_clipboard() async throws {
        // Case: only a not-downloaded 300 MB photo and a name-only file selected; ⌘C.
        // Expected: the pasteboard is untouched (same change count, still "before"); warning toast
        // "None of these are on this Mac.".
        _ = core.simulateReceivedClip(kind: .image, text: "Big.jpg", data: pngData(), from: "iPhone 17", byteSize: 300 * 1_048_576)
        _ = try await record(.file(url: FileManager.default.temporaryDirectory.appendingPathComponent("Secret.key"), bookmark: nil, nameOnly: true))
        await h.refresh()
        pb.clearContents()
        pb.setString("before", forType: .string)
        let count = pb.changeCount
        await h.copy(ids: Set(h.clips.map(\.id)))
        XCTAssertEqual(pb.changeCount, count)
        XCTAssertEqual(pb.string(forType: .string), "before")
        XCTAssertEqual(toasts.current?.message, "None of these are on this Mac.")
        XCTAssertEqual(toasts.current?.style, .warning)
    }

    func test_the_selection_stays_after_copy_and_after_save_to_collection() async throws {
        // Case: sample History; three clips selected; ⌘C; then Save to collection › Recipes; then a refresh.
        // Expected: the same three ids stay selected after each step; the save toast is "3 saved to “Recipes”".
        let sample = MockCore(deviceName: "MacBook", kind: .mac)
        let h2 = HistoryModel(core: sample, toasts: toasts, status: SyncStatusModel(core: sample))
        h2.pasteboard = pb
        await h2.refresh()
        let three = Set(h2.visibleClips.filter(\.kind.isTextual).map(\.id))
        XCTAssertEqual(three.count, 3)
        h2.selection = three
        await h2.copy(ids: h2.selection)
        XCTAssertEqual(h2.selection, three)
        let cols = try await sample.collections()
        let recipes = try XCTUnwrap(cols.first { $0.name == "Recipes" })
        await h2.saveClips(ids: h2.selection, to: recipes)
        XCTAssertEqual(toasts.current?.message, "3 saved to “Recipes”")
        XCTAssertEqual(h2.selection, three)
        await h2.refresh()
        XCTAssertEqual(h2.selection, three)
    }

    func test_save_several_to_a_team_collection_marks_them_team() async throws {
        // Case: sample History; Photos made a Team collection; link + text + image (one already favorited in
        // Recipes, Only me) selected; Save to collection › Photos.
        // Expected: success toast "3 saved to “Photos”"; all three favorited with favoriteTeam = true (the one
        // already favorited moved, not copied: 8 sample + 1 from the first save + 2 new = 11 favorites, and the text
        // is a favorite once).
        let sample = MockCore(deviceName: "MacBook", kind: .mac)
        let h2 = HistoryModel(core: sample, toasts: toasts, status: SyncStatusModel(core: sample))
        try await sample.setCollectionTeam(id: "c0000000000000000000000000000003", team: true)
        await h2.refresh()
        let picks = h2.visibleClips.filter { [.link, .text, .image].contains($0.kind) }
        XCTAssertEqual(picks.count, 3)
        let cols = try await sample.collections()
        let recipes = try XCTUnwrap(cols.first { $0.name == "Recipes" })
        await h2.saveClips(ids: [picks[1].id], to: recipes)
        let photos = try XCTUnwrap(cols.first { $0.name == "Photos" })
        await h2.saveClips(ids: Set(picks.map(\.id)), to: photos)
        XCTAssertEqual(toasts.current?.message, "3 saved to “Photos”")
        XCTAssertEqual(toasts.current?.style, .success)
        for p in picks {
            let c = try XCTUnwrap(h2.clips.first { $0.id == p.id })
            XCTAssertTrue(c.favorited)
            XCTAssertTrue(c.favoriteTeam)
        }
        let favs = try await sample.favorites(FavoriteQuery())
        XCTAssertEqual(favs.count, 11)
        XCTAssertEqual(favs.filter { $0.subtitle == picks[1].text || $0.title == picks[1].text }.count, 1)
    }
}

/// The same copy with the app running: the clipboard monitor, the batch cleanup and the phone →
/// Mac clipboard step.
@MainActor
final class SelectionCopyEnvTests: XCTestCase {
    private var mac: MockCore!
    private var env: AppEnvironment!
    private var pb: NSPasteboard { env.history.pasteboard }

    override func setUp() async throws {
        mac = MockCore(deviceName: "Studio Mac", kind: .mac, seed: false)
        env = startedEnv(mac)
        env.clipboard.assumeConsent = true
        env.clipboard.interval = 0.03
        env.clipboard.stop()
        env.clipboard.start()
        await settle()
    }

    override func tearDown() async throws {
        env.clipboard.stop()
        pb.releaseGlobally()
        env = nil
    }

    private func record(_ text: String) async throws -> String {
        let id = try await mac.recordClip(NewClip(content: .text(text), sourceApp: "Notes"))
        return try XCTUnwrap(id)
    }

    func test_copy_is_not_recorded_again_by_the_monitor() async throws {
        // Case: monitor running (30 ms); History has "one" and "two"; both copied with ⌘C; wait 300 ms.
        // Expected: the pasteboard holds "two\none"; History still has exactly 2 clips (FaveShare's own write is
        // never recorded); the monitor's last foreign change did not move.
        _ = try await record("one")
        _ = try await record("two")
        await env.history.refresh()
        let foreign = env.clipboard.lastForeignChangeMs
        await env.history.copy(ids: Set(env.history.clips.map(\.id)))
        await settle(300)
        XCTAssertEqual(pb.string(forType: .string), "two\none")
        let n = try await mac.history(search: "").count
        XCTAssertEqual(n, 2)
        XCTAssertEqual(env.clipboard.lastForeignChangeMs, foreign)
    }

    func test_a_text_copy_after_a_file_batch_ends_the_batch() async throws {
        // Case: two received files copied with ⌘C (a batch on the clipboard); then two texts copied with ⌘C.
        // Expected: after the first copy the batch is current (not replaced); after the second the core heard a
        // change ("changed <count>") and the batch is replaced; the pasteboard holds the texts.
        let a = mac.simulateReceivedClip(kind: .file, text: "A.pdf", data: Data("a".utf8), from: "iPhone 17")
        let b = mac.simulateReceivedClip(kind: .file, text: "B.pdf", data: Data("b".utf8), from: "iPhone 17")
        _ = await waitUntil("downloaded") {
            try await self.mac.history(search: "").filter { [a, b].contains($0.id) }.allSatisfy { $0.receivedFile?.downloaded == true }
        }
        let t1 = try await record("x")
        let t2 = try await record("y")
        await env.history.refresh()
        await env.history.copy(ids: [a, b])
        await settle(150)
        XCTAssertEqual(mac.clipboardBatch?.files.count, 2)
        XCTAssertEqual(mac.clipboardBatch?.replaced, false)
        await env.history.copy(ids: [t1, t2])
        let count = pb.changeCount
        _ = await waitUntil("changed") { self.mac.clipboardLog.contains("changed \(count)") }
        XCTAssertEqual(mac.clipboardBatch?.replaced, true)
        XCTAssertEqual(pb.string(forType: .string), "y\nx")
    }

    func test_an_older_phone_copy_never_replaces_the_users_copy() async throws {
        // Case: History has "a" and "b"; a text copied on "Wen's iPhone" at T; at T + 20 ms the user copies both History
        // texts with ⌘C; then the phone copy reaches the Mac (History changes). Later a phone copy made after the
        // user's copy arrives.
        // Expected: the first phone copy is not taken (the core got a localChangeMs ≥ the user's copy time) and the
        // pasteboard keeps "b\na"; the later phone copy lands ("newer phone text").
        _ = try await record("a")
        _ = try await record("b")
        await settle(150)
        await env.history.refresh()
        let phoneAt = Date()
        mac.phoneClipAnswer = clip(id: "p1", kind: .text, text: "older phone text", at: phoneAt, bytes: 16, storedAs: "", from: "Wen's iPhone")
        try await Task.sleep(for: .milliseconds(20))
        await env.history.copy(ids: Set(env.history.clips.map(\.id)))
        XCTAssertEqual(pb.string(forType: .string), "b\na")
        mac.simulateHistoryChanged()
        await settle(250)
        XCTAssertEqual(pb.string(forType: .string), "b\na")
        XCTAssertEqual(mac.takenPhoneClips, [])
        XCTAssertGreaterThan(mac.phoneClipAsks.last ?? 0, Int64(phoneAt.timeIntervalSince1970 * 1000))
        XCTAssertEqual(env.clipboard.localChangeMs, PasteboardWriter.lastUserWriteMs(pb))
        try await Task.sleep(for: .milliseconds(20))
        mac.phoneClipAnswer = clip(id: "p2", kind: .text, text: "newer phone text", at: Date(), bytes: 16, storedAs: "", from: "Wen's iPhone")
        mac.simulateHistoryChanged()
        _ = await waitUntil("phone text") { self.pb.string(forType: .string) == "newer phone text" }
        XCTAssertEqual(mac.takenPhoneClips, ["p2"])
    }
}

/// Favorites: several favorites copied with ⌘C / Copy (same plan as History).
@MainActor
final class FavoritesSelectionCopyTests: XCTestCase {
    private func make(_ kind: DeviceKind = .mac) -> (MockCore, ToastCenter, LibraryModel) {
        let core = MockCore(deviceName: "MacBook", kind: kind)
        let toasts = ToastCenter()
        let lib = LibraryModel(core: core, toasts: toasts, status: SyncStatusModel(core: core))
        lib.pasteboard = privatePasteboard()
        return (core, toasts, lib)
    }

    private let pickup = "Pickup is at 3:15 at the north gate. Grandma has the pickup card on Tuesdays and Thursdays, and Leo has swimming on Fridays."
    private func fav(_ n: Int) -> String { String(format: "f%031d", n) }

    func test_several_text_favorites_are_joined_in_list_order() async throws {
        // Case: sample favorites; "Restart the router" (code) and "School pickup" (pinned, so listed first) copied,
        // ids given in the other order.
        // Expected: one pasteboard item: "<pickup text>\nssh admin@192.168.1.1 reboot"; own write; toast "Copied 2 items.".
        let (_, toasts, lib) = make()
        await lib.reload()
        let ok = await lib.copy(ids: [fav(8), fav(1)])
        XCTAssertTrue(ok)
        XCTAssertEqual(lib.pasteboard.pasteboardItems?.count, 1)
        XCTAssertEqual(lib.pasteboard.string(forType: .string), pickup + "\nssh admin@192.168.1.1 reboot")
        XCTAssertTrue(PasteboardWriter.holdsOwnWrite(lib.pasteboard))
        XCTAssertEqual(toasts.current?.message, "Copied 2 items.")
        lib.pasteboard.releaseGlobally()
    }

    func test_text_and_files_copy_the_files_only() async throws {
        // Case: "School pickup" (text), "Uniform price list 2026 Q4.pdf" (file) and "Birthday banner.png" (image) copied.
        // Expected: 2 pasteboard items, file URLs in list order (pinned PDF first, then the banner), no image data;
        // warning toast "Copied the files. Text isn't copied with them: copy it on its own.".
        let (_, toasts, lib) = make()
        await lib.reload()
        let order = lib.items.map(\.id).filter { [fav(2), fav(4)].contains($0) }
        let ok = await lib.copy(ids: [fav(4), fav(1), fav(2)])
        XCTAssertTrue(ok)
        let names = (lib.pasteboard.pasteboardItems ?? []).compactMap { $0.string(forType: .fileURL).flatMap(URL.init(string:))?.lastPathComponent }
        XCTAssertEqual(order, [fav(2), fav(4)])
        XCTAssertEqual(names, ["Uniform price list 2026 Q4.pdf", "Birthday banner.png"])
        XCTAssertNil(lib.pasteboard.pasteboardItems?.last?.data(forType: .png))
        XCTAssertEqual(toasts.current?.message, "Copied the files. Text isn't copied with them: copy it on its own.")
        lib.pasteboard.releaseGlobally()
    }

    func test_a_file_not_on_this_device_is_skipped() async throws {
        // Case: on a phone-kind mock the 486 MB "School play.mp4" is not here; it and the PDF are copied.
        // Expected: the PDF only; warning toast "Copied 1 of 2. The others aren't on this Mac.".
        let (_, toasts, lib) = make(.iphone)
        await lib.reload()
        let ok = await lib.copy(ids: [fav(3), fav(2)])
        XCTAssertTrue(ok)
        let names = (lib.pasteboard.pasteboardItems ?? []).compactMap { $0.string(forType: .fileURL).flatMap(URL.init(string:))?.lastPathComponent }
        XCTAssertEqual(names, ["Uniform price list 2026 Q4.pdf"])
        XCTAssertEqual(toasts.current?.message, "Copied 1 of 2. The others aren't on this Mac.")
        lib.pasteboard.releaseGlobally()
    }

    func test_one_favorite_keeps_the_single_copy() async throws {
        // Case: only the link "Uniform pricing" copied.
        // Expected: .string and .URL "https://uniforms.example/pricing"; toast "Copied “Uniform pricing”. Paste it anywhere.".
        let (_, toasts, lib) = make()
        await lib.reload()
        _ = await lib.copy(ids: [fav(7)])
        XCTAssertEqual(lib.pasteboard.string(forType: .string), "https://uniforms.example/pricing")
        XCTAssertEqual(lib.pasteboard.string(forType: .URL), "https://uniforms.example/pricing")
        XCTAssertEqual(toasts.current?.message, "Copied “Uniform pricing”. Paste it anywhere.")
        lib.pasteboard.releaseGlobally()
    }
}
