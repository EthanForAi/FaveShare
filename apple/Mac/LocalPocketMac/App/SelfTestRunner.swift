#if DEBUG
import AppKit
import CryptoKit
import ImageIO
import UniformTypeIdentifiers
import LocalPocketKit
import LocalPocketRustCore

/// Debug helpers that put content on the general pasteboard the way other apps do (no
/// FaveShare own-write marker), so History records it.
@MainActor
enum DebugPasteboard {
    static func putText(_ s: String) {
        let pb = NSPasteboard.general
        pb.clearContents()
        pb.setString(s, forType: .string)
    }

    /// Writes file URLs the way Finder's Copy does.
    static func putFiles(_ urls: [URL]) {
        let pb = NSPasteboard.general
        pb.clearContents()
        pb.writeObjects(urls.map { $0 as NSURL })
    }

    /// Creates a small text file in a temporary folder and copies it "as in Finder".
    @discardableResult
    static func putTestFile(name: String? = nil, contents: String = "Hello from a file copied in Finder.\n") -> URL? {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("LocalPocket-DebugFiles", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let url = dir.appendingPathComponent(name ?? "FaveShare test \(Fmt.fileStamp(Date())).txt")
        do { try contents.write(to: url, atomically: true, encoding: .utf8) } catch { return nil }
        putFiles([url])
        return url
    }
}

/// Scripted end-to-end run on the real core, driving the app's own view models (the same calls the
/// buttons make). Debug builds only.
///
///     LocalPocketMac -LPDataDir /tmp/lp-a -LPSelfTest /tmp/out-a                     # solo
///     LocalPocketMac -LPDataDir /tmp/lp-h -LPSelfTest /tmp/out-h -LPSelfTestRole host -LPTestPassword <pw>
///     LocalPocketMac -LPDataDir /tmp/lp-j -LPSelfTest /tmp/out-j -LPSelfTestRole join -LPTestPassword <pw> \
///         -LPDeviceName "Test Mac 2" -LPJoinInfo /tmp/out-h/host.json
///     LocalPocketMac -LPDataDir /tmp/lp-a -LPSelfTest /tmp/out-a2 -LPSelfTestRole reopen   # after solo
///     LocalPocketMac -LPDataDir /tmp/lp-m -LPSelfTest /tmp/out-m -LPSelfTestRole e2e -LPE2EDir /tmp/chan \
///         -LPDeviceName "QA Mac"     # with the iPhone app in the simulator launched with -LPE2EDir /tmp/chan
///
/// Writes `selftest.log` (one `PASS`/`FAIL`/`INFO` line per check, last line `RESULT: …`) and PNGs
/// of the screens into the output folder, then quits (`-LPStayOpen YES` keeps it running).
@MainActor
final class SelfTestRunner {
    private let out: URL
    private let env: AppEnvironment
    private var core: any LocalPocketCore { env.core }
    private var failures = 0
    private var checks = 0
    private var arrivals: [(id: String, title: String, from: String)] = []
    /// favoriteId → when `itemArrived` was seen (ms since 1970).
    private var arrivalTimes: [String: Int64] = [:]
    private var eventTask: Task<Void, Never>?
    private let defaults = UserDefaults.standard
    private lazy var role = defaults.string(forKey: "LPSelfTestRole") ?? "solo"
    private lazy var password = defaults.string(forKey: "LPTestPassword") ?? "amber-otter-\(Int.random(in: 1000...9999))-test"

    private init(out: URL, env: AppEnvironment) {
        self.out = out
        self.env = env
    }

    static func run(into dir: String, env: AppEnvironment) {
        let out = URL(fileURLWithPath: (dir as NSString).expandingTildeInPath, isDirectory: true)
        try? FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        try? FileManager.default.removeItem(at: out.appendingPathComponent("selftest.log"))
        let runner = SelfTestRunner(out: out, env: env)
        // A watchdog on another queue, in case the main thread ever blocks (e.g. a system prompt).
        let limit: Double = runner.role == "solo" || runner.role == "reopen" ? 120 : (runner.role == "e2e" ? 1800 : (runner.role == "xp" ? 3600 : 300))
        let logURL = out.appendingPathComponent("selftest.log")
        DispatchQueue.global().asyncAfter(deadline: .now() + limit) {
            if let h = try? FileHandle(forWritingTo: logURL) {
                h.seekToEndOfFile()
                h.write(Data("FAIL watchdog: still running after \(Int(limit)) s\nRESULT: FAIL\n".utf8))
                try? h.close()
            }
            _exit(2)
        }
        Task { await runner.main() }
    }

    // MARK: Reporting

    private func log(_ line: String) {
        print("[selftest] \(line)")
        let url = out.appendingPathComponent("selftest.log")
        let data = Data((line + "\n").utf8)
        if let h = try? FileHandle(forWritingTo: url) {
            h.seekToEndOfFile(); h.write(data); try? h.close()
        } else {
            try? data.write(to: url)
        }
    }

    private func check(_ name: String, _ ok: Bool, _ detail: @autoclosure () -> String = "") {
        checks += 1
        if !ok { failures += 1 }
        let d = detail()
        log("\(ok ? "PASS" : "FAIL") \(name)\(d.isEmpty ? "" : " — \(d)")")
    }

    private func info(_ s: String) { log("INFO \(s)") }

    /// Polls `cond` every 200 ms until it is true or `seconds` pass. Returns the final value.
    private func wait(_ seconds: Double, _ cond: () async -> Bool) async -> Bool {
        let end = Date().addingTimeInterval(seconds)
        while Date() < end {
            if await cond() { return true }
            try? await Task.sleep(for: .milliseconds(200))
        }
        return await cond()
    }

    private func pause(_ seconds: Double) async { try? await Task.sleep(for: .seconds(seconds)) }

    // MARK: Main

    private func main() async {
        info("role \(role), device \(core.deviceName), data \(LaunchOptions.dataDirectory.path), core \(type(of: core))")
        check("real core in an isolated folder", core is RustCore && LaunchOptions.isolatedDataDirectory)
        let stream = core.events()
        eventTask = Task { [weak self] in
            for await e in stream {
                if case .itemArrived(let id, let title, let from) = e {
                    self?.arrivals.append((id, title, from))
                    self?.arrivalTimes[id] = Int64(Date().timeIntervalSince1970 * 1000)
                }
            }
        }
        await pause(1.5)
        if role == "xp" {
            // Cross-platform agent: no window (nothing takes focus from the user), no checks here.
            await xpAgent()
            log("RESULT: PASS (agent stopped)")
            eventTask?.cancel()
            NSApp.terminate(nil)
            return
        }
        env.openMainWindow()
        if let w = mainWindow {
            w.setContentSize(NSSize(width: 1180, height: 740))
            w.center()
        }
        switch role {
        case "host": await host()
        case "join": await join()
        case "reopen": await reopen()
        case "e2e": await crossDevice()
        case "images": await historyImages()
        default: await solo()
        }
        log("RESULT: \(failures == 0 ? "PASS" : "FAIL") (\(checks) checks, \(failures) failed)")
        eventTask?.cancel()
        if !defaults.bool(forKey: "LPStayOpen") { NSApp.terminate(nil) }
    }

    /// `-LPSelfTestRole xp -LPXPDir <folder>`: runs `XPAgent` (LocalPocketKit) on this app's core and
    /// models until the conductor sends `quit` (scripts/xp/, docs/agents/cross-platform-qa.md).
    private func xpAgent() async {
        let dir = URL(fileURLWithPath: defaults.string(forKey: "LPXPDir") ?? out.appendingPathComponent("xp").path, isDirectory: true)
        final class Flag { var quit = false }
        let flag = Flag()
        let env = self.env
        let agent = XPAgent(dir: dir, core: core, platform: "mac", onChange: {
            await env.refreshAll()
            await env.library.reload()
        }, extra: { op, _ in
            switch op {
            case "kinds":
                // How the Mac app shows each member's kind (Devices rows): name, SF Symbol, symbol exists.
                await env.refreshAll()
                return env.status.group.members.map { m in
                    ["id": m.id, "kind": m.kind.rawValue, "kindName": m.kind.displayName, "symbol": m.kind.symbol,
                     "symbolExists": NSImage(systemSymbolName: m.kind.symbol, accessibilityDescription: nil) != nil,
                     "line": Fmt.memberLine(m)] as [String: Any]
                }
            case "pasteboard":
                return ["name": env.clipboard.pasteboardName, "general": env.clipboard.pasteboardName == NSPasteboard.general.name.rawValue]
            default:
                return nil
            }
        })
        agent.onQuit = { flag.quit = true }
        agent.start()
        info("xp agent on \(dir.path)")
        while !flag.quit { await pause(0.3) }
        await pause(0.5)
        agent.stop()
    }

    private var mainWindow: NSWindow? { NSApp.windows.first { $0.identifier?.rawValue == WindowID.main } }

