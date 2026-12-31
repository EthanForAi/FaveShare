import XCTest
import UIKit
import LocalPocketKit
import LocalPocketInbox
import LocalPocketPlatform
import LocalPocketRustCore
import LocalPocketUI
@testable import LocalPocketiOS

/// Clipboard between my own devices on the real core, seen from the iPhone app: a Mac's copy shows
/// in the phone's History (from the Mac), an image arrives as "download on tap", downloads when asked,
/// and nothing reaches a teammate or a device that left. Also the ≤ 20 MB / > 20 MB favorite rule.
/// Real `RustCore`s on loopback, temp dirs, in-memory secrets, test-mode KDF.
@MainActor
final class RustCoreClipboardTests: XCTestCase {
    private var cores: [RustCore] = []
    private var dirs: [URL] = []

    override func tearDown() async throws {
        for c in cores { await c.shutdown() }
        cores = []
        for d in dirs { try? FileManager.default.removeItem(at: d) }
        dirs = []
    }

    private func tempDir(_ name: String) -> URL {
        let d = FileManager.default.temporaryDirectory.appendingPathComponent("lp-ios-clip-\(name)-\(UUID().uuidString)", isDirectory: true)
        dirs.append(d)
        return d
    }

    private func makeCore(_ name: String, kind: DeviceKind) throws -> RustCore {
        let c = try RustCore.make(dataDirectory: tempDir(name), deviceName: name, kind: kind, secrets: InMemorySecretStore(),
                                  options: .init(networkAllowed: true, thumbnails: false, testMode: true))
        cores.append(c)
        return c
    }

    private func modelFor(_ core: RustCore) -> AppModel {
        AppTest.model(core)   // unit-test launch options: subscription unlocked
    }

    /// Mac with a group; this phone joined as one of the Mac's devices (code), app model running.
    private func ownPair() async throws -> (mac: RustCore, phone: RustCore, model: AppModel, endpoint: PeerEndpoint) {
        let mac = try makeCore("Studio Mac", kind: .mac)
        let phone = try makeCore("iPhone", kind: .iphone)
        try await mac.createGroup(password: "harbor-maple-71", personName: "Wen")
        await AppTest.eventually("the Mac advertises", timeout: 15) { await mac.discoveryInfo() != nil }
        let discovered = await mac.discoveryInfo()
        let info = try XCTUnwrap(discovered)
        let ep = PeerEndpoint(host: "127.0.0.1", port: info.port, name: "Mac", kind: .mac, shortCode: nil, groupTag: nil)
        let model = modelFor(phone)
        await model.start()
        await model.didBecomeActive()
        try await phone.join(endpoint: ep, password: "harbor-maple-71", as: .myDevice(code: try await mac.newDeviceCode()))
        await model.finishOnboarding()
        await AppTest.eventually("Mac online", timeout: 15) { try await phone.groupState().members.contains { !$0.isThisDevice && $0.online } }
        return (mac, phone, model, ep)
    }

    private func clipsFromOthers(_ c: RustCore) async throws -> [HistoryClip] {
        try await c.history(search: "").filter { $0.fromDevice != nil }
    }

    func testMacTextCopyShowsInPhoneHistoryFromTheMac() async throws {
        // Case: the Mac copies "Gate code 4711" (clipboard sharing on, the default).
        // Expected: the phone's History gets a text clip "Gate code 4711" from "Studio Mac", with no received file;
        // the app's historyVersion moved (History reloads).
        let (mac, phone, model, _) = try await ownPair()
        let v = model.historyVersion
        _ = try await mac.recordClip(NewClip(content: .text("Gate code 4711"), sourceApp: nil))
        await AppTest.eventually("clip arrived", timeout: 15) { try await self.clipsFromOthers(phone).contains { $0.text == "Gate code 4711" } }
        let arrived = try await clipsFromOthers(phone)
        let clip = try XCTUnwrap(arrived.first { $0.text == "Gate code 4711" })
        XCTAssertEqual(clip.kind, .text)
        XCTAssertEqual(clip.fromDevice, "Studio Mac")
        XCTAssertNil(clip.receivedFile)
        XCTAssertGreaterThan(model.historyVersion, v)
        let content = try await phone.clipContent(id: clip.id)
        XCTAssertEqual(content, .text("Gate code 4711"))
    }

    private func tealPNG() throws -> Data {
        try XCTUnwrap(UIGraphicsImageRenderer(size: CGSize(width: 64, height: 64)).image { ctx in
            UIColor.systemTeal.setFill(); ctx.fill(CGRect(x: 0, y: 0, width: 64, height: 64))
        }.pngData())
    }

