import XCTest
import AppKit
import LocalPocketKit
@testable import LocalPocketMac

/// History rows and actions: clips from my other devices (download, preview, copy), copying again,
/// Show in Finder rules, clipboard settings, and the clipboard monitor on a private pasteboard.
@MainActor
final class HistoryReceivedClipTests: XCTestCase {
    private func model() -> (MockCore, ToastCenter, HistoryModel, NSPasteboard) {
        let core = MockCore(deviceName: "Mac", kind: .mac)
        let toasts = ToastCenter()
        let h = HistoryModel(core: core, toasts: toasts, status: SyncStatusModel(core: core))
        let pb = privatePasteboard()
        h.pasteboard = pb
        return (core, toasts, h, pb)
    }

    func test_subtitle_rows_for_received_local_and_missing_clips() {
        // Case: subtitles with a fixed "now": a received image not downloaded (1.2 MB), the same downloaded,
        // a received text, a local reference from Finder, an empty source app, a missing original.
        // Expected: the exact " · "-joined lines below; received files show size and "Download until"/"Here until"
        // instead of the stored-as text.
        let now = Date(timeIntervalSinceReferenceDate: 800_000_000)
        let exp = now.addingTimeInterval(1800)
        let until = exp.formatted(date: .omitted, time: .shortened)
        let notYet = clip(at: now, bytes: 1_200_000, from: "My iPhone", received: ReceivedFile(requested: false, downloaded: false, expiresAt: exp))
        let here = clip(at: now, bytes: 1_200_000, from: "My iPhone", received: ReceivedFile(requested: true, downloaded: true, expiresAt: exp))
        let noSize = clip(at: now, from: "My iPhone", received: ReceivedFile(requested: false, downloaded: false, expiresAt: exp))
        let text = clip(kind: .text, text: "hi", app: "Notes", at: now.addingTimeInterval(-10), from: "My iPhone")
        let ref = clip(kind: .file, text: "a.pdf", app: "Finder", at: now, storedAs: "Reference only · 0 bytes copied")
        let emptyApp = clip(kind: .text, text: "x", app: "", at: now)
        let missing = clip(kind: .file, at: now, missing: true)
        let rows: [(String, HistoryClip, String)] = [
            ("received, not downloaded", notYet, "Just now · From My iPhone · 1.2 MB · Download until \(until)"),
            ("received, downloaded", here, "Just now · From My iPhone · 1.2 MB · Here until \(until)"),
            ("received, no size", noSize, "Just now · From My iPhone · Download until \(until)"),
            ("received text", text, "Just now · From My iPhone · Notes"),
            ("local reference", ref, "Just now · Finder · Reference only · 0 bytes copied"),
            ("empty source app", emptyApp, "Just now"),
            ("missing original", missing, "Original file is missing"),
        ]
        for (label, c, expected) in rows {
            XCTAssertEqual(HistoryModel.subtitle(c, now: now), expected, label)
        }
    }

    func test_double_click_opens_pictures_and_files_and_copies_text() async throws {
        // Case: History with MockCore's sample clips: double-click (primary action) a picture or file that is
        // on this Mac, then a text clip; then "Open in its app" on the picture; then double-click a clip whose
        // file isn't here (name only, recorded like a Finder copy in the App Store build).
        // Expected: the picture opens in its app exactly once, with a file that exists, and the clipboard is not
        // touched; the text is copied (clipboard holds it) and nothing opens; Open opens the same file again;
        // the name-only clip opens nothing and shows a warning instead.
        let (core, toasts, h, pb) = model()
        var opened: [URL] = []
        h.openFile = { opened.append($0) }
        await h.refresh()
        let file = try XCTUnwrap(h.clips.first { HistoryModel.canShowInFinder($0) })
        let text = try XCTUnwrap(h.clips.first { $0.kind == .text })
        pb.clearContents()
        await h.primaryAction(file)
        XCTAssertEqual(opened.count, 1)
        XCTAssertTrue(FileManager.default.fileExists(atPath: try XCTUnwrap(opened.first).path))
        XCTAssertNil(pb.string(forType: .string))
        await h.primaryAction(text)
        XCTAssertEqual(opened.count, 1)
        XCTAssertEqual(pb.string(forType: .string), text.text)
        await h.open(file)
        XCTAssertEqual(opened.count, 2)
        XCTAssertEqual(opened[1], opened[0])
        let tmp = FileManager.default.temporaryDirectory.appendingPathComponent("name-only-\(UUID().uuidString).docx")
        _ = try await core.recordClip(NewClip(content: .file(url: tmp, bookmark: nil, nameOnly: true), sourceApp: "Finder"))
        await h.refresh()
        let nameOnly = try XCTUnwrap(h.clips.first { $0.nameOnly })
        await h.primaryAction(nameOnly)
        XCTAssertEqual(opened.count, 2)
        XCTAssertNotNil(toasts.current)
    }

