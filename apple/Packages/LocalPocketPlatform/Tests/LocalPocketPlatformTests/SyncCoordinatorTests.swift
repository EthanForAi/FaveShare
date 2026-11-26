import XCTest
import LocalPocketKit
@testable import LocalPocketPlatform

@MainActor
final class SyncCoordinatorTests: XCTestCase {
    var core: SpySyncCore!
    var monitor: FakeMonitor!
    var advertiser: FakeAdvertiser!
    var browser: FakeBrowser!
    var sut: SyncCoordinator!

    override func setUp() async throws {
        core = SpySyncCore()
        monitor = FakeMonitor()
        advertiser = FakeAdvertiser()
        browser = FakeBrowser()
        sut = SyncCoordinator(core: core, monitor: monitor, advertiser: advertiser, browser: browser)
        sut.start()
    }

    override func tearDown() async throws { sut.shutdown() }

    /// Lets the coordinator's internal tasks run.
    private func settle() async { for _ in 0..<20 { await Task.yield() } ; try? await Task.sleep(for: .milliseconds(20)) }

    func testForegroundOnWiFiAdvertisesAndBrowses() async {
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        XCTAssertTrue(sut.networkAllowed)
        XCTAssertEqual(core.networkAllowed.last, true)
        XCTAssertEqual(core.foreground.last, true)
        XCTAssertEqual(advertiser.updates.last??.instanceName, "LocalPocket-me")
        XCTAssertTrue(browser.running)
        XCTAssertGreaterThan(core.syncNowCalls, 0)
    }

    // TC40: leaving Wi-Fi stops advertising/browsing and tells the core; coming back resumes.
    func testLeavingWiFiStopsDiscoveryAndResumes() async {
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        monitor.emit(false)
        await settle()
        XCTAssertFalse(sut.networkAllowed)
        XCTAssertEqual(core.networkAllowed.last, false)
        XCTAssertNil(advertiser.updates.last!)
        XCTAssertFalse(browser.running)

        monitor.emit(true)
        await settle()
        XCTAssertNotNil(advertiser.updates.last!)
        XCTAssertTrue(browser.running)
    }

    func testBackgroundStopsDiscoveryAndTellsCore() async {
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        await sut.enterBackground()
        XCTAssertEqual(core.foreground.last, false)
        XCTAssertNil(advertiser.updates.last!)
        XCTAssertFalse(browser.running)
        XCTAssertNil(sut.advertised)
    }

    func testNoDiscoveryInBackgroundEvenOnWiFi() async {
        monitor.emit(true)
        await settle()
        XCTAssertTrue(advertiser.updates.allSatisfy { $0 == nil })
        XCTAssertFalse(browser.running)
        XCTAssertEqual(core.networkAllowed.last, true, "the core still hears the network rule")
    }

    func testOwnAdvertisementIsFilteredFromResults() async {
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        let mac = PeerEndpoint(host: "mac.local", port: 47_600, name: "MacBook", kind: .mac, shortCode: "4F2K", groupTag: nil)
        let me = PeerEndpoint(host: "phone.local", port: 47_601, name: "iPhone", kind: .iphone, shortCode: nil, groupTag: nil)
        browser.onResults?([DiscoveredService(instanceName: "LocalPocket-me", endpoint: me), DiscoveredService(instanceName: "LocalPocket-mac", endpoint: mac)])
        await settle()
        XCTAssertEqual(sut.discovered, [mac])
        XCTAssertEqual(core.peers.last, [mac])
    }

    func testDiscoveryInfoChangeReadvertises() async {
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        core.info = DiscoveryInfo(serviceType: "_localpocket._tcp", instanceName: "LocalPocket-me", port: 47_600, txt: ["v": "1", "g": "newtag"])
        core.send(.membersChanged)
        await settle()
        XCTAssertEqual(advertiser.updates.last??.txt["g"], "newtag")
    }

    func testCoreReturningNilStopsAdvertising() async {
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        core.info = nil
        core.send(.syncStatusChanged)
        await settle()
        XCTAssertNil(advertiser.updates.last!)
    }