    func testMacImageCopyDownloadsByItselfOnThePhone() async throws {
        // Case: default settings ("Download automatically" Always); the Mac copies a PNG; nobody taps on the phone.
        // Expected: the clip arrives as an image from "Studio Mac" and downloads by itself: requested true,
        // downloaded true; clipContent is a file with the same bytes.
        let (mac, phone, _, _) = try await ownPair()
        let png = try tealPNG()
        _ = try await mac.recordClip(NewClip(content: .imageData(png, mime: "image/png"), sourceApp: nil))
        await AppTest.eventually("downloaded by itself", timeout: 15) {
            try await self.clipsFromOthers(phone).first { $0.kind == .image }?.receivedFile?.downloaded == true
        }
        let all = try await clipsFromOthers(phone)
        let clip = try XCTUnwrap(all.first { $0.kind == .image })
        XCTAssertEqual(clip.fromDevice, "Studio Mac")
        XCTAssertEqual(clip.receivedFile?.requested, true)
        guard case .file(let url) = try await phone.clipContent(id: clip.id) else { return XCTFail("file expected") }
        XCTAssertEqual(try Data(contentsOf: url), png)
    }

    func testWithNeverTheMacImageWaitsForATapThenDownloads() async throws {
        // Case: the phone's "Download automatically" is Never (0); the Mac copies a PNG; 1.5 s later the phone taps
        // Download (downloadClip).
        // Expected: the clip arrives as an image from "Studio Mac" with receivedFile requested false, downloaded false
        // (still so after 1.5 s); after downloadClip: downloaded true; clipContent is a file with the same bytes.
        let (mac, phone, _, _) = try await ownPair()
        var s = await phone.settings()
        s.phoneAutoDownloadMB = 0
        try await phone.updateSettings(s)
        let png = try tealPNG()
        _ = try await mac.recordClip(NewClip(content: .imageData(png, mime: "image/png"), sourceApp: nil))
        await AppTest.eventually("image offer", timeout: 15) { try await self.clipsFromOthers(phone).contains { $0.kind == .image } }
        try await Task.sleep(for: .milliseconds(1500))
        let listed = try await clipsFromOthers(phone)
        let offered = try XCTUnwrap(listed.first { $0.kind == .image })
        XCTAssertEqual(offered.fromDevice, "Studio Mac")
        XCTAssertEqual(offered.receivedFile?.requested, false)
        XCTAssertEqual(offered.receivedFile?.downloaded, false)
        try await phone.downloadClip(id: offered.id)
        await AppTest.eventually("downloaded", timeout: 15) {
            try await self.clipsFromOthers(phone).first { $0.id == offered.id }?.receivedFile?.downloaded == true
        }
        let content = try await phone.clipContent(id: offered.id)
        guard case .file(let url) = content else { return XCTFail("file expected") }
        XCTAssertEqual(try Data(contentsOf: url), png)
    }

    func testMacPhotoShowsItsPreviewOnThePhoneBeforeAndAfterDownload() async throws {
        // Case: the phone's "Download automatically" is Never (so the file waits); the Mac copies a 1600×1200 PNG and
        // attaches its preview the way the Mac app does (ClipThumbnails.attach, right after recording); the phone's
        // History row draws its picture; then the phone downloads it.
        // Expected: before download the row's picture is the Mac's preview (longest side ≤ 240, 4:3) and the clip is
        // not downloaded; after download the row still has a picture and the file is the same bytes.
        let (mac, phone, _, _) = try await ownPair()
        var s = await phone.settings()
        s.phoneAutoDownloadMB = 0
        try await phone.updateSettings(s)
        let png = try XCTUnwrap(UIGraphicsImageRenderer(size: CGSize(width: 1600, height: 1200), format: { let f = UIGraphicsImageRendererFormat(); f.scale = 1; return f }()).image { ctx in
            UIColor.systemOrange.setFill(); ctx.fill(CGRect(x: 0, y: 0, width: 1600, height: 1200))
        }.pngData())
        if let id = try await mac.recordClip(NewClip(content: .imageData(png, mime: "image/png"), sourceApp: nil)) {
            await ClipThumbnails.attach(clipId: id, core: mac)
        }
        var offered: HistoryClip?
        await AppTest.eventually("photo with its preview on the phone", timeout: 15) {
            offered = try await self.clipsFromOthers(phone).first { $0.kind == .image }
            if let o = offered { return await phone.clipThumbnail(id: o.id) != nil }
            return false
        }
        var c = try XCTUnwrap(offered)
        XCTAssertEqual(c.receivedFile?.downloaded, false)
        func row() async -> UIImage? {
            let id = c.id
            return await ClipThumb.picture(for: c, preview: { await phone.clipThumbnail(id: id) },
                                           file: { if case .file(let u) = (try? await phone.clipContent(id: id)) ?? .unavailable { return u }; return nil },
                                           render: { url in await ClipThumbnails.cgImage(for: url, pixels: 144).map { UIImage(cgImage: $0) } })
        }
        let beforeImage = await row()
        let before = try XCTUnwrap(beforeImage, "picture before download")
        XCTAssertLessThanOrEqual(max(before.size.width * before.scale, before.size.height * before.scale), 240)
        XCTAssertEqual(before.size.width / before.size.height, 4.0 / 3.0, accuracy: 0.05)
        try await phone.downloadClip(id: c.id)
        await AppTest.eventually("downloaded", timeout: 15) {
            c = try await self.clipsFromOthers(phone).first { $0.id == c.id } ?? c
            return c.receivedFile?.downloaded == true
        }
        let after = await row()
        XCTAssertNotNil(after)
        guard case .file(let url) = try await phone.clipContent(id: c.id) else { return XCTFail("file expected") }
        XCTAssertEqual(try Data(contentsOf: url), png)
    }

