import XCTest
import LocalPocketKit
import LocalPocketInbox
@testable import LocalPocketiOS

final class HelpersTests: XCTestCase {
    // Case: TextClassifier.link on a full https URL, a padded bare domain/path, a sentence, ftp://, "hello.world how are you", "v1.2".
    // Expected: the first two give "https://northwind.example/pricing"; the other four give nil.
    func testLinkClassification() {
        XCTAssertEqual(TextClassifier.link(from: "https://northwind.example/pricing")?.absoluteString, "https://northwind.example/pricing")
        XCTAssertEqual(TextClassifier.link(from: "  northwind.example/pricing \n")?.absoluteString, "https://northwind.example/pricing")
        XCTAssertNil(TextClassifier.link(from: "Can you send me the price list?"))
        XCTAssertNil(TextClassifier.link(from: "ftp://example.com"))
        XCTAssertNil(TextClassifier.link(from: "hello.world how are you"))
        XCTAssertNil(TextClassifier.link(from: "v1.2"))
    }

    // Case: looksLikeCode on "git pull && npm ci" and on a plain English sentence.
    // Expected: true for the shell command, false for the sentence.
    func testCodeHeuristic() {
        XCTAssertTrue(TextClassifier.looksLikeCode("git pull && npm ci"))
        XCTAssertFalse(TextClassifier.looksLikeCode("Orders ship within 2 business days."))
    }

    // Case: PastedContent.from on a URL string, plain text, and whitespace only.
    // Expected: .link(URL), .text("Hi there"), and nil.
    func testPastedContentFromString() {
        XCTAssertEqual(PastedContent.from(string: "https://example.com/a"), .link(URL(string: "https://example.com/a")!))
        XCTAssertEqual(PastedContent.from(string: "Hi there"), .text("Hi there"))
        XCTAssertNil(PastedContent.from(string: "   "))
    }

    // Case: asClip on a link, a shell-command text, and "Thanks!".
    // Expected: clip content is .link("https://a.example"), .code, and .text respectively.
    func testPastedClipKinds() {
        if case .link(let s) = PastedContent.link(URL(string: "https://a.example")!).asClip.content { XCTAssertEqual(s, "https://a.example") } else { XCTFail() }
        if case .code = PastedContent.text("npm run build && git push").asClip.content {} else { XCTFail("shell snippets are recorded as code") }
        if case .text = PastedContent.text("Thanks!").asClip.content {} else { XCTFail() }
    }

    // Case: evaluate "short", twelve "a"s, "harbor-maple-71", "Harbor-Maple-71-Sunny!".
    // Expected: .tooShort, .weak, at least .fair, and .strong.
    func testPasswordStrength() {
        XCTAssertEqual(PasswordStrength.evaluate("short"), .tooShort)
        XCTAssertEqual(PasswordStrength.evaluate("aaaaaaaaaaaa"), .weak)
        XCTAssertGreaterThanOrEqual(PasswordStrength.evaluate("harbor-maple-71"), .fair)
        XCTAssertEqual(PasswordStrength.evaluate("Harbor-Maple-71-Sunny!"), .strong)
    }

    // Case: namedCopy of an asset file "3f2a9c" with filename "Price list 2026 Q4.pdf", then with nil.
    // Expected: the copy is named "Price list 2026 Q4.pdf" with the same bytes; with nil the asset URL itself is returned.
    func testNamedCopyUsesOriginalFilename() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let asset = dir.appendingPathComponent("3f2a9c")
        try Data("pdf".utf8).write(to: asset)
        let named = try ShareService.namedCopy(of: asset, filename: "Price list 2026 Q4.pdf")
        XCTAssertEqual(named.lastPathComponent, "Price list 2026 Q4.pdf")
        XCTAssertEqual(try Data(contentsOf: named), Data("pdf".utf8))
        XCTAssertEqual(try ShareService.namedCopy(of: asset, filename: nil), asset)
    }

    // Case: readIfChanged twice on an unchanged pasteboard, then after setting a URL.
    // Expected: first read non-nil, second nil (same change count); after the URL the clip content is .link.
    @MainActor
    func testClipboardReaderSkipsUnchangedPasteboard() {
        let pb = UIPasteboard.withUniqueName()
        let defaults = UserDefaults(suiteName: "lp-test-\(UUID().uuidString)")!
        pb.string = "Hello from the test"
        XCTAssertNotNil(ClipboardReader.readIfChanged(pb, defaults: defaults))
        XCTAssertNil(ClipboardReader.readIfChanged(pb, defaults: defaults), "same change count: no second read, no prompt")
        pb.string = "https://example.com"
        if case .link = ClipboardReader.readIfChanged(pb, defaults: defaults)?.content {} else { XCTFail("links are recorded as links") }
        UIPasteboard.remove(withName: pb.name)
    }
}