    private func snap(_ name: String, _ item: SidebarItem, select: String? = nil, dark: Bool = false) async {
        NSApp.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
        NSApp.activate(ignoringOtherApps: true)
        mainWindow?.orderFrontRegardless()
        env.library.sidebar = item
        await pause(0.5)
        if let select { env.library.selection = [select] }
        await pause(1.2)
        guard let w = mainWindow else { info("no window for \(name)"); return }
        w.contentView?.layoutSubtreeIfNeeded()
        w.displayIfNeeded()
        await SnapshotRunner.capture(w, env: env, to: out.appendingPathComponent("\(name).png"))
        info("snapshot \(name).png")
    }

    // MARK: Solo: one Mac, every feature on the real core

    /// The apps no longer ask for a password; the self-test sets a known one through the core so
    /// the two-process run can join with it.
    private func createGroupForTest() async -> String? {
        do {
            try await core.createGroup(password: password, personName: nil)
            await env.devices.refresh()
            return nil
        } catch { return (error as? LocalizedError)?.errorDescription ?? "\(error)" }
    }

    private func joinForTest(_ endpoint: PeerEndpoint, password: String, as joinAs: JoinAs) async -> String? {
        do {
            try await core.join(endpoint: endpoint, password: password, as: joinAs)
            await env.devices.refresh()
            return nil
        } catch { return (error as? LocalizedError)?.errorDescription ?? "\(error)" }
    }

    private func solo() async {
        // Fresh library: no group yet, the Devices screen offers "Create your sync group".
        let fresh = try? await core.groupState()
        check("fresh library has no group", fresh?.hasGroup == false && fresh?.removedFromGroup == false)
        check("fresh library lists this Mac", fresh?.members.count == 1 && fresh?.members.first?.isThisDevice == true)
        let s0 = await core.syncStatus()
        check("fresh sync phase is noGroup", s0.phase == .noGroup, "\(s0.phase)")
        await snap("01-devices-fresh", .devices)

        // Group
        let err = await createGroupForTest()
        check("create group", err == nil, err ?? "")
        let g = try? await core.groupState()
        check("group exists with a short code", g?.hasGroup == true && !(g?.shortCode ?? "").isEmpty, "code \(g?.shortCode ?? "nil")")
        let disc = await core.discoveryInfo()
        check("discovery info has a port", (disc?.port ?? 0) > 0, "port \(disc?.port ?? 0), txt keys \(disc?.txt.keys.sorted() ?? [])")
        await env.devices.refresh()
        check("manual address shown", !env.devices.manualAddresses.isEmpty, env.devices.manualAddresses.joined(separator: ", "))
        let advertised = await wait(5) { self.env.sync?.advertised != nil }
        check("Bonjour advertisement running", advertised, "browser \(String(describing: env.sync?.browserState))")
        let revealed = try? await core.revealPassword()
        check("password can be shown on the device where it was typed", revealed == password)

        // Favorites
        let note = await env.library.createText(title: "Meeting notes", body: "Meeting with Northwind at 3pm about the spring catalog.", collectionId: nil)
        check("add a text favorite", note != nil)
        let zh = await env.library.createText(title: "会议纪要", body: "周三下午两点和客户开会，讨论春季目录。", collectionId: nil)
        check("add a Chinese favorite", zh != nil)
        let code = await env.library.createText(title: "", body: "git push origin main", collectionId: nil)
        let codeKind = try? await core.favorite(id: code ?? "").summary.kind
        check("command detected as code", codeKind == .code, "\(String(describing: codeKind))")
        let counts = try? await core.counts()
        check("counts: 3 favorites, 3 unsorted", counts?.all == 3 && counts?.unsorted == 3, "\(String(describing: counts))")

        // Search (English + Chinese two characters)
        env.library.sidebar = .all
        func searchIds(_ q: String) async -> [String] {
            env.library.search = q
            await env.library.reload()
            return env.library.items.map(\.id)
        }
        check("search English", await searchIds("northwind") == [note ?? "-"])
        check("search Chinese 2 characters (会议)", await searchIds("会议") == [zh ?? "-"])
        check("search Chinese in body (春季)", await searchIds("春季") == [zh ?? "-"])
        check("search no match", await searchIds("zebra-not-here").isEmpty)
        _ = await searchIds("")

        // Collections and Unsorted (unsortedOnly + counts)
        let cid = try? await core.createCollection(name: "Sales kit", parentId: nil)
        if let cid, let note { await env.library.move(ids: [note], to: cid) }
        await env.library.refreshCounts()
        check("sidebar counts from counts()", env.library.allCount == 3 && env.library.unsortedCount == 2
              && env.library.collectionCounts[cid ?? ""] == 1, "all \(env.library.allCount) unsorted \(env.library.unsortedCount)")
        env.library.sidebar = .unsorted
        await env.library.reload()
        check("Unsorted lists only favorites without a collection",
              Set(env.library.items.map(\.id)) == Set([zh, code].compactMap { $0 }))
        env.library.sidebar = .all
        await env.library.reload()

        // Import an image and a text file: ThumbnailService makes thumbnails
        let work = LaunchOptions.dataDirectory.deletingLastPathComponent().appendingPathComponent("selftest-files-\(UUID().uuidString.prefix(6))")
        try? FileManager.default.createDirectory(at: work, withIntermediateDirectories: true)
        let png = work.appendingPathComponent("Spring catalog cover.png")
        check("make a test image", Self.writeTestPNG(to: png, width: 1600, height: 900))
        await env.library.importFiles([png])
        let imageId = env.library.selection.first
        let imageSummary = env.library.items.first { $0.id == imageId }
        check("import image", imageSummary?.kind == .image, imageSummary?.subtitle ?? "missing")
        let txt = work.appendingPathComponent("Price list.txt")
        try? String(repeating: "Item, price\nTeacup, 12\nKite, 30\n", count: 40).write(to: txt, atomically: true, encoding: .utf8)
        await env.library.importFiles([txt])
        let textFileId = env.library.selection.first
        await (core as? RustCore)?.waitForThumbnails()
        for (label, id) in [("image", imageId), ("text file", textFileId)] {
            var thumbURL: URL?
            _ = await wait(15) {
                let all = (try? await self.core.favorites(FavoriteQuery(limit: 50))) ?? []
                thumbURL = all.first { $0.id == id }?.thumbnailURL
                return thumbURL != nil
            }
            let img = thumbURL.flatMap { ImageLoader.decode($0, maxPixel: 4096) }
            check("thumbnail for imported \(label)", img != nil && max(img?.width ?? 0, img?.height ?? 0) <= 512,
                  "\(img.map { "\($0.width)×\($0.height) JPEG, no extension: \(thumbURL?.pathExtension.isEmpty ?? false)" } ?? "none")")
        }
        await env.library.reload()
        let rowThumb = env.library.items.first { $0.id == imageId }?.thumbnailURL
        let rowImage = await rowThumb.asyncMap { await ImageLoader.shared.image(at: $0) }
        check("list row loads the thumbnail", rowImage != nil)
        if let imageId, let d = try? await core.favorite(id: imageId) {
            check("imported file keeps its name", d.fileURL?.lastPathComponent == "Spring catalog cover.png" && d.fileURL.map { FileManager.default.fileExists(atPath: $0.path) } == true,
                  d.fileURL?.lastPathComponent ?? "nil")
            check("detail delivery line (localized code)", d.deliveries.first?.code == .savedHere, d.deliveries.map { "\($0.code)" }.joined(separator: ","))
        }
        let again = try? await core.importFile(at: png, title: nil, collectionId: nil)
        check("same bytes again: already-saved hint", again?.alreadyIn != nil, again?.alreadyIn ?? "nil")
        if let dupId = again?.favoriteId, dupId != imageId { try? await core.delete(ids: [dupId]); try? await core.purge(ids: [dupId]) }
        await snap("02-favorites-image", .all, select: imageId)

        // Delete → Recently deleted → restore
        if let zh {
            // Same core call as the confirmation dialog's Delete button (the dialog itself is not
            // presented here: a sheet animating while the app is in the background spoils snapshots).
            env.library.selection = [zh]
            try? await core.delete(ids: [zh])
            env.library.selection = []
            let trash = (try? await core.trash()) ?? []
            check("delete moves to Recently deleted", trash.contains { $0.id == zh } && trash.first?.daysLeft ?? 0 >= 29)
            await env.library.reload()
            check("deleted favorite left the list", !env.library.items.contains { $0.id == zh })
            await snap("03-recently-deleted", .trash)
            await env.library.restore(ids: [zh])
            let trash2 = (try? await core.trash()) ?? []
            let back = ((try? await core.favorites(FavoriteQuery(limit: 50))) ?? []).contains { $0.id == zh }
            check("restore brings it back", trash2.isEmpty && back)
        }

        // History: a string put on the general pasteboard is recorded by the monitor
        env.clipboard.assumeConsent = true
        env.clipboard.updateAccess()
        check("clipboard monitor running", env.clipboard.access == .running, "\(env.clipboard.access)")
        let marker = "FaveShare self-test \(UUID().uuidString.prefix(8))"
        DebugPasteboard.putText(marker)
        let recorded = await wait(5) { ((try? await self.core.history(search: marker)) ?? []).count == 1 }
        check("History records a copied string", recorded)
        DebugPasteboard.putText("复制测试：明天上午十点发货")
        let recordedZh = await wait(5) { !((try? await self.core.history(search: "复制")) ?? []).isEmpty }
        check("History records Chinese text, 2-char search", recordedZh)
        await env.history.refresh()
        let before = (try? await core.history(search: ""))?.count ?? 0
        if let clip = (try? await core.history(search: marker))?.first {
            await env.history.copy(clip)
            check("History copy again puts the text back", NSPasteboard.general.string(forType: .string) == marker)
            await pause(1.2)
            let after = (try? await core.history(search: ""))?.count ?? 0
            check("own copy is not recorded again", after == before, "\(before) → \(after)")
        }

        // History: a file copied "in Finder" is kept as a bookmark; starring copies it
        let fileName = "Bookmark test \(UUID().uuidString.prefix(4)).txt"
        let fileBody = "Hello from a file copied in Finder.\n"
        let fileURL = DebugPasteboard.putTestFile(name: fileName, contents: fileBody)
        var fileClip: HistoryClip?
        _ = await wait(5) {
            fileClip = ((try? await self.core.history(search: "")) ?? []).first { $0.kind == .file && $0.text == fileName }
            return fileClip != nil
        }
        check("History records a Finder file", fileClip != nil)
        if !BuildFlavor.fullFileAccess, let c = fileClip {
            // App Store build (TC44): only the name is kept; starring asks for the file.
            check("App Store: name only", c.nameOnly && env.history.needsFilePick(c), "\(c.storedAs) nameOnly=\(c.nameOnly)")
            let content = try? await core.clipContent(id: c.id)
            check("App Store: name-only clip can't be copied again", content == .unavailable, "\(String(describing: content))")
            info("row subtitle: \(HistoryModel.subtitle(c))")
        } else if let c = fileClip, let fileURL {
            check("stored as a reference", c.storedAs == "Reference only · 0 bytes copied" && !c.nameOnly && HistoryModel.subtitle(c).hasSuffix(CoreText.storedReference),
                  "\(c.storedAs) nameOnly=\(c.nameOnly)")
            info("row subtitle: \(HistoryModel.subtitle(c))")
            // The bookmark follows a rename.
            let renamed = fileURL.deletingLastPathComponent().appendingPathComponent("Renamed " + fileName)
            try? FileManager.default.moveItem(at: fileURL, to: renamed)
            let content = try? await core.clipContent(id: c.id)
            if case .file(let u)? = content {
                check("bookmark resolves after the file is renamed", u.lastPathComponent == renamed.lastPathComponent, u.lastPathComponent)
            } else {
                check("bookmark resolves after the file is renamed", false, "\(String(describing: content))")
            }
            await env.history.copy(c)
            let pbFile = NSPasteboard.general.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL]
            check("History copy again puts the file back", pbFile?.first?.lastPathComponent == renamed.lastPathComponent)
            await env.history.star(c)
            let starred = ((try? await core.history(search: "")) ?? []).first { $0.id == c.id }
            check("star saves the file clip", starred?.favorited == true)
            let fav = ((try? await core.favorites(FavoriteQuery(text: "Bookmark test", limit: 10))) ?? []).first
            let detail = try? await core.favorite(id: fav?.id ?? "")
            let bytes = detail?.fileURL.flatMap { try? String(contentsOf: $0, encoding: .utf8) }
            check("starred favorite opens with the file's bytes", bytes == fileBody, detail?.fileURL?.lastPathComponent ?? "no file")
            // The favorite is a full copy: deleting the original does not matter.
            try? FileManager.default.removeItem(at: renamed)
            let still = detail?.fileURL.map { FileManager.default.fileExists(atPath: $0.path) } ?? false
            check("favorite survives deleting the original", still)
            let gone = try? await core.clipContent(id: c.id)
            check("History clip reports the original is gone", gone == .unavailable, "\(String(describing: gone))")
        }
        await snap("04-history", .history)

