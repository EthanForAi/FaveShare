import XCTest
import LocalPocketInbox

/// The app's subscription answer that the Share Extension reads from the App Group.
final class SharedEntitlementTests: XCTestCase {
    var root: URL!
    var group: AppGroup!

    override func setUpWithError() throws {
        // A folder that doesn't exist yet: writing must create it.
        root = FileManager.default.temporaryDirectory.appendingPathComponent("lp-ent-\(UUID().uuidString)")
        group = AppGroup(root: root)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: root)
    }

    func testNothingWrittenMeansNoAnswer() {
        XCTAssertNil(group.readEntitlement())
    }

    func testRoundTripKeepsAllowedAndExpiry() throws {
        let until = Date(timeIntervalSince1970: 2_000_000_000)
        try group.writeEntitlement(SharedEntitlement(allowed: true, until: until))
        XCTAssertEqual(group.readEntitlement(), SharedEntitlement(allowed: true, until: until))
    }

    func testLatestWriteWins() throws {
        try group.writeEntitlement(SharedEntitlement(allowed: true, until: nil))
        try group.writeEntitlement(SharedEntitlement(allowed: false, until: nil))
        XCTAssertEqual(group.readEntitlement()?.allowed, false)
    }

    func testAllowsUntilExpiryOnly() {
        let now = Date()
        let e = SharedEntitlement(allowed: true, until: now.addingTimeInterval(60))
        XCTAssertTrue(e.allows(at: now))
        XCTAssertFalse(e.allows(at: now.addingTimeInterval(61)))
    }

    func testNoEndDateAllowsForever() {
        XCTAssertTrue(SharedEntitlement(allowed: true, until: nil).allows(at: .distantFuture))
    }

    func testNotAllowedNeverAllows() {
        XCTAssertFalse(SharedEntitlement(allowed: false, until: .distantFuture).allows())
    }

    func testCorruptFileMeansNoAnswer() throws {
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        try Data("not json".utf8).write(to: group.entitlementURL)
        XCTAssertNil(group.readEntitlement())
    }
}