@MainActor
final class AppModelTests: XCTestCase {
    private func makeModel(_ core: MockCore) -> AppModel {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("lp-app-\(UUID().uuidString)")
        var launch = LaunchOptions(defaults: UserDefaults(suiteName: "lp-launch-\(UUID().uuidString)")!)
        launch.noClipboardCheck = true
        launch.simulateMac = false
        return AppModel(core: core, group: AppGroup(root: root), launch: launch)
    }

    // Case: start() an AppModel on a seeded iPhone MockCore.
    // Expected: 4 collections, groupState.hasGroup true, onboarding nil, and the saved CollectionsSnapshot
    // has the same collection names.
    func testStartLoadsStateAndWritesCollectionsSnapshot() async throws {
        let core = MockCore(deviceName: "iPhone", kind: .iphone)
        let model = makeModel(core)
        await model.start()
        XCTAssertEqual(model.collections.count, 4)
        XCTAssertEqual(model.groupState?.hasGroup, true)
        XCTAssertNil(model.onboarding)
        XCTAssertEqual(CollectionsSnapshot.load(from: model.group).collections.map(\.name).sorted(), model.collections.map(\.name).sorted())
    }

    // Case: a link is written to the share-extension inbox, then start() and ingestInbox() on an empty core.
    // Expected: the core's first favorite is titled "Shared page"; toast is "Saved from the share sheet".
    func testInboxIngestOnActivate() async throws {
        let core = MockCore(deviceName: "iPhone", kind: .iphone, seed: false)
        let model = makeModel(core)
        try InboxWriter(group: model.group).writeLink(URL(string: "https://example.com/shared")!, title: "Shared page", collectionId: nil)
        await model.start()
        await model.ingestInbox()
        let favs = try await core.favorites(FavoriteQuery())
        XCTAssertEqual(favs.first?.title, "Shared page")
        XCTAssertEqual(model.toast?.message, "Saved from the share sheet")
    }

    // Case: a linked Mac creates "From the Mac" while the phone model is running.
    // Expected: within ~1 s the id is in model.arrived and the toast message contains "From the Mac".
    func testItemArrivedHighlightsAndToasts() async throws {
        let phone = MockCore(deviceName: "iPhone", kind: .iphone)
        let mac = MockCore(deviceName: "MacBook", kind: .mac)
        mac.syncDelay = .milliseconds(10)
        MockCore.link(phone, mac)
        let model = makeModel(phone)
        await model.start()
        let id = try await mac.createText(title: "From the Mac", body: "Hello", kind: .text, collectionId: nil)
        for _ in 0..<50 where !model.arrived.contains(id) { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertTrue(model.arrived.contains(id))
        XCTAssertTrue(model.toast?.message.contains("From the Mac") ?? false)
        _ = mac
    }

    // Case: delete the first favorite through the model, then run the toast's action.
    // Expected: the id is gone from the core after delete and present again after the undo action.
    func testDeleteOffersUndo() async throws {
        let core = MockCore(deviceName: "iPhone", kind: .iphone)
        let model = makeModel(core)
        await model.start()
        let id = try await core.favorites(FavoriteQuery()).first!.id
        await model.delete(id: id, title: "x")
        var ids = try await core.favorites(FavoriteQuery()).map(\.id)
        XCTAssertFalse(ids.contains(id))
        model.toast?.action?()
        try await Task.sleep(for: .milliseconds(50))
        ids = try await core.favorites(FavoriteQuery()).map(\.id)
        XCTAssertTrue(ids.contains(id))
    }

    // Case: the linked Mac removes the phone from the group.
    // Expected: within ~1 s model.onboarding becomes .removed.
    func testRemovedFromGroupShowsRemovedScreen() async throws {
        let phone = MockCore(deviceName: "iPhone", kind: .iphone)
        let mac = MockCore(deviceName: "MacBook", kind: .mac)
        MockCore.link(phone, mac)
        let model = makeModel(phone)
        await model.start()
        try await mac.removeMember(deviceId: phone.deviceId)
        for _ in 0..<50 where model.onboarding == nil { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertEqual(model.onboarding, .removed)
        _ = mac
    }

    // Case: network override set to not-Wi-Fi; download a remote video favorite.
    // Expected: video localState is .remote; no transfer is started (transfers[id] nil); toast "Downloads wait for Wi-Fi."
    func testDownloadWaitsForWiFi() async throws {
        let core = MockCore(deviceName: "iPhone", kind: .iphone)
        let model = makeModel(core)
        await model.start()
        model.coordinator.networkOverride = false
        try await Task.sleep(for: .milliseconds(50))
        let video = try await core.favorites(FavoriteQuery()).first { $0.kind == .video }!
        XCTAssertEqual(video.localState, .remote)
        await model.download(video.id)
        XCTAssertNil(model.transfers[video.id])
        XCTAssertEqual(model.toast?.message, "Downloads wait for Wi-Fi.")
    }
}