    func testNetworkOverrideForDemo() async {
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        sut.networkOverride = false
        await settle()
        XCTAssertFalse(sut.networkAllowed)
        XCTAssertTrue(sut.monitorAllowed)
        XCTAssertEqual(core.networkAllowed.last, false)
        sut.networkOverride = nil
        await settle()
        XCTAssertTrue(sut.networkAllowed)
    }

    /// Without an active subscription sync stops as if off the network, and resumes when it's back.
    func testSubscriptionGateStopsAndResumesSync() async {
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        sut.syncEntitled = false
        await settle()
        XCTAssertFalse(sut.networkAllowed)
        XCTAssertEqual(core.networkAllowed.last, false)
        XCTAssertNil(sut.advertised)
        sut.syncEntitled = true
        await settle()
        XCTAssertTrue(sut.networkAllowed)
        XCTAssertEqual(core.networkAllowed.last, true)
    }

    func testBrowserPermissionStateIsExposed() async {
        browser.onStateChange?(.permissionDenied)
        XCTAssertEqual(sut.browserState, .permissionDenied)
    }

    func testWorksWithMockCore() async {
        let mock = MockCore(deviceName: "iPhone", kind: .iphone)
        let adv = FakeAdvertiser()
        let c = SyncCoordinator(core: CoreAdapter(mock), monitor: monitor, advertiser: adv, browser: FakeBrowser())
        c.start()
        monitor.emit(true)
        await c.enterForeground()
        await settle()
        XCTAssertEqual(adv.updates.last??.serviceType, "_localpocket._tcp")
        monitor.emit(false)
        await settle()
        let status = await mock.syncStatus()
        XCTAssertEqual(status.phase, .waitingForWiFi)
        c.shutdown()
    }
}

// MARK: Fakes

final class SpySyncCore: SyncControllable, @unchecked Sendable {
    private let lock = NSLock()
    var info: DiscoveryInfo? = DiscoveryInfo(serviceType: "_localpocket._tcp", instanceName: "LocalPocket-me", port: 47_600, txt: ["v": "1"])
    private(set) var networkAllowed: [Bool] = []
    private(set) var foreground: [Bool] = []
    private(set) var peers: [[PeerEndpoint]] = []
    private(set) var syncNowCalls = 0
    private var conts: [AsyncStream<CoreEvent>.Continuation] = []
    private var allowed = false

    func events() -> AsyncStream<CoreEvent> { AsyncStream { c in lock.withLock { conts.append(c) } } }
    func send(_ e: CoreEvent) { lock.withLock { conts }.forEach { $0.yield(e) } }
    func setNetworkAllowed(_ a: Bool) async { lock.withLock { networkAllowed.append(a); allowed = a } }
    func discoveryInfo() async -> DiscoveryInfo? { lock.withLock { allowed ? info : nil } }
    func peersChanged(_ e: [PeerEndpoint]) async { lock.withLock { peers.append(e) } }
    func setForeground(_ f: Bool) async { lock.withLock { foreground.append(f) } }
    func syncNow() async { lock.withLock { syncNowCalls += 1 } }
}

@MainActor
final class FakeMonitor: NetworkPathProviding {
    var isAllowed = false
    private var onChange: (@MainActor (Bool) -> Void)?
    func start(onChange: @escaping @MainActor (Bool) -> Void) { self.onChange = onChange }
    func stop() { onChange = nil }
    func emit(_ v: Bool) { isAllowed = v; onChange?(v) }
}

@MainActor
final class FakeAdvertiser: ServiceAdvertising {
    var updates: [DiscoveryInfo?] = []
    func update(_ info: DiscoveryInfo?) { updates.append(info) }
}

@MainActor
final class FakeBrowser: ServiceBrowsing {
    var onResults: (([DiscoveredService]) -> Void)?
    var onStateChange: ((BrowserState) -> Void)?
    var running = false
    func start(serviceType: String) { running = true }
    func stop() { running = false }
}
