import XCTest
@testable import LocalPocketKit

final class MockCoreTests: XCTestCase {
    func testSeededLibraryAndSearch() async throws {
        let mac = MockCore(deviceName: "MacBook", kind: .mac)
        let all = try await mac.favorites(FavoriteQuery())
        XCTAssertEqual(all.count, 8)
        XCTAssertTrue(all.first!.pinned)
        let hits = try await mac.favorites(FavoriteQuery(text: "课程"))
        XCTAssertEqual(hits.count, 1)
    }

    func testLinkedSyncAndOffline() async throws {
        let mac = MockCore(deviceName: "MacBook", kind: .mac)
        let phone = MockCore(deviceName: "iPhone", kind: .iphone)
        mac.syncDelay = .milliseconds(50); phone.syncDelay = .milliseconds(50)
        MockCore.link(mac, phone)
        await phone.setNetworkAllowed(false)
        let id = try await phone.createText(title: "Trial", body: "Trial class is free.", kind: .text, collectionId: nil)
        try await Task.sleep(for: .milliseconds(200))
        var onMac = try await mac.favorites(FavoriteQuery(text: "Trial class"))
        XCTAssertTrue(onMac.isEmpty)
        await phone.setNetworkAllowed(true)
        try await Task.sleep(for: .milliseconds(300))
        onMac = try await mac.favorites(FavoriteQuery(text: "Trial class"))
        XCTAssertEqual(onMac.first?.id, id)
    }

    func testDefaultTitleMatchesTheCore() async throws {
        XCTAssertEqual(MockCore.defaultTitle("Studio is open   Saturday"), "Studio is open Saturday")
        XCTAssertEqual(MockCore.defaultTitle("Studio is open Saturday from 10am to 4pm, closed on Sunday and holidays."),
                       "Studio is open Saturday from 10am to 4pm…")
        XCTAssertEqual(MockCore.defaultTitle("The quarterly report for the northern region is attached here"),
                       "The quarterly report for the northern…")
        let core = MockCore(deviceName: "Mac", kind: .mac)
        let id = try await core.createText(title: nil, body: "\n  First line of a long note that keeps going and going\nsecond", kind: .text, collectionId: nil)
        let t = try await core.favorite(id: id).summary.title
        XCTAssertEqual(t, "First line of a long note that keeps…")
        let state = try await core.ensureLocal(favoriteId: id)
        XCTAssertEqual(state, AssetLocalState.none)
    }
}
