import XCTest
import LocalPocketKit
@testable import LocalPocketPlatform

/// Activity log entries from the platform layer: network, Bonjour browser/advertiser states and
/// peer lists (docs/activity-log.md).
@MainActor
final class ActivityLogPlatformTests: XCTestCase {
    var log: ActivityLog.MemoryBackend!
    var core: SpySyncCore!
    var monitor: FakeMonitor!
    var browser: FakeBrowser!
    var sut: SyncCoordinator!

    override func setUp() async throws {
        log = ActivityLog.MemoryBackend()
        ActivityLog.backend = log
        core = SpySyncCore()
        monitor = FakeMonitor()
        browser = FakeBrowser()
        sut = SyncCoordinator(core: core, monitor: monitor, advertiser: FakeAdvertiser(), browser: browser)
        sut.start()
    }

    override func tearDown() async throws {
        sut.shutdown()
        ActivityLog.backend = nil
    }

    private func settle() async { for _ in 0..<20 { await Task.yield() }; try? await Task.sleep(for: .milliseconds(20)) }

    private func peer(_ name: String, instance: String, code: String?, group: Bool, shared: Bool, invites: Bool, joins: Bool) -> DiscoveredService {
        DiscoveredService(instanceName: instance, endpoint: PeerEndpoint(
            host: "10.0.0.2", port: 5000, name: name, kind: .iphone, shortCode: code, groupTag: group ? "gtag" : nil,
            instanceName: instance, acceptsInvites: invites, sharedTag: shared ? "stag" : nil, acceptsJoinRequests: joins))
    }

    func testNetworkAndAdvertisingAreLogged() async {
        // Case: Wi-Fi comes up and the app is in the foreground.
        // Expected: "Network allowed: yes" and "Advertising LocalPocket-me …" lines.
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        XCTAssertTrue(log.lines.contains { $0.hasPrefix("INFO net Network allowed: yes") }, log.text)
        XCTAssertTrue(log.lines.contains { $0.hasPrefix("INFO bonjour Advertising LocalPocket-me port") }, log.text)
    }

    func testBrowserStatesAreLoggedWithLevels() async {
        // Case: the browser reports permission denied, then waiting, then ready.
        // Expected: WARN "Browser: permission denied" plus WARN perm "Local network: denied"; WARN waiting; INFO ready.
        browser.onStateChange?(.permissionDenied)
        browser.onStateChange?(.waiting("no route"))
        browser.onStateChange?(.browsing)
        XCTAssertTrue(log.lines.contains("WARN bonjour Browser: permission denied"), log.text)
        XCTAssertTrue(log.lines.contains("WARN perm Local network: denied"), log.text)
        XCTAssertTrue(log.lines.contains("WARN bonjour Browser: waiting (no route)"), log.text)
        XCTAssertTrue(log.lines.contains("INFO bonjour Browser: ready"), log.text)
    }

    func testPeerListSummaryHasFlagsButNoNames() async {
        // Case: two peers appear: "Anna's iPhone" (code 4821, group + shared tag, accepts invites) and
        // "Ben's iPhone" (no code, nothing set, accepts join requests); the same list is reported again.
        // Expected: one line "Peers: 2: …" with instance, kind, code and g/s/i/j flags; no device names; no repeat.
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        let list = [peer("Anna's iPhone", instance: "inst-anna-123456", code: "4821", group: true, shared: true, invites: true, joins: false),
                    peer("Ben's iPhone", instance: "inst-ben-7890", code: nil, group: false, shared: false, invites: false, joins: true)]
        browser.onResults?(list)
        browser.onResults?(list)
        let lines = log.lines.filter { $0.hasPrefix("INFO bonjour Peers:") }
        XCTAssertEqual(lines, ["INFO bonjour Peers: 2: inst-ann iphone 4821 g s i -j; inst-ben iphone - -g -s -i j"], log.text)
        XCTAssertFalse(log.text.contains("Anna"), log.text)
    }
}
