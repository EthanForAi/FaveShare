import XCTest
import LocalPocketKit
import LocalPocketInbox
import LocalPocketPlatform
import LocalPocketRustCore
@testable import LocalPocketiOS

/// The app model on the real core (`RustCore`, temp data dirs, in-memory secrets, test-mode KDF).
/// Discovery is replaced by fakes: the network is "Wi-Fi" and peers are given by address, as in
/// the manual-address path.
@MainActor
final class RustCoreAppTests: XCTestCase {
    private var cores: [RustCore] = []
    private var dirs: [URL] = []

    override func tearDown() async throws {
        for c in cores { await c.shutdown() }
        cores = []
        for d in dirs { try? FileManager.default.removeItem(at: d) }
        dirs = []
    }

    private func tempDir(_ name: String) -> URL {
        let d = FileManager.default.temporaryDirectory.appendingPathComponent("lp-ios-\(name)-\(UUID().uuidString)", isDirectory: true)
        dirs.append(d)
        return d
    }

    private func makeCore(_ name: String, kind: DeviceKind) throws -> RustCore {
        let c = try RustCore.make(dataDirectory: tempDir(name), deviceName: name, kind: kind, secrets: InMemorySecretStore(),
                                  options: .init(thumbnails: false, testMode: true))
        cores.append(c)
        return c
    }

    private func makeModel(_ core: any LocalPocketCore) -> AppModel {
        var launch = LaunchOptions(defaults: UserDefaults(suiteName: "lp-launch-\(UUID().uuidString)")!)
        launch.noClipboardCheck = true
        launch.simulateMac = false
        let coordinator = SyncCoordinator(core: CoreAdapter(core), monitor: FakeMonitor(), advertiser: FakeAdvertiser(), browser: FakeBrowser())
        return AppModel(core: core, coordinator: coordinator, group: AppGroup(root: tempDir("group")), launch: launch)
    }

    private func eventually(_ what: String, timeout: TimeInterval = 10, _ check: () async throws -> Bool) async {
        let end = Date().addingTimeInterval(timeout)
        while Date() < end {
            if (try? await check()) == true { return }
            try? await Task.sleep(for: .milliseconds(50))
        }
        XCTFail("timed out: \(what)")
    }

    /// A fresh install has no group, so onboarding opens for real.
    // Case: start the app model on a fresh real Rust core with no group.
    // Expected: groupState.hasGroup is false, onboarding is .welcome, isMock is false, counts.all is 0,
    // sync phase is .noGroup.
    func testFreshInstallOpensOnboarding() async throws {
        let core = try makeCore("iPhone", kind: .iphone)
        let model = makeModel(core)
        await model.start()
        XCTAssertEqual(model.groupState?.hasGroup, false)
        XCTAssertEqual(model.onboarding, .welcome)
        XCTAssertFalse(model.isMock)
        XCTAssertEqual(model.counts?.all, 0)
        XCTAssertEqual(model.syncStatus.phase, .noGroup)
    }

    /// "This is my first device": create a group; this iPhone then has a code to show the Mac.
    // Case: create a group on the phone's real core, then finish onboarding.
    // Expected: onboarding is nil, groupState.hasGroup is true and a shortCode is present.
    func testCreateGroupOnThePhone() async throws {
        let core = try makeCore("iPhone", kind: .iphone)
        let model = makeModel(core)
        await model.start()
        try await core.createGroup(password: "harbor-maple-71")
        await model.finishOnboarding()
        XCTAssertNil(model.onboarding)
        XCTAssertEqual(model.groupState?.hasGroup, true)
        XCTAssertNotNil(model.groupState?.shortCode)
    }