    func test_show_in_finder_preview_and_thumbnail_rules() {
        // Case: text, link, name-only file, missing file, received not downloaded, received downloaded, local image.
        // Expected: Show in Finder and thumbnails only for files that are here; a received file not downloaded
        // has a thumbnail (its preview came along) but no Show in Finder.
        let exp = Date().addingTimeInterval(600)
        let rows: [(String, HistoryClip, Bool, Bool)] = [   // finder, thumbnail
            ("text", clip(kind: .text, text: "t"), false, false),
            ("link", clip(kind: .link, text: "https://a.example"), false, false),
            ("name only", clip(kind: .file, nameOnly: true), false, false),
            ("missing", clip(kind: .file, missing: true), false, false),
            ("received, not here", clip(received: ReceivedFile(requested: false, downloaded: false, expiresAt: exp)), false, true),
            ("received, here", clip(received: ReceivedFile(requested: true, downloaded: true, expiresAt: exp)), true, true),
            ("local image", clip(), true, true),
        ]
        for (label, c, finder, thumb) in rows {
            XCTAssertEqual(HistoryModel.canShowInFinder(c), finder, "finder: \(label)")
            XCTAssertEqual(HistoryThumbnails.applies(to: c), thumb, "thumbnail: \(label)")
        }
    }

    func test_preview_panel_follows_a_single_selection() async {
        // Case: History selection: as loaded, cleared (none), one text clip, one cached image, the missing file, two clips,
        // an unknown id.
        // Expected: (Mac design pass) loading selects the first visible clip, so the panel shows it; cleared → nothing;
        // the panel shows the text, the image and the missing file too (its header says the file is missing and
        // Copy/Save are disabled); nothing for two clips or an unknown id.
        let (_, _, h, _) = model()
        await h.refresh()
        let text = h.clips.first { $0.kind == .text }!
        let image = h.clips.first { $0.kind == .image }!
        let missing = h.clips.first(where: \.sourceMissing)!
        let first = h.visibleClips.first!
        XCTAssertEqual(h.selection, [first.id])
        XCTAssertEqual(HistoryInfoPanel.selectedClip(h)?.id, first.id)
        h.selection = []
        XCTAssertNil(HistoryInfoPanel.selectedClip(h))
        h.selection = [text.id]
        XCTAssertEqual(HistoryInfoPanel.selectedClip(h)?.id, text.id)
        h.selection = [image.id]
        XCTAssertEqual(HistoryInfoPanel.selectedClip(h)?.id, image.id)
        h.selection = [missing.id]
        XCTAssertEqual(HistoryInfoPanel.selectedClip(h)?.id, missing.id)
        XCTAssertEqual(HistoryInfoPanel.selectedClip(h)?.sourceMissing, true)
        h.selection = [text.id, image.id]
        XCTAssertNil(HistoryInfoPanel.selectedClip(h))
        h.selection = ["nope"]
        XCTAssertNil(HistoryInfoPanel.selectedClip(h))
    }

