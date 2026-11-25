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
}
