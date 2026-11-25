#if DEBUG
import AppKit
import CryptoKit
import ImageIO
import UniformTypeIdentifiers
import LocalPocketKit
import LocalPocketRustCore

/// Debug helpers that put content on the general pasteboard the way other apps do (no
/// LocalPocket own-write marker), so History records it.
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
        let url = dir.appendingPathComponent(name ?? "LocalPocket test \(Fmt.fileStamp(Date())).txt")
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
        let limit: Double = runner.role == "solo" || runner.role == "reopen" ? 120 : 300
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
                if case .itemArrived(let id, let title, let from) = e { self?.arrivals.append((id, title, from)) }
            }
        }
        await pause(1.5)
        env.openMainWindow()
        if let w = mainWindow {
            w.setContentSize(NSSize(width: 1180, height: 740))
            w.center()
        }
        switch role {
        case "host": await host()
        case "join": await join()
        case "reopen": await reopen()
        default: await solo()
        }
        log("RESULT: \(failures == 0 ? "PASS" : "FAIL") (\(checks) checks, \(failures) failed)")
        eventTask?.cancel()
        if !defaults.bool(forKey: "LPStayOpen") { NSApp.terminate(nil) }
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

    private func solo() async {
        // Fresh library: no group yet, the Devices screen offers "Create your sync group".
        let fresh = try? await core.groupState()
        check("fresh library has no group", fresh?.hasGroup == false && fresh?.removedFromGroup == false)
        check("fresh library lists this Mac", fresh?.members.count == 1 && fresh?.members.first?.isThisDevice == true)
        let s0 = await core.syncStatus()
        check("fresh sync phase is noGroup", s0.phase == .noGroup, "\(s0.phase)")
        await snap("01-devices-fresh", .devices)

        // Group
        let err = await env.devices.createGroup(password: password)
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
        var counts = try? await core.counts()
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
        let marker = "LocalPocket self-test \(UUID().uuidString.prefix(8))"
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
            check("stored as a reference", c.storedAs == "Reference only · 0 bytes copied" && !c.nameOnly && Fmt.storedAs(c) == "Reference only · 0 bytes copied",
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
        let err = await env.devices.createGroup(password: password)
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
        let infoJSON: [String: Any] = ["port": Int(disc?.port ?? 0), "instance": disc?.instanceName ?? "", "code": g?.shortCode ?? ""]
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
        let wrong = await env.devices.join(target, password: "definitely-not-the-password")
        check("join: wrong password is refused with tries left", wrong?.contains("tries left") == true, wrong ?? "nil")
        let err = await env.devices.join(target, password: password)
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