    func test_copy_received_file_before_download_asks_to_download_first() async {
        // Case: Copy on an image copied on "My iPhone" that is not downloaded; and one with no device name.
        // Expected: warning "Download it first: it's still on My iPhone." / "…on your other device."; pasteboard untouched.
        let (_, toasts, h, pb) = model()
        let before = pb.changeCount
        let exp = Date().addingTimeInterval(600)
        await h.copy(clip(from: "My iPhone", received: ReceivedFile(requested: false, downloaded: false, expiresAt: exp)))
        XCTAssertEqual(toasts.current?.message, "Download it first: it's still on My iPhone.")
        XCTAssertEqual(toasts.current?.style, .warning)
        await h.copy(clip(received: ReceivedFile(requested: true, downloaded: false, expiresAt: exp)))
        XCTAssertEqual(toasts.current?.message, "Download it first: it's still on your other device.")
        XCTAssertEqual(pb.changeCount, before)
    }

    func test_copy_text_and_link_go_to_the_pasteboard_marked_as_ours() async {
        // Case: Copy a text clip, then a link clip.
        // Expected: the text with FaveShare's own-write marker; the link also as a URL type; toast "Copied. Paste it anywhere."
        let (_, toasts, h, pb) = model()
        await h.copy(clip(kind: .text, text: "Hello 世界"))
        XCTAssertEqual(pb.string(forType: .string), "Hello 世界")
        XCTAssertTrue(PasteboardWriter.holdsOwnWrite(pb))
        XCTAssertEqual(ClipboardReader.skipReason(types: pb.types ?? [], skipConcealed: true), .ownWrite)
        XCTAssertEqual(toasts.current?.message, "Copied. Paste it anywhere.")
        await h.copy(clip(kind: .link, text: "https://uniforms.example/a"))
        XCTAssertEqual(pb.string(forType: .URL), "https://uniforms.example/a")
    }