    /// Share Extension items in the App Group inbox are imported into the real core (§10.2).
    // Case: the share inbox holds a text item and a 64 KB "Price list.pdf"; the model ingests the inbox.
    // Expected: favorites are one .text and one .file; toast "Saved 2 shared items"; the file is .local
    // with file name "Price list.pdf"; counts all 2, unsorted 2; the inbox folder is empty.
    func testInboxIngestIntoRealCore() async throws {
        let core = try makeCore("iPhone", kind: .iphone)
        let model = makeModel(core)
        let writer = InboxWriter(group: model.group)
        _ = try writer.writeText("Office hours: Mon–Fri 9–18.", title: "Hours", collectionId: nil)
        let src = tempDir("src").appendingPathComponent("Price list.pdf")
        try FileManager.default.createDirectory(at: src.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(repeating: 0x25, count: 64 * 1024).write(to: src)
        _ = try writer.writeFile(copying: src, type: .file, collectionId: nil)
        await model.start()
        await model.ingestInbox()
        let favs = try await core.favorites(FavoriteQuery())
        XCTAssertEqual(Set(favs.map(\.kind)), [.text, .file])
        XCTAssertEqual(model.toast?.message, "Saved 2 shared items")
        let file = try XCTUnwrap(favs.first { $0.kind == .file })
        XCTAssertEqual(file.localState, .local)
        let url = try await core.fileURL(favoriteId: file.id)
        XCTAssertEqual(url?.lastPathComponent, "Price list.pdf")
        await model.reloadCounts()
        XCTAssertEqual(model.counts?.all, 2)
        XCTAssertEqual(model.counts?.unsorted, 2)
        let inbox = try FileManager.default.contentsOfDirectory(atPath: model.group.inboxURL.path)
        XCTAssertTrue(inbox.isEmpty, "imported folders are removed")
    }

    /// Join a "Mac" by address (wrong password first), then a note made on the Mac arrives on the
    /// phone (highlight + toast), a note made on the phone reaches the Mac, and a large file arrives
    /// as "not on this iPhone yet" and downloads on request with progress.
    // Case: the phone joins a real "Mac" core by address (wrong password first), notes go both ways,
    // the Mac imports a 24 MB file, the phone downloads it, then deletes the Mac's note.
    // Expected: wrong password throws .wrongPassword(attemptsLeft: 4); after join the Mac shows online;
    // notes arrive both ways with an arrival toast; the big file is .remote with a downloadsWhenOpened
    // delivery and no file URL; after download it is .local, progress cleared, toast "Downloaded and
    // checked. Ready offline.", file "Product demo.mov" of 24 MiB; the deleted note is in the Mac's trash.
    func testJoinByAddressSyncAndOnDemandDownload() async throws {
        let mac = try makeCore("Studio Mac", kind: .mac)
        let phone = try makeCore("iPhone", kind: .iphone)
        try await mac.createGroup(password: "harbor-maple-71")
        await AppTest.eventually("the Mac advertises", timeout: 15) { await mac.discoveryInfo() != nil }
        let discovered = await mac.discoveryInfo()
        let info = try XCTUnwrap(discovered)
        let model = makeModel(phone)
        await model.start()
        XCTAssertEqual(model.onboarding, .welcome)
        await model.didBecomeActive()
        XCTAssertTrue(model.coordinator.networkAllowed)

        let ep = PeerEndpoint(host: "127.0.0.1", port: info.port, name: "Mac", kind: .mac, shortCode: nil, groupTag: nil)
        do {
            try await phone.join(endpoint: ep, password: "wrong-password-1", as: .myDevice(code: try await mac.newDeviceCode()))
            XCTFail("wrong password joined")
        } catch let e as CoreError {
            XCTAssertEqual(e, .wrongPassword(attemptsLeft: 4))
        }
        // The phone is another device of the Mac's person: it joins with the Mac's device code.
        try await phone.join(endpoint: ep, password: "harbor-maple-71", as: .myDevice(code: try await mac.newDeviceCode()))
        await model.finishOnboarding()
        await eventually("Mac online on the phone") { try await phone.groupState().members.contains { !$0.isThisDevice && $0.online } }

        // Mac → phone.
        let fromMac = try await mac.createText(title: "From the Mac", body: "Hello iPhone", kind: .text, collectionId: nil)
        await eventually("note arrived") { try await phone.favorites(FavoriteQuery()).contains { $0.id == fromMac } }
        await eventually("arrival toast") { model.toast?.message.contains("From the Mac") == true }

        // Phone → Mac.
        let fromPhone = try await phone.createText(title: "From the iPhone", body: "Hello Mac", kind: .text, collectionId: nil)
        await eventually("note reached the Mac") { try await mac.favorites(FavoriteQuery()).contains { $0.id == fromPhone } }

        // A file larger than the 20 MB auto-download threshold stays remote until asked for.
        // (New installs default to "Always"; this case is about the 20 MB choice.)
        var ps = await phone.settings()
        ps.phoneAutoDownloadMB = 20
        try await phone.updateSettings(ps)
        let big = tempDir("big").appendingPathComponent("Product demo.mov")
        try FileManager.default.createDirectory(at: big.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(count: 24 * 1024 * 1024).write(to: big)
        let saved = try await mac.importFile(at: big, title: nil, collectionId: nil)
        await eventually("record arrived") { try await phone.favorites(FavoriteQuery()).contains { $0.id == saved.favoriteId } }
        let remote = try await phone.favorite(id: saved.favoriteId)
        XCTAssertEqual(remote.summary.localState, .remote)
        XCTAssertTrue(remote.deliveries.contains { $0.isThisDevice && $0.code == .downloadsWhenOpened })
        let noFile = try await phone.fileURL(favoriteId: saved.favoriteId)
        XCTAssertNil(noFile)

        await model.download(saved.favoriteId)
        await eventually("downloaded", timeout: 30) { try await phone.favorite(id: saved.favoriteId).summary.localState == .local }
        await eventually("progress cleared") { model.transfers[saved.favoriteId] == nil }
        await eventually("finish toast") { model.toast?.message == "Downloaded and checked. Ready offline." }
        let local = try await phone.fileURL(favoriteId: saved.favoriteId)
        let url = try XCTUnwrap(local)
        XCTAssertEqual(url.lastPathComponent, "Product demo.mov")
        XCTAssertEqual(try FileManager.default.attributesOfItem(atPath: url.path)[.size] as? Int, 24 * 1024 * 1024)

        // Delete on the phone → Recently Deleted on the Mac (TC37).
        await model.delete(id: fromMac, title: "From the Mac")
        await eventually("in the Mac's trash") { try await mac.trash().contains { $0.id == fromMac } }
    }
}

// MARK: Fakes for discovery (the real ones need the Local Network permission)

@MainActor
private final class FakeMonitor: NetworkPathProviding {
    var isAllowed = true
    func start(onChange: @escaping @MainActor (Bool) -> Void) { onChange(true) }
    func stop() {}
}

@MainActor
private final class FakeAdvertiser: ServiceAdvertising {
    func update(_ info: DiscoveryInfo?) {}
}

@MainActor
private final class FakeBrowser: ServiceBrowsing {
    var onResults: (([DiscoveredService]) -> Void)?
    var onStateChange: ((BrowserState) -> Void)?
    func start(serviceType: String) {}
    func stop() {}
}