        // Quick panel: search, Enter copies
        if let panel = env.quickPanel, let note {
            panel.keepOpenForTesting = true
            panel.show()
            env.quick.query = "northwind"
            let found = await wait(3) { self.env.quick.selected?.id == note }
            check("quick panel finds the favorite", found)
            await pause(0.4)
            SnapshotRunner.captureQuickPanel(to: out.appendingPathComponent("05-quickpanel.png"))
            NSPasteboard.general.clearContents()
            if let ev = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                         windowNumber: panel.window.windowNumber, context: nil, characters: "\r",
                                         charactersIgnoringModifiers: "\r", isARepeat: false, keyCode: 36) {
                NSApp.sendEvent(ev)
            }
            var copied = await wait(3) { NSPasteboard.general.string(forType: .string)?.contains("Northwind") == true }
            if !copied, let item = env.quick.selected {
                info("Enter key event did not reach the panel; picking directly")
                panel.pick(item)
                copied = await wait(3) { NSPasteboard.general.string(forType: .string)?.contains("Northwind") == true }
            }
            check("quick panel Enter copies the favorite", copied)
            panel.keepOpenForTesting = false
            panel.hide()
        }

        await snap("06-devices-group", .devices)
        await snap("07-favorites-dark", .all, select: imageId, dark: true)
        NSApp.appearance = nil
        try? FileManager.default.removeItem(at: work)
    }

    // MARK: History images (temporary copies and thumbnails)

    /// Image files and raw image data put on the general pasteboard the way other apps do.
    /// `-LPUserFolder <dir>`: a folder outside temp/cache places that stands in for Desktop.
    private func historyImages() async {
        let fm = FileManager.default
        NSApp.activate(ignoringOtherApps: true)
        env.clipboard.assumeConsent = true
        env.clipboard.updateAccess()
        check("clipboard monitor running", env.clipboard.access == .running, "\(env.clipboard.access)")
        let tag = String(UUID().uuidString.prefix(6))
        let tmpDir = fm.temporaryDirectory.appendingPathComponent("LocalPocket-ImgTest-\(tag)", isDirectory: true)
        let containerTmp = out.appendingPathComponent("fake-home/Library/Containers/com.apple.Preview/Data/tmp", isDirectory: true)
        let userDir = URL(fileURLWithPath: defaults.string(forKey: "LPUserFolder") ?? out.appendingPathComponent("UserFolder").path, isDirectory: true)
        for d in [tmpDir, containerTmp, userDir] { try? fm.createDirectory(at: d, withIntermediateDirectories: true) }
        defer { try? fm.removeItem(at: tmpDir); try? fm.removeItem(at: out.appendingPathComponent("fake-home")) }

        check("path rules: temp folder is temporary", TemporaryImages.isTemporary(tmpDir.appendingPathComponent("a.png")))
        check("path rules: app container is temporary", TemporaryImages.isTemporary(containerTmp.appendingPathComponent("a.png")))
        check("path rules: user folder is not temporary", !TemporaryImages.isTemporary(userDir.appendingPathComponent("a.png")), userDir.path)
        check("path rules: Desktop/Documents/Downloads/iCloud/volumes are not temporary",
              ["~/Desktop/a.png", "~/Documents/a.png", "~/Downloads/a.png", "~/Pictures/a.png",
               "~/Library/Mobile Documents/com~apple~CloudDocs/a.png", "/Volumes/USB/a.png"]
                .allSatisfy { !TemporaryImages.isTemporary(URL(fileURLWithPath: ($0 as NSString).expandingTildeInPath)) })
        check("path rules: caches, Application Support, group containers, /tmp are temporary",
              ["~/Library/Caches/com.example/a.jpg", "~/Library/Application Support/OpenCorp-ER/OpenIMData/1/imageCache/a.png", "~/Library/Group Containers/5A4RE8SF68.com.tencent.xinWeChat/a.jpg",
               "/tmp/a.png", "/var/folders/ab/cd/T/a.png"]
                .allSatisfy { TemporaryImages.isTemporary(URL(fileURLWithPath: ($0 as NSString).expandingTildeInPath)) })
        check("group container names its app id",
              TemporaryImages.candidateBundleIds(in: URL(fileURLWithPath: "/Users/x/Library/Group Containers/5A4RE8SF68.com.tencent.xinWeChat/a.jpg")).first == "com.tencent.xinWeChat")

        func ids() async -> Set<String> { Set(((try? await core.history(search: "")) ?? []).map(\.id)) }
        func newClip(after known: Set<String>, _ seconds: Double = 6) async -> HistoryClip? {
            var found: HistoryClip?
            _ = await wait(seconds) {
                found = ((try? await self.core.history(search: "")) ?? []).first { !known.contains($0.id) }
                return found != nil
            }
            return found
        }
        func cachedPath(_ c: HistoryClip) async -> URL? {
            if case .file(let u)? = try? await core.clipContent(id: c.id) { return u }
            return nil
        }
        // The stored-as wording is localized; compare with the catalog's form.
        let cachedPrefix = CoreText.storedCachedCopy("§").components(separatedBy: "§").first ?? "Temporary copy"
        func isCachedCopy(_ c: HistoryClip?) -> Bool { c?.kind == .image && c?.storedAs.hasPrefix(cachedPrefix) == true }
        func thumb(_ c: HistoryClip, _ px: Int = HistoryThumbnails.rowPixels) async -> NSImage? {
            await HistoryThumbnails.shared.thumbnail(for: c, core: core, maxPixel: px)
        }

        // A. Image file in the temporary folder (chat-app style) → temporary copy.
        let tmpImage = tmpDir.appendingPathComponent("msg_picture_\(tag).png")
        _ = Self.writeTestPNG(to: tmpImage, width: 1200, height: 800)
        let tmpSha = Self.sha256(of: tmpImage)
        let tmpSize = (try? fm.attributesOfItem(atPath: tmpImage.path)[.size] as? NSNumber)?.int64Value ?? 0
        var known = await ids()
        DebugPasteboard.putFiles([tmpImage])
        let a = await newClip(after: known)
        check("temp image recorded as an image", a?.kind == .image, "\(String(describing: a?.kind))")
        check("temp image kept as a temporary copy", isCachedCopy(a), a?.storedAs ?? "nil")
        info("temp image row: \(a.map { HistoryModel.subtitle($0) } ?? "nil")")
        if let a {
            let p = await cachedPath(a)
            check("temp copy lives in history-cache with the same bytes",
                  p?.path.contains("/history-cache/") == true && p.flatMap { Self.sha256(of: $0) } == tmpSha,
                  "\(p?.lastPathComponent ?? "nil"), \(tmpSize) bytes")
            let t = await thumb(a)
            check("temp copy has a row thumbnail", t != nil, t.map { "\(Int($0.size.width))×\(Int($0.size.height))" } ?? "nil")
            let big = await thumb(a, HistoryThumbnails.previewPixels)
            check("temp copy has a preview", (big?.size.width ?? 0) > (t?.size.width ?? 0), big.map { "\(Int($0.size.width))×\(Int($0.size.height))" } ?? "nil")
        }

        // B. Image inside another app's container → temporary copy, attributed to that app.
        let contImage = containerTmp.appendingPathComponent("15BD7A34-\(tag)_1_105_c.jpeg")
        if let rep = NSBitmapImageRep(data: (try? Data(contentsOf: tmpImage)) ?? Data()),
           let jpeg = rep.representation(using: .jpeg, properties: [.compressionFactor: 0.8]) {
            try? jpeg.write(to: contImage)
        }
        known = await ids()
        DebugPasteboard.putFiles([contImage])
        let b = await newClip(after: known)
        check("container image kept as a temporary copy", isCachedCopy(b), b?.storedAs ?? "nil")
        if TemporaryImages.shouldAttributeToOwner(frontmostBundleId: NSWorkspace.shared.frontmostApplication?.bundleIdentifier) {
            let expected = TemporaryImages.owningAppName(for: contImage)
            check("container image attributed to the container's app (Preview)", expected != nil && b?.sourceApp == expected, b?.sourceApp ?? "nil")
        } else {
            info("another app is in front; source stays \(b?.sourceApp ?? "nil")")
        }
        if let b { check("container copy has a thumbnail", await thumb(b) != nil) }

        // C. Image in a user folder → reference (0 bytes copied), still with a thumbnail.
        let userImage = userDir.appendingPathComponent("Holiday \(tag).png")
        _ = Self.writeTestPNG(to: userImage, width: 900, height: 600)
        known = await ids()
        DebugPasteboard.putFiles([userImage])
        let c = await newClip(after: known)
        check("user-folder image stays a reference", c?.kind == .image && c?.storedAs == CoreText.storedReference, c?.storedAs ?? "nil")
        if let c { check("user-folder reference has a thumbnail", await thumb(c) != nil) }

        // D. Raw image data (screenshot to clipboard) → temporary copy.
        let shot = tmpDir.appendingPathComponent("shot.png")
        _ = Self.writeTestPNG(to: shot, width: 1440, height: 900)
        let shotData = (try? Data(contentsOf: shot)) ?? Data()
        known = await ids()
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setData(shotData, forType: .png)
        let d = await newClip(after: known)
        check("raw image data kept as a temporary copy", isCachedCopy(d), d?.storedAs ?? "nil")
        if let d { check("raw image data has a thumbnail", await thumb(d) != nil) }

        // E. Unreadable temp file + image data on the pasteboard → the pasteboard's data is kept.
        let locked = tmpDir.appendingPathComponent("locked_\(tag).png")
        _ = Self.writeTestPNG(to: locked, width: 300, height: 300)
        try? fm.setAttributes([.posixPermissions: 0], ofItemAtPath: locked.path)
        let pbFile = tmpDir.appendingPathComponent("pasteboard.png")
        _ = Self.writeTestPNG(to: pbFile, width: 640, height: 400)
        let pbImage = (try? Data(contentsOf: pbFile)) ?? Data()  // differs from the locked file's bytes
        let item = NSPasteboardItem()
        item.setString(locked.absoluteString, forType: .fileURL)
        item.setData(pbImage, forType: .png)
        known = await ids()
        NSPasteboard.general.clearContents()
        NSPasteboard.general.writeObjects([item])
        let e = await newClip(after: known)
        var eBytesMatch = false
        if let e, let p = await cachedPath(e) { eBytesMatch = (try? Data(contentsOf: p)) == pbImage }
        check("unreadable temp file falls back to the pasteboard image", isCachedCopy(e) && eBytesMatch, e?.storedAs ?? "nil")
        try? fm.setAttributes([.posixPermissions: 0o644], ofItemAtPath: locked.path)

        // F. A temp image over the 50 MB cap keeps the reference.
        let huge = tmpDir.appendingPathComponent("huge_\(tag).tiff")
        _ = Self.writeTestTIFF(to: huge, width: 4000, height: 3600)
        let hugeSize = (try? fm.attributesOfItem(atPath: huge.path)[.size] as? NSNumber)?.int64Value ?? 0
        known = await ids()
        DebugPasteboard.putFiles([huge])
        let f = await newClip(after: known, 10)
        check("temp image over 50 MB stays a reference", hugeSize > TemporaryImages.maxCachedBytes && f?.storedAs == CoreText.storedReference,
              "\(Fmt.bytes(hugeSize)) → \(f?.storedAs ?? "nil")")
        try? fm.removeItem(at: huge)

        // G. The temp source disappears; the cached clip can still be starred into Favorites.
        try? fm.removeItem(at: tmpImage)
        if let a {
            let content = try? await core.clipContent(id: a.id)
            check("cached clip still available after the source is deleted", { if case .file = content { return true }; return false }())
            await env.history.star(a)
            let starred = ((try? await core.history(search: "")) ?? []).first { $0.id == a.id }
            check("star saves the cached image", starred?.favorited == true)
            let favs = (try? await core.favorites(FavoriteQuery(limit: 20))) ?? []
            var favSha: String?
            for s in favs where s.kind == .image {
                if let u = (try? await core.favorite(id: s.id))?.fileURL, let h = Self.sha256(of: u), h == tmpSha { favSha = h }
            }
            check("favorite holds the original image bytes", favSha != nil && favSha == tmpSha)
        }

        // Screens: History with an image selected (preview in the right column).
        await env.history.refresh()
        if let sel = b?.id ?? a?.id { env.history.selection = [sel] }
        await snap("history-images-light", .history)
        await snap("history-images-dark", .history, dark: true)
        NSApp.appearance = nil
        try? fm.removeItem(at: userImage)
    }

    /// Second launch on the same folder: the library, group and secrets persist.
    private func reopen() async {
        let g = try? await core.groupState()
        check("group persists across launches", g?.hasGroup == true)
        let c = try? await core.counts()
        check("favorites persist across launches", (c?.all ?? 0) >= 5, "\(String(describing: c))")
        let pw = try? await core.revealPassword()
        check("secrets persist (file secret store)", pw != nil)
        await env.library.reload()
        let withThumb = env.library.items.filter { $0.thumbnailURL != nil }.count
        check("thumbnails persist", withThumb >= 2, "\(withThumb)")
        // Clean screenshots of the persisted library (a fresh process, no dialogs or toasts).
        let image = env.library.items.first { $0.kind == .image }?.id
        await snap("reopen-favorites", .all, select: image)
        await snap("reopen-history", .history)
        await snap("reopen-devices", .devices)
        await snap("reopen-favorites-dark", .all, select: image, dark: true)
        NSApp.appearance = nil
    }

    // MARK: Two processes on one Mac

    /// Deterministic file both sides can rebuild to compare bytes.
    static func sharedFileContents() -> String {
        (0..<400).map { "Row \($0): teacup \($0 * 7 % 97), kite \($0 * 13 % 89)\n" }.joined()
    }

    private func host() async {
        let err = await createGroupForTest()
        check("host: create group", err == nil, err ?? "")
        let disc = await core.discoveryInfo()
        let g = try? await core.groupState()
        check("host: listening", (disc?.port ?? 0) > 0, "port \(disc?.port ?? 0) code \(g?.shortCode ?? "-")")
        let note = await env.library.createText(title: "From Mac 1", body: "Hello from the first Mac. 你好！", collectionId: nil)
        let work = out.appendingPathComponent("files", isDirectory: true)
        try? FileManager.default.createDirectory(at: work, withIntermediateDirectories: true)
        let file = work.appendingPathComponent("Shared price list.txt")
        try? Self.sharedFileContents().write(to: file, atomically: true, encoding: .utf8)
        await env.library.importFiles([file])
        check("host: note and file saved", note != nil && env.library.items.contains { $0.title == "Shared price list.txt" })
        // The second Mac joins as another of this person's devices ("Add my device").
        let deviceCode = (try? await core.newDeviceCode()) ?? ""
        let infoJSON: [String: Any] = ["port": Int(disc?.port ?? 0), "instance": disc?.instanceName ?? "", "code": g?.shortCode ?? "",
                                       "deviceCode": deviceCode]
        if let data = try? JSONSerialization.data(withJSONObject: infoJSON) {
            try? data.write(to: out.appendingPathComponent("host.json"), options: .atomic)
        }
        info("waiting for the second instance to join")
        let joined = await wait(150) { ((try? await self.core.groupState())?.members.count ?? 0) >= 2 }
        let names = (try? await core.groupState())?.members.map(\.name).joined(separator: ", ") ?? ""
        check("host: second Mac joined", joined, names)
        var arrived: FavoriteSummary?
        let got = await wait(90) {
            arrived = ((try? await self.core.favorites(FavoriteQuery(text: "From Test Mac 2", limit: 5))) ?? []).first
            return arrived != nil
        }
        check("host: note from the second Mac arrived", got)
        check("host: itemArrived event names the sender", arrivals.contains { $0.from == "Test Mac 2" || $0.from == defaults.string(forKey: "LPPeerName") },
              arrivals.map { "\($0.title) from \($0.from)" }.joined(separator: "; "))
        if let note {
            let acked = await wait(30) {
                let d = try? await self.core.favorite(id: note)
                return d?.deliveries.contains { !$0.isThisDevice && $0.code == .upToDate } == true && d?.summary.delivery == .synced
            }
            let d = try? await core.favorite(id: note)
            check("host: own note delivered (Where it lives: Up to date, badge Synced)", acked,
                  d?.deliveries.map { "\($0.deviceName): \(Fmt.deliveryLine($0))" }.joined(separator: "; ") ?? "")
        }
        await snap("host-favorites", .all, select: arrived?.id)
        await snap("host-devices", .devices)
        // Stay up until the joiner has its file (it downloads from us).
        let done = out.appendingPathComponent("join.done")
        _ = await wait(120) { FileManager.default.fileExists(atPath: done.path) }
        await pause(1)
    }

    private func join() async {
        guard let infoPath = defaults.string(forKey: "LPJoinInfo") else { check("join: -LPJoinInfo given", false); return }
        let infoURL = URL(fileURLWithPath: infoPath)
        let ready = await wait(90) { FileManager.default.fileExists(atPath: infoURL.path) }
        guard ready, let data = try? Data(contentsOf: infoURL),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let port = obj["port"] as? Int, port > 0 else { check("join: host info", false); return }
        let hostCode = obj["code"] as? String
        let deviceCode = obj["deviceCode"] as? String ?? ""
        await snap("join-devices-fresh", .devices)
        // Bonjour on the same Mac should find the host.
        var endpoint: PeerEndpoint?
        let seen = await wait(20) {
            endpoint = self.env.devices.nearby.first { $0.port == UInt16(port) }
            return endpoint != nil
        }
        check("join: Bonjour finds the first Mac", seen, "browser \(String(describing: env.sync?.browserState)), nearby \(env.devices.nearby.map { "\($0.name)@\($0.host):\($0.port) code \($0.shortCode ?? "-")" })")
        if let e = endpoint { check("join: Bonjour shows the host's short code", e.shortCode == hostCode, "\(e.shortCode ?? "nil") vs \(hostCode ?? "nil")") }
        let target = endpoint ?? PeerEndpoint(host: "127.0.0.1", port: UInt16(port), name: "127.0.0.1", kind: .mac, shortCode: nil, groupTag: nil)
        info("joining \(target.host):\(target.port)")
        let wrong = await joinForTest(target, password: "definitely-not-the-password", as: .myDevice(code: deviceCode))
        // Language-independent: the wording comes from the catalog (e.g. "4 tries left", "还能再试 4 次").
        check("join: wrong password is refused with tries left", wrong?.contains("tries left") == true || wrong?.contains(where: \.isNumber) == true, wrong ?? "nil")
        let err = await joinForTest(target, password: password, as: .myDevice(code: deviceCode))
        check("join: right password joins", err == nil, err ?? "")
        let g = try? await core.groupState()
        check("join: in the group with 2 members", g?.hasGroup == true && g?.members.count == 2, g?.members.map(\.name).joined(separator: ", ") ?? "")
        var note: FavoriteSummary?
        let gotNote = await wait(60) {
            note = ((try? await self.core.favorites(FavoriteQuery(text: "From Mac 1", limit: 5))) ?? []).first
            return note != nil
        }
        check("join: note from the first Mac arrived", gotNote)
        var file: FavoriteSummary?
        let gotFile = await wait(90) {
            file = ((try? await self.core.favorites(FavoriteQuery(limit: 50))) ?? []).first { $0.title == "Shared price list.txt" && $0.localState == .local }
            return file != nil
        }
        check("join: file from the first Mac arrived complete", gotFile)
        if let file, let url = try? await core.fileURL(favoriteId: file.id), let bytes = try? Data(contentsOf: url) {
            let expected = Data(Self.sharedFileContents().utf8)
            check("join: file bytes identical", bytes == expected && url.lastPathComponent == "Shared price list.txt",
                  "\(bytes.count) bytes, sha256 \(SHA256.hash(data: bytes).prefix(6).map { String(format: "%02x", $0) }.joined())")
        }
        let reply = await env.library.createText(title: "From Test Mac 2", body: "Hello back from the second Mac.", collectionId: nil)
        if let reply {
            let acked = await wait(30) {
                let d = try? await self.core.favorite(id: reply)
                return d?.deliveries.contains { !$0.isThisDevice && $0.code == .upToDate } == true
            }
            check("join: reply delivered to the first Mac", acked)
        }
        await snap("join-favorites", .all, select: file?.id)
        await snap("join-devices", .devices)
        try? Data().write(to: infoURL.deletingLastPathComponent().appendingPathComponent("join.done"))
    }

    // MARK: Cross-device: this Mac + the iPhone app in the simulator

    /// Folder shared with the iPhone app's `E2EAgent` (`-LPE2EDir` on both sides).
    private lazy var e2eDir = URL(fileURLWithPath: defaults.string(forKey: "LPE2EDir") ?? out.appendingPathComponent("chan").path, isDirectory: true)
    private var nextCommand = 1

    /// Runs one command on the iPhone (see `E2EAgent` in the iPhone app) and returns its `data`.
    @discardableResult
    private func phone(_ op: String, _ args: [String: Any] = [:], timeout: Double = 30) async -> Any? {
        let id = nextCommand
        nextCommand += 1
        let cmd: [String: Any] = ["id": id, "op": op, "args": args]
        guard let data = try? JSONSerialization.data(withJSONObject: cmd) else { return nil }
        let name = String(format: "cmd-%05d.json", id)
        let tmp = e2eDir.appendingPathComponent(".\(name).tmp")
        try? data.write(to: tmp)
        try? FileManager.default.moveItem(at: tmp, to: e2eDir.appendingPathComponent(name))
        let resURL = e2eDir.appendingPathComponent("res-\(id).json")
        let end = Date().addingTimeInterval(timeout)
        while Date() < end {
            if let d = try? Data(contentsOf: resURL), let obj = try? JSONSerialization.jsonObject(with: d) as? [String: Any] {
                try? FileManager.default.removeItem(at: resURL)
                try? FileManager.default.removeItem(at: e2eDir.appendingPathComponent(name))
                if obj["ok"] as? Bool == true { return obj["data"] }
                info("phone \(op) failed: \(obj["error"] ?? "?")")
                return nil
            }
            try? await Task.sleep(for: .milliseconds(50))
        }
        info("phone \(op): no answer in \(Int(timeout)) s")
        return nil
    }

    private func phoneDict(_ op: String, _ args: [String: Any] = [:]) async -> [String: Any] {
        (await phone(op, args) as? [String: Any]) ?? [:]
    }

    private func phoneFind(_ text: String) async -> [[String: Any]] {
        (await phone("find", ["text": text]) as? [[String: Any]]) ?? []
    }

    /// Polls the iPhone until `cond` holds for one of the favorites matching `text`.
    private func waitPhoneItem(_ text: String, _ seconds: Double, _ cond: @escaping ([String: Any]) -> Bool) async -> [String: Any]? {
        var hit: [String: Any]?
        _ = await wait(seconds) {
            hit = await self.phoneFind(text).first(where: cond)
            return hit != nil
        }
        return hit
    }

    /// Screenshot of the simulator (the iPhone app as the user sees it).
    private func phoneShot(_ name: String) async {
        let url = out.appendingPathComponent("\(name).png")
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/usr/bin/xcrun")
        p.arguments = ["simctl", "io", defaults.string(forKey: "LPSimulator") ?? "booted", "screenshot", "--type=png", url.path]
        p.standardOutput = FileHandle.nullDevice
        p.standardError = FileHandle.nullDevice
        do {
            try p.run()
            p.waitUntilExit()
            info("snapshot \(name).png (iPhone)")
        } catch { info("simctl screenshot failed: \(error)") }
    }

    private static func ms(_ d: TimeInterval) -> Int { Int(d * 1000) }
    private static func nowMs() -> Int64 { Int64(Date().timeIntervalSince1970 * 1000) }

    private static func sha256(of url: URL) -> String? {
        guard let d = try? Data(contentsOf: url, options: .mappedIfSafe) else { return nil }
        return SHA256.hash(data: d).map { String(format: "%02x", $0) }.joined()
    }

    private func crossDevice() async {
        try? FileManager.default.createDirectory(at: e2eDir, withIntermediateDirectories: true)
        let tag = String(UUID().uuidString.prefix(4)).lowercased()
        let work = out.appendingPathComponent("files", isDirectory: true)
        try? FileManager.default.createDirectory(at: work, withIntermediateDirectories: true)

        // 1. Group on the Mac; the code the iPhone must show for this Mac.
        let err = await createGroupForTest()
        check("e2e 1: create the group on the Mac", err == nil, err ?? "")
        let g0 = try? await core.groupState()
        let macCode = g0?.shortCode ?? ""
        let disc = await core.discoveryInfo()
        info("Mac code \(macCode), port \(disc?.port ?? 0), addresses \(env.devices.manualAddresses.joined(separator: ", "))")
        let deviceCode = (try? await core.newDeviceCode()) ?? ""
        try? JSONSerialization.data(withJSONObject: ["code": macCode, "port": Int(disc?.port ?? 0), "password": password,
                                                     "deviceCode": deviceCode])
            .write(to: e2eDir.appendingPathComponent("mac.json"), options: .atomic)
        await snap("e2e-mac-devices-code", .devices)

        // 2. The iPhone joins through its onboarding (driven in the simulator UI).
        info("waiting for the iPhone app (phone-ready.json) and for it to join")
        let ready = await wait(600) { FileManager.default.fileExists(atPath: self.e2eDir.appendingPathComponent("phone-ready.json").path) }
        check("e2e 2: iPhone app running with the e2e agent", ready)
        let tJoinWait = Date()
        let joined = await wait(1200) { ((try? await self.core.groupState())?.members.count ?? 0) >= 2 }
        let members = (try? await core.groupState())?.members ?? []
        check("e2e 2: iPhone joined the Mac's group", joined, members.map(\.name).joined(separator: ", ") + " after \(Int(Date().timeIntervalSince(tJoinWait))) s")
        guard joined, let phoneMember = members.first(where: { !$0.isThisDevice }) else { return }
        let ps = await phoneDict("state")
        let found = (ps["discovered"] as? [[String: Any]]) ?? []
        check("e2e 2: iPhone in the group (2 members)", ps["hasGroup"] as? Bool == true && (ps["members"] as? [Any])?.count == 2, "\(ps["members"] ?? "")")
        info("iPhone Bonjour list: \(found.map { "\($0["name"] ?? "")@\($0["host"] ?? ""):\($0["port"] ?? "") code \($0["code"] ?? "")" })")
        check("e2e 2: iPhone's Bonjour list shows this Mac's code", found.contains { $0["code"] as? String == macCode && $0["port"] as? Int == Int(disc?.port ?? 0) })
        _ = await wait(20) { ((try? await self.core.groupState())?.members.first { !$0.isThisDevice }?.online) == true }
        // The tester taps "Open FaveShare" on the iPhone ("You are in"), so later screenshots show the app.
        let opened = await wait(300) { await self.phoneDict("state")["onboarding"] as? String == "none" }
        check("e2e 2: iPhone onboarding finished (\"Open FaveShare\")", opened)

        // 3. Notes both ways (≤ 5 s).
        let phoneNote = "Pickup code \(tag) from the iPhone"
        let created = await phoneDict("createText", ["title": "", "body": phoneNote + ". Studio is open Saturday from 10am to 4pm, closed on Sunday."])
        let tSent = Date()
        var macHit: FavoriteSummary?
        let gotOnMac = await wait(15) {
            macHit = ((try? await self.core.favorites(FavoriteQuery(text: "Pickup code \(tag)", limit: 5))) ?? []).first
            return macHit != nil
        }
        let dt1 = Date().timeIntervalSince(tSent)
        check("e2e 3: note iPhone → Mac", gotOnMac, "\(Self.ms(dt1)) ms")
        check("e2e 3: note iPhone → Mac in ≤ 5 s", gotOnMac && dt1 <= 5, "\(Self.ms(dt1)) ms")
        check("e2e 3: default title ends at a word boundary", macHit.map { $0.title.hasSuffix("…") && $0.title.count <= 41 && !$0.title.contains("Satur…") } ?? false, macHit?.title ?? "")
        let phoneNoteId = created["id"] as? String ?? macHit?.id ?? ""
        let macNoteText = "Mac note \(tag): the spring catalog ships on Monday."
        let tMac = Date()
        let macNoteId = await env.library.createText(title: "Spring catalog \(tag)", body: macNoteText, collectionId: nil) ?? ""
        let onPhone = await waitPhoneItem("Spring catalog \(tag)", 15) { _ in true }
        let dt2 = Date().timeIntervalSince(tMac)
        check("e2e 3: note Mac → iPhone", onPhone != nil, "\(Self.ms(dt2)) ms (incl. ≤ 0.2 s polling)")
        check("e2e 3: note Mac → iPhone in ≤ 5 s", onPhone != nil && dt2 <= 5, "\(Self.ms(dt2)) ms")

        // 3b. Latency distribution: 5 notes each way, measured from the core's itemArrived event on the receiver.
        var toMac: [Int] = [], toPhone: [Int] = []
        for n in 1...5 {
            let body = "Latency \(tag) phone \(n)"
            let r = await phoneDict("createText", ["title": body, "body": body])
            let sentAt = r["t"] as? Int64 ?? Self.nowMs()
            let id = r["id"] as? String ?? ""
            if await wait(10, { self.arrivalTimes[id] != nil }), let at = arrivalTimes[id] { toMac.append(Int(at - sentAt)) }
            let t0 = Self.nowMs()
            let mid = await env.library.createText(title: "Latency \(tag) mac \(n)", body: "mac \(n)", collectionId: nil) ?? ""
            var at: Int64 = 0
            _ = await wait(10) {
                at = (await self.phoneDict("arrived", ["id": mid])["t"] as? Int64) ?? 0
                return at > 0
            }
            if at > 0 { toPhone.append(Int(at - t0)) }
            await pause(1)
        }
        info("latency iPhone → Mac ms: \(toMac), Mac → iPhone ms: \(toPhone)")
        check("e2e 3b: 5 notes each way, all ≤ 5 s", toMac.count == 5 && toPhone.count == 5 && (toMac + toPhone).allSatisfy { $0 <= 5000 },
              "max iPhone → Mac \(toMac.max() ?? -1) ms, Mac → iPhone \(toPhone.max() ?? -1) ms")

        // 4. Files imported on the Mac: thumbnail made on the Mac reaches the iPhone; > 20 MB stays on the Mac until Download.
        let png = work.appendingPathComponent("Shop window \(tag).png")
        _ = Self.writeTestPNG(to: png, width: 1600, height: 900)
        let big = work.appendingPathComponent("Poster \(tag).tiff")
        check("e2e 4: make a 27 MB TIFF", Self.writeTestTIFF(to: big, width: 2800, height: 2400))
        let bigSize = ((try? FileManager.default.attributesOfItem(atPath: big.path))?[.size] as? NSNumber)?.int64Value ?? 0
        await env.library.importFiles([png])
        await env.library.importFiles([big])
        await (core as? RustCore)?.waitForThumbnails()
        let macBig = ((try? await core.favorites(FavoriteQuery(text: "Poster \(tag)", limit: 5))) ?? []).first
        check("e2e 4: Mac made thumbnails", macBig?.thumbnailURL != nil, "big file \(bigSize) bytes")
        let smallOnPhone = await waitPhoneItem("Shop window \(tag)", 30) { $0["hasThumb"] as? Bool == true && $0["localState"] as? String == "local" }
        check("e2e 4: small image on the iPhone with the Mac's thumbnail, downloaded automatically", smallOnPhone != nil)
        let bigOnPhone = await waitPhoneItem("Poster \(tag)", 30) { $0["hasThumb"] as? Bool == true }
        check("e2e 4: > 20 MB file: thumbnail on the iPhone, file not downloaded", bigOnPhone?["localState"] as? String == "remote", "\(bigOnPhone ?? [:])")
        let bigId = bigOnPhone?["id"] as? String ?? macBig?.id ?? ""
        let bigDetail = await phoneDict("detail", ["id": bigId])
        let phoneLine = (bigDetail["deliveries"] as? [[String: Any]])?.first { $0["this"] as? Bool == true }?["code"] as? String
        check("e2e 4: iPhone line says it downloads when opened (\"Not on this iPhone yet\")", phoneLine == "downloadsWhenOpened", phoneLine ?? "nil")
        await phone("ui", ["detail": bigId, "dismissToast": true])
        await phoneShot("e2e-iphone-not-on-this-iphone-yet")
        let tDl = Date()
        await phone("download", ["id": bigId])
        let downloaded = await waitPhoneItem("Poster \(tag)", 90) { $0["localState"] as? String == "local" }
        check("e2e 4: Download on the iPhone", downloaded != nil, "\(Self.ms(Date().timeIntervalSince(tDl))) ms for \(bigSize) bytes")
        let pf = await phoneDict("file", ["id": bigId])
        check("e2e 4: downloaded bytes match the Mac's file", pf["sha256"] as? String == Self.sha256(of: big) && pf["name"] as? String == big.lastPathComponent,
              "\(pf["name"] ?? "-") \(pf["size"] ?? "-") bytes")
        let settled = await waitPhoneItem("Poster \(tag)", 15) { $0["delivery"] as? String == "synced" }
        let badge = await phoneFind("Poster \(tag)").first?["delivery"] as? String ?? "-"
        check("e2e 4: Mac's file shows Synced on the iPhone", settled != nil, badge)
        await phone("ui", ["tab": "favorites"])

        // 5. A photo and a file added on the iPhone arrive on the Mac (thumbnail made on the iPhone).
        let photo = e2eDir.appendingPathComponent("IMG_\(tag).png")
        _ = Self.writeTestPNG(to: photo, width: 1200, height: 1600)
        let pdfLike = e2eDir.appendingPathComponent("Receipt \(tag).txt")
        try? String(repeating: "Receipt line, 12.50\n", count: 300).write(to: pdfLike, atomically: true, encoding: .utf8)
        let tPh = Date()
        await phone("importFile", ["path": photo.path])
        await phone("importFile", ["path": pdfLike.path])
        var macPhoto: FavoriteSummary?
        let photoArrived = await wait(30) {
            macPhoto = ((try? await self.core.favorites(FavoriteQuery(text: "IMG_\(tag)", limit: 5))) ?? []).first { $0.localState == .local }
            return macPhoto != nil
        }
        check("e2e 5: photo from the iPhone on the Mac", photoArrived, "\(Self.ms(Date().timeIntervalSince(tPh))) ms")
        if let macPhoto, let u = try? await core.fileURL(favoriteId: macPhoto.id) {
            check("e2e 5: photo bytes identical, name kept", Self.sha256(of: u) == Self.sha256(of: photo) && u.lastPathComponent == photo.lastPathComponent, u.lastPathComponent)
        }
        let thumbArrived = await wait(20) {
            ((try? await self.core.favorites(FavoriteQuery(text: "IMG_\(tag)", limit: 5))) ?? []).first?.thumbnailURL != nil
        }
        check("e2e 5: iPhone-made thumbnail on the Mac", thumbArrived)
        var macFile: FavoriteSummary?
        let fileArrived = await wait(30) {
            macFile = ((try? await self.core.favorites(FavoriteQuery(text: "Receipt \(tag)", limit: 5))) ?? []).first { $0.localState == .local }
            return macFile != nil
        }
        if let macFile, let u = try? await core.fileURL(favoriteId: macFile.id) {
            check("e2e 5: file from the iPhone on the Mac, bytes identical", fileArrived && Self.sha256(of: u) == Self.sha256(of: pdfLike), u.lastPathComponent)
        } else { check("e2e 5: file from the iPhone on the Mac", false) }
        await snap("e2e-mac-from-iphone", .all, select: macPhoto?.id)

        // 6. Delete on the iPhone → Recently deleted on both → restore on the Mac.
        await phone("delete", ["id": phoneNoteId])
        let tDel = Date()
        let inMacTrash = await wait(15) { ((try? await self.core.trash()) ?? []).contains { $0.id == phoneNoteId } }
        check("e2e 6: deleted on the iPhone → Recently deleted on the Mac", inMacTrash, "\(Self.ms(Date().timeIntervalSince(tDel))) ms")
        let phoneTrash = (await phone("trash") as? [[String: Any]]) ?? []
        check("e2e 6: … and in Recently deleted on the iPhone", phoneTrash.contains { $0["id"] as? String == phoneNoteId })
        await env.library.restore(ids: [phoneNoteId])
        let restoredOnPhone = await waitPhoneItem("Pickup code \(tag)", 15) { $0["id"] as? String == phoneNoteId }
        let phoneTrash2 = (await phone("trash") as? [[String: Any]]) ?? []
        let macTrash2 = (try? await core.trash()) ?? []
        check("e2e 6: restored on the Mac → back on the iPhone, trash empty on both", restoredOnPhone != nil
              && !phoneTrash2.contains { $0["id"] as? String == phoneNoteId } && !macTrash2.contains { $0.id == phoneNoteId })

        // 7. Concurrent edits while the iPhone is off the network → conflict on both → resolve → cleared on both.
        let off = await phoneDict("network", ["allowed": false])
        check("e2e 7: iPhone network gate off", off["networkAllowed"] as? Bool == false)
        _ = await wait(10) { ((try? await self.core.groupState())?.members.first { !$0.isThisDevice }?.online) == false }
        let macEdit = "Mac edit \(tag): catalog ships Tuesday."
        let phoneEdit = "iPhone edit \(tag): catalog ships Wednesday."
        await env.library.updateBody(id: macNoteId, body: macEdit)
        await phone("updateBody", ["id": macNoteId, "body": phoneEdit])
        await pause(1)
        let on = await phoneDict("network", ["allowed": true])
        check("e2e 7: iPhone network gate on again", on["networkAllowed"] as? Bool == true)
        let tConf = Date()
        var macConflict: ConflictInfo?
        let conflictMac = await wait(30) {
            macConflict = (try? await self.core.favorite(id: macNoteId))?.conflict
            return macConflict != nil
        }
        var phoneConflict: [String: Any]?
        let conflictPhone = await wait(30) {
            phoneConflict = await self.phoneDict("detail", ["id": macNoteId])["conflict"] as? [String: Any]
            return phoneConflict != nil
        }
        check("e2e 7: conflict card on the Mac", conflictMac && Set([macConflict?.a.text, macConflict?.b.text].compactMap { $0 }) == Set([macEdit, phoneEdit]),
              "field \(macConflict?.field ?? "-") after \(Self.ms(Date().timeIntervalSince(tConf))) ms")
        check("e2e 7: conflict card on the iPhone", conflictPhone, "\(phoneConflict?["field"] ?? "-")")
        await phone("ui", ["detail": macNoteId, "dismissToast": true])
        await phoneShot("e2e-iphone-conflict")
        await snap("e2e-mac-conflict", .all, select: macNoteId)
        // Keep the iPhone's version.
        let choice: ConflictChoice = macConflict?.a.text == phoneEdit ? .a : .b
        await env.library.resolveConflict(id: macNoteId, choice: choice)
        let clearedMac = await wait(10) { (try? await self.core.favorite(id: macNoteId))?.conflict == nil }
        var phoneBody = ""
        let clearedPhone = await wait(20) {
            let d = await self.phoneDict("detail", ["id": macNoteId])
            phoneBody = d["body"] as? String ?? ""
            return d["conflict"] == nil && phoneBody == phoneEdit
        }
        let macBody = (try? await core.favorite(id: macNoteId))?.body ?? ""
        check("e2e 7: resolved on the Mac → cleared on both, same text", clearedMac && clearedPhone && macBody == phoneEdit, "Mac \"\(macBody)\" / iPhone \"\(phoneBody)\"")
        await phone("ui", ["tab": "favorites"])

        // 8. Clipboard between my devices (the iPhone joined as one of my devices, sharing on by default):
        // text both ways; a photo copied on the iPhone reaches the Mac's History with its preview, shows its
        // picture before it is downloaded, and downloads with the same bytes.
        env.clipboard.assumeConsent = true
        env.clipboard.updateAccess()
        let macClip = "Mac clipboard \(tag)"
        let phoneClip = "iPhone clipboard \(tag)"
        DebugPasteboard.putText(macClip)
        let macRecorded = await wait(5) { ((try? await self.core.history(search: macClip)) ?? []).contains { $0.fromDevice == nil } }
        await phone("recordClip", ["text": phoneClip])
        let phoneRecorded = ((await phoneDict("history", ["text": phoneClip]))["count"] as? Int ?? 0) >= 1
        check("e2e 8: History clip recorded on each device", macRecorded && phoneRecorded)
        let macGotPhone = await wait(15) { ((try? await self.core.history(search: phoneClip)) ?? []).contains { $0.fromDevice != nil } }
        check("e2e 8: text copied on the iPhone shows in the Mac's History, from the iPhone", macGotPhone)
        var phoneGotMac = false
        for _ in 0..<30 where !phoneGotMac {
            phoneGotMac = ((await phoneDict("history", ["text": macClip]))["fromOthers"] as? Int ?? 0) >= 1
            if !phoneGotMac { await pause(0.5) }
        }
        check("e2e 8: text copied on the Mac shows in the iPhone's History, from the Mac", phoneGotMac)

        let tStart = Date().addingTimeInterval(-2)
        let clipPhoto = e2eDir.appendingPathComponent("clip-photo-\(tag).png")
        _ = Self.writeTestPNG(to: clipPhoto, width: 1600, height: 1200)
        await phone("recordFile", ["path": clipPhoto.path])
        var arrived: HistoryClip?
        let gotPhoto = await wait(20) {
            arrived = ((try? await self.core.history(search: "")) ?? []).first { $0.fromDevice != nil && $0.kind == .image && $0.copiedAt > tStart }
            guard let a = arrived else { return false }
            return await self.core.clipThumbnail(id: a.id) != nil
        }
        check("e2e 8: photo copied on the iPhone in the Mac's History with its preview, not downloaded",
              gotPhoto && arrived?.receivedFile?.downloaded == false, arrived.map { HistoryModel.subtitle($0) } ?? "nil")
        if var a = arrived {
            let row = await HistoryThumbnails.shared.thumbnail(for: a, core: core, maxPixel: HistoryThumbnails.rowPixels)
            check("e2e 8: Mac History row shows the photo before download", row != nil,
                  row.map { "\(Int($0.size.width))×\(Int($0.size.height))" } ?? "kind icon")
            await env.history.download(a)
            let downloaded = await wait(20) {
                a = ((try? await self.core.history(search: "")) ?? []).first { $0.id == a.id } ?? a
                return a.receivedFile?.downloaded == true
            }
            var same = false
            if downloaded, case .file(let u)? = try? await core.clipContent(id: a.id) { same = Self.sha256(of: u) == Self.sha256(of: clipPhoto) }
            check("e2e 8: Download on the Mac: the photo is here with the same bytes", downloaded && same)
            let big = await HistoryThumbnails.shared.thumbnail(for: a, core: core, maxPixel: HistoryThumbnails.previewPixels)
            check("e2e 8: Mac large view drawn from the downloaded file", (big?.size.width ?? 0) > 240,
                  big.map { "\(Int($0.size.width))×\(Int($0.size.height))" } ?? "nil")
        }

        // With clipboard sharing off on the Mac, History stays on its device (TC09/TC27).
        await env.settings.update { $0.clipboardSync = false }
        let privateClip = "Mac clipboard \(tag) private"
        DebugPasteboard.putText(privateClip)
        _ = await wait(5) { ((try? await self.core.history(search: privateClip)) ?? []).count == 1 }
        let marker = await env.library.createText(title: "After private clip \(tag)", body: "sync round marker", collectionId: nil)
        let markerOnPhone = await waitPhoneItem("After private clip \(tag)", 15) { _ in true }
        await pause(2)
        let phoneSeesPrivate = (((await phoneDict("history", ["text": privateClip]))["count"] as? Int) ?? -1) + (await phoneFind(privateClip)).count
        check("e2e 8: sharing off → a Mac clip never reaches the iPhone (TC09/TC27)", marker != nil && markerOnPhone != nil && phoneSeesPrivate == 0,
              "iPhone sees it \(phoneSeesPrivate)×")
        await env.settings.update { $0.clipboardSync = true }

        // 9. The Mac removes the iPhone.
        env.devices.memberToRemove = phoneMember
        await env.devices.confirmRemove()
        let tRm = Date()
        var st: [String: Any] = [:]
        let removedOnPhone = await wait(20) {
            st = await self.phoneDict("state")
            return st["onboarding"] as? String == "removed"
        }
        check("e2e 9: iPhone shows \"This iPhone was removed\"", removedOnPhone, "\(Self.ms(Date().timeIntervalSince(tRm))) ms, removed=\(st["removed"] ?? "-")")
        let g9 = try? await core.groupState()
        check("e2e 9: Mac recommends a password change", g9?.passwordChangeRecommended == true && g9?.members.count == 1)
        let keptOnPhone = (await phoneFind("Spring catalog \(tag)")).count
        check("e2e 9: removed iPhone keeps its favorites", keptOnPhone == 1)
        await pause(1)
        await phoneShot("e2e-iphone-removed")
        await env.devices.refresh()
        await snap("e2e-mac-password-recommended", .devices)
        NSApp.appearance = nil
    }

    /// An uncompressed TIFF (about width × height × 4 bytes).
    static func writeTestTIFF(to url: URL, width: Int, height: Int) -> Bool {
        guard let ctx = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                                  space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return false }
        let colors = [CGColor(red: 0.1, green: 0.55, blue: 0.5, alpha: 1), CGColor(red: 0.95, green: 0.45, blue: 0.35, alpha: 1)] as CFArray
        if let g = CGGradient(colorsSpace: CGColorSpace(name: CGColorSpace.sRGB), colors: colors, locations: [0, 1]) {
            ctx.drawLinearGradient(g, start: .zero, end: CGPoint(x: width, y: height), options: [])
        }
        ctx.setFillColor(CGColor(red: 1, green: 1, blue: 1, alpha: 0.5))
        ctx.fillEllipse(in: CGRect(x: width / 4, y: height / 4, width: width / 2, height: height / 2))
        guard let img = ctx.makeImage(),
              let dest = CGImageDestinationCreateWithURL(url as CFURL, UTType.tiff.identifier as CFString, 1, nil) else { return false }
        let props: [CFString: Any] = [kCGImagePropertyTIFFDictionary: [kCGImagePropertyTIFFCompression: 1]]
        CGImageDestinationAddImage(dest, img, props as CFDictionary)
        return CGImageDestinationFinalize(dest)
    }

    // MARK: Test files

    /// A colourful PNG (gradient + circles) of the given size.
    static func writeTestPNG(to url: URL, width: Int, height: Int) -> Bool {
        guard let ctx = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                                  space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return false }
        let colors = [CGColor(red: 0.42, green: 0.32, blue: 0.95, alpha: 1), CGColor(red: 1.0, green: 0.78, blue: 0.25, alpha: 1)] as CFArray
        if let g = CGGradient(colorsSpace: CGColorSpace(name: CGColorSpace.sRGB), colors: colors, locations: [0, 1]) {
            ctx.drawLinearGradient(g, start: .zero, end: CGPoint(x: width, y: height), options: [])
        }
        ctx.setFillColor(CGColor(red: 1, green: 1, blue: 1, alpha: 0.35))
        for i in 0..<5 {
            let r = CGFloat(80 + i * 40)
            ctx.fillEllipse(in: CGRect(x: CGFloat(150 + i * 260), y: CGFloat(height) / 2 - r / 2, width: r, height: r))
        }
        guard let img = ctx.makeImage(),
              let dest = CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil) else { return false }
        CGImageDestinationAddImage(dest, img, nil)
        return CGImageDestinationFinalize(dest)
    }
}

private extension Optional {
    func asyncMap<T>(_ f: (Wrapped) async -> T?) async -> T? {
        guard let v = self else { return nil }
        return await f(v)
    }
}
#endif