    func test_copy_file_name_only_and_missing_clips() async {
        // Case: Copy a video reference (MockCore has its file), a name-only file, and the missing file.
        // Expected: the file URL on the pasteboard with toast “Kids at the lake.mov”; "Only the file name was kept…";
        // "The original is gone, so it can't be copied again." with the pasteboard unchanged by the last two.
        let (_, toasts, h, pb) = model()
        await h.refresh()
        let video = h.clips.first { $0.kind == .video }!
        await h.copy(video)
        let urls = pb.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL]
        XCTAssertEqual(urls?.map(\.lastPathComponent), ["Kids at the lake.mov"])
        XCTAssertEqual(toasts.current?.message, "Copied “Kids at the lake.mov”. Paste it anywhere.")
        let count = pb.changeCount
        await h.copy(clip(kind: .file, text: "a.pdf", nameOnly: true))
        XCTAssertEqual(toasts.current?.message, "Only the file name was kept. Copy the file in Finder again.")
        await h.copy(h.clips.first(where: \.sourceMissing)!)
        XCTAssertEqual(toasts.current?.message, "The original is gone, so it can't be copied again.")
        XCTAssertEqual(pb.changeCount, count)
    }

    func test_side_panel_storage_line_for_received_and_local_clips() {
        // Case: a received image not downloaded and one downloaded (the core reports both as "Temporary copy expired"),
        // and a local cached copy.
        // Expected: "Download until <time>", "Here until <time>", and the local clip's own stored-as text — never
        // "Temporary copy expired" for a file that has not expired.
        let exp = Date().addingTimeInterval(1800)
        let until = exp.formatted(date: .omitted, time: .shortened)
        let notYet = clip(storedAs: "Temporary copy expired", from: "iPhone 17", received: ReceivedFile(requested: false, downloaded: false, expiresAt: exp))
        let here = clip(storedAs: "Temporary copy expired", from: "iPhone 17", received: ReceivedFile(requested: true, downloaded: true, expiresAt: exp))
        let local = clip(storedAs: "Temporary copy · 1 MB")
        XCTAssertEqual(HistoryModel.storageLine(notYet), "Download until \(until)")
        XCTAssertEqual(HistoryModel.storageLine(here), "Here until \(until)")
        XCTAssertEqual(HistoryModel.storageLine(local), "Temporary copy · 1 MB")
    }

    func test_generation_goes_up_on_every_history_load() async {
        // Case: refresh twice, then a History change from the core (a preview arriving) with the app's events routed.
        // Expected: +1 per refresh, and at least +1 after the core's change (rows without a picture look again).
        let core = MockCore(deviceName: "Mac", kind: .mac, seed: false)
        let env = startedEnv(core)
        await env.history.refresh()
        let g0 = env.history.generation
        await env.history.refresh()
        XCTAssertEqual(env.history.generation, g0 + 1)
        let id = core.simulateReceivedClip(data: Data([1]))
        await waitUntil("listed") { env.history.clips.contains { $0.id == id } }
        let g1 = env.history.generation
        core.simulateClipPreviewArrived(id: id, jpeg: Data([0xFF, 0xD8]))
        await waitUntil("reloaded after the preview") { env.history.generation > g1 }
    }

    func test_download_known_and_unknown_clips() async {
        // Case: Download on a known clip without a device name, then on an id the core no longer has.
        // Expected: "Downloading “Screenshot 10.42.png” from your other device…"; then "This item no longer exists."
        let (_, toasts, h, _) = model()
        await h.refresh()
        let image = h.clips.first { $0.kind == .image }!
        await h.download(image)
        XCTAssertEqual(toasts.current?.message, "Downloading “Screenshot 10.42.png” from your other device…")
        await h.download(clip(id: "gone", from: "My iPhone"))
        XCTAssertEqual(toasts.current?.message, text(.notFound))
        XCTAssertEqual(toasts.current?.style, .error)
    }

    func test_remove_and_selection_and_search_freshness() async {
        // Case: select two clips, remove one; then search, record a clip while searching, clear the search.
        // Expected: the removed id leaves the selection; while searching nothing is marked fresh;
        // after clearing, the clip recorded during the search is not marked fresh either (it was seen).
        let (core, _, h, _) = model()
        await h.refresh()
        let a = h.clips[0].id, b = h.clips[1].id
        h.selection = [a, b]
        await h.remove(ids: [a])
        XCTAssertEqual(h.selection, [b])
        await h.remove(ids: [])
        await h.refresh()
        XCTAssertEqual(h.clips.count, 5)
        h.search = "ping"
        await h.refresh()
        XCTAssertEqual(h.clips.map(\.text), ["ping 10.0.0.1"])
        _ = try? await core.recordClip(NewClip(content: .text("npm test"), sourceApp: nil))
        await h.refresh()
        XCTAssertTrue(h.freshIds.isEmpty)
        h.search = ""
        await h.refresh()
        XCTAssertEqual(h.clips.first?.text, "npm test")
        XCTAssertFalse(h.freshIds.isEmpty, "first seen after the search: marked fresh once")
    }

    func test_star_received_text_and_unpaid_star() async throws {
        // Case: star a clip when paid features are off; then with them on.
        // Expected: off → nothing saved, clip not favorited; on → saved, favorited, toast "Saved to Favorites".
        let (core, toasts, h, _) = model()
        await h.refresh()
        let text = h.clips.first { $0.kind == .text }!
        h.requirePaid = { false }
        await h.star(text)
        await h.refresh()
        XCTAssertEqual(h.clips.first { $0.id == text.id }?.favorited, false)
        XCTAssertNil(toasts.current)
        h.requirePaid = { true }
        await h.star(text)
        await h.refresh()
        XCTAssertEqual(h.clips.first { $0.id == text.id }?.favorited, true)
        XCTAssertEqual(toasts.current?.message, "Saved to Favorites")
        let n = try await core.favorites(FavoriteQuery()).count
        XCTAssertEqual(n, 9)
    }

    func test_history_off_records_nothing() async {
        // Case: History turned off in Settings, then the monitor hands over a copy.
        // Expected: no new clip (6 sample clips stay).
        let (core, _, h, _) = model()
        var s = await core.settings(); s.historyEnabled = false
        try? await core.updateSettings(s)
        await h.record(NewClip(content: .text("not recorded"), sourceApp: nil))
        await h.refresh()
        XCTAssertEqual(h.clips.count, 6)
        XCTAssertFalse(h.clips.contains { $0.text == "not recorded" })
    }
}