    func testClipboardSharingOffOnTheMacSendsNothing() async throws {
        // Case: the Mac turns "Share with my devices" off, copies "secret", then a favorite note is made to prove sync ran.
        // Expected: the note reaches the phone, the clip never does.
        let (mac, phone, _, _) = try await ownPair()
        var s = await mac.settings()
        s.clipboardSync = false
        try await mac.updateSettings(s)
        _ = try await mac.recordClip(NewClip(content: .text("secret"), sourceApp: nil))
        let note = try await mac.createText(title: "Marker", body: "after the clip", kind: .text, collectionId: nil)
        await AppTest.eventually("note synced", timeout: 15) { try await phone.favorites(FavoriteQuery()).contains { $0.id == note } }
        try await Task.sleep(for: .milliseconds(500))
        let clips = try await clipsFromOthers(phone)
        XCTAssertFalse(clips.contains { $0.text == "secret" })
    }

    func testClipNeverReachesATeammateInvitedByPassword() async throws {
        // Case: Anna joins the Mac's group as a new person (password); the Mac copies "for my devices"; then a
        // Team collection note is added so Anna has provably synced after the copy.
        // Expected: my phone gets the clip; Anna gets the Team note but never the clip.
        let (mac, phone, _, ep) = try await ownPair()
        let anna = try makeCore("Anna's iPhone", kind: .iphone)
        await anna.setForeground(true)
        try await anna.join(endpoint: ep, password: "harbor-maple-71", as: .newPerson(name: "Anna"))
        await AppTest.eventually("Anna online", timeout: 15) { try await anna.groupState().members.contains { !$0.isThisDevice && $0.online } }
        _ = try await mac.recordClip(NewClip(content: .text("for my devices"), sourceApp: nil))
        let team = try await mac.createCollection(name: "Family", parentId: nil)
        try await mac.setCollectionTeam(id: team, team: true)
        let note = try await mac.createText(title: "Team note", body: "hello team", kind: .text, collectionId: team)
        await AppTest.eventually("my phone got the clip", timeout: 15) { try await self.clipsFromOthers(phone).contains { $0.text == "for my devices" } }
        await AppTest.eventually("Anna got the team note", timeout: 15) { try await anna.favorites(FavoriteQuery()).contains { $0.id == note } }
        let annaClips = try await clipsFromOthers(anna)
        XCTAssertEqual(annaClips.map(\.text), [])
    }

    func testClipNotReceivedAfterThisPhoneLeft() async throws {
        // Case: the phone taps Stop syncing this iPhone (leave), then the Mac copies "after leaving".
        // Expected: the app shows the welcome screen; the clip never reaches the phone (checked 1.5 s later).
        let (mac, phone, model, _) = try await ownPair()
        try await phone.leaveGroup()
        await model.reloadGroup()
        XCTAssertEqual(model.onboarding, .welcome)
        _ = try await mac.recordClip(NewClip(content: .text("after leaving"), sourceApp: nil))
        try await Task.sleep(for: .milliseconds(1500))
        let clips = try await clipsFromOthers(phone)
        XCTAssertFalse(clips.contains { $0.text == "after leaving" })
    }

    func testSmallFileArrivesQuietlyBigFileWaitsForTap() async throws {
        // Case: the Mac saves a 2 MB and a 24 MB file (phone auto-download threshold 20 MB).
        // Expected: 2 MB becomes local with no "Downloaded" toast (automatic, quiet); 24 MB stays remote until Download.
        let (mac, phone, model, _) = try await ownPair()
        // New installs default to "Always"; this case is about the 20 MB choice.
        var ps = await phone.settings()
        ps.phoneAutoDownloadMB = 20
        try await phone.updateSettings(ps)
        func file(_ name: String, _ mb: Int) throws -> URL {
            let u = tempDir("src").appendingPathComponent(name)
            try FileManager.default.createDirectory(at: u.deletingLastPathComponent(), withIntermediateDirectories: true)
            try Data(count: mb * 1024 * 1024).write(to: u)
            return u
        }
        let small = try await mac.importFile(at: try file("Menu.pdf", 2), title: nil, collectionId: nil)
        let big = try await mac.importFile(at: try file("Film.mov", 24), title: nil, collectionId: nil)
        await AppTest.eventually("small local", timeout: 20) { try await phone.favorite(id: small.favoriteId).summary.localState == .local }
        await AppTest.eventually("big listed", timeout: 15) { try await phone.favorites(FavoriteQuery()).contains { $0.id == big.favoriteId } }
        let bigState = try await phone.favorite(id: big.favoriteId).summary.localState
        XCTAssertEqual(bigState, .remote)
        XCTAssertNotEqual(model.toast?.message, "Downloaded and checked. Ready offline.", "automatic downloads are quiet")
    }
}