@MainActor
final class SettingsModelTests: XCTestCase {
    func test_update_saves_once_and_skips_no_change() async {
        // Case: update with no change; then turn clipboard sharing off; then keep received files 60 minutes.
        // Expected: no save and no onChange for the first; each real change saved in the core and onChange called once.
        let core = MockCore(deviceName: "Mac", kind: .mac)
        let m = SettingsModel(core: core, toasts: ToastCenter())
        var changes = 0
        m.onChange = { changes += 1 }
        await m.refresh()
        XCTAssertTrue(m.settings.clipboardSync)
        XCTAssertEqual(m.settings.clipFileMinutes, 30)
        await m.update { $0.clipboardSync = true }
        XCTAssertEqual(changes, 0)
        await m.update { $0.clipboardSync = false }
        XCTAssertEqual(changes, 1)
        await m.update { $0.clipFileMinutes = 60 }
        XCTAssertEqual(changes, 2)
        let saved = await core.settings()
        XCTAssertFalse(saved.clipboardSync)
        XCTAssertEqual(saved.clipFileMinutes, 60)
    }

    func test_refused_hotkey_keeps_old_one_and_says_why() {
        // Case: the system refuses ⌃⌥X (taken by another app).
        // Expected: error "⌃⌥X is used by another app. Try a different shortcut.", the old shortcut stays and is re-registered.
        let m = SettingsModel(core: MockCore(deviceName: "Mac", kind: .mac), toasts: ToastCenter())
        let old = m.hotKey
        var applied: [HotKeyShortcut] = []
        m.applyHotKey = { s in applied.append(s); return s == old }
        let taken = HotKeyShortcut(keyCode: 7, modifiers: UInt32(0x1000 | 0x0800), key: "X")   // controlKey | optionKey
        m.isRecordingHotKey = true
        m.setHotKey(taken)
        XCTAssertFalse(m.isRecordingHotKey)
        XCTAssertEqual(m.hotKeyError, "⌃⌥X is used by another app. Try a different shortcut.")
        XCTAssertEqual(m.hotKey, old)
        XCTAssertEqual(applied, [taken, old])
    }

    func test_labels() {
        // Case: retention choices and cache choices.
        // Expected: "1 day" (the default, listed first), "7 days", "30 days", "90 days", "Forever";
        // cache 200 MB … 2 GB as the file-size formatter says.
        XCTAssertEqual(SettingsModel.retentionChoices.map(SettingsModel.retentionLabel), ["1 day", "7 days", "30 days", "90 days", "Forever"])
        XCTAssertEqual(SettingsModel.retentionChoices.first, Settings().historyRetentionDays)
        XCTAssertEqual(SettingsModel.cacheChoices.map(SettingsModel.cacheLabel),
                       SettingsModel.cacheChoices.map { ByteCountFormatter.string(fromByteCount: Int64($0) * 1_048_576, countStyle: .file) })
    }

    func test_cleanup_reports_and_resets_flag() async {
        // Case: Clean up now.
        // Expected: toast "Cleaned up. Favorites were not touched.", `cleaning` back to false, storage report read.
        let toasts = ToastCenter()
        let m = SettingsModel(core: MockCore(deviceName: "Mac", kind: .mac), toasts: toasts)
        await m.runCleanup()
        XCTAssertFalse(m.cleaning)
        XCTAssertEqual(toasts.current?.message, "Cleaned up. Favorites were not touched.")
        XCTAssertEqual(m.storage?.historyCacheLimitBytes, 500 * 1_048_576)
    }
}

/// The clipboard monitor polling a private pasteboard (consent assumed, nothing saved to defaults).
@MainActor
final class ClipboardMonitorTests: XCTestCase {
    private var pb: NSPasteboard!
    private var settings = CoreSettings()
    private var recorded: [NewClip] = []
    private var monitor: ClipboardMonitor!

    override func setUp() async throws {
        pb = privatePasteboard()
        settings = CoreSettings()
        recorded = []
        monitor = ClipboardMonitor(pasteboard: pb, settings: { [unowned self] in self.settings }, record: { [unowned self] c in self.recorded.append(c) })
        monitor.assumeConsent = true
        monitor.interval = 0.03
    }

    override func tearDown() async throws {
        monitor.stop()
        pb.releaseGlobally()
    }

    private func put(_ s: String, extra: [NSPasteboard.PasteboardType] = []) {
        pb.clearContents()
        let item = NSPasteboardItem()
        item.setString(s, forType: .string)
        for t in extra { item.setData(Data(), forType: t) }
        pb.writeObjects([item])
    }

    private func texts() -> [String] {
        recorded.compactMap { if case .text(let t) = $0.content { return t }; if case .code(let t) = $0.content { return t }; return nil }
    }

    func test_access_states() {
        // Case: History on (consent assumed), History off, stopped.
        // Expected: running, paused, stopped.
        monitor.updateAccess()
        XCTAssertEqual(monitor.access, .running)
        settings.historyEnabled = false
        monitor.updateAccess()
        XCTAssertEqual(monitor.access, .paused)
        monitor.stop()
        XCTAssertEqual(monitor.access, .stopped)
    }

    func test_records_plain_copies_once_each() async {
        // Case: two different copies on the pasteboard while running.
        // Expected: both recorded as text, in order, once each.
        monitor.start()
        put("first copy")
        await waitUntil("first") { self.texts() == ["first copy"] }
        put("second copy")
        await waitUntil("second") { self.texts() == ["first copy", "second copy"] }
        await settle(120)
        XCTAssertEqual(texts(), ["first copy", "second copy"])
    }

    func test_skips_own_writes_transient_and_concealed_unless_allowed() async {
        // Case: FaveShare's own copy, a transient copy, a concealed copy (skip on), then skip off and another concealed copy,
        // then a normal copy as a marker.
        // Expected: only the second concealed copy and the marker are recorded.
        monitor.start()
        PasteboardWriter.write([.text("ours")], to: pb)
        await settle(100)
        put("transient", extra: [ClipboardReader.transientType])
        await settle(100)
        put("secret", extra: [ClipboardReader.concealedType])
        await settle(100)
        settings.skipConcealed = false
        put("secret allowed", extra: [ClipboardReader.concealedType])
        await waitUntil("allowed") { self.texts().contains("secret allowed") }
        put("marker")
        await waitUntil("marker") { self.texts().last == "marker" }
        XCTAssertEqual(texts(), ["secret allowed", "marker"])
    }

    func test_copy_made_while_history_paused_is_not_recorded_on_resume() async {
        // Case: History off, a copy, then History back on (no new copy), then a new copy.
        // Expected: only the copy made after resuming is recorded.
        settings.historyEnabled = false
        monitor.start()
        XCTAssertEqual(monitor.access, .paused)
        put("while paused")
        await settle(120)
        settings.historyEnabled = true
        monitor.updateAccess()
        XCTAssertEqual(monitor.access, .running)
        await settle(120)
        XCTAssertTrue(recorded.isEmpty)
        put("after resume")
        await waitUntil("after") { self.texts() == ["after resume"] }
    }

    func test_copy_in_excluded_frontmost_app_is_not_recorded() async throws {
        // Case: the frontmost app's bundle id is in Excluded apps; a copy, then the exclusion removed and another copy.
        // Expected: the first copy is skipped, the second recorded.
        guard let front = NSWorkspace.shared.frontmostApplication?.bundleIdentifier else { throw XCTSkip("no frontmost app") }
        settings.excludedApps = [front]
        monitor.start()
        put("in excluded app")
        await settle(150)
        XCTAssertTrue(recorded.isEmpty)
        settings.excludedApps = []
        put("in another app")
        await waitUntil("recorded") { self.texts() == ["in another app"] }
    }
}
