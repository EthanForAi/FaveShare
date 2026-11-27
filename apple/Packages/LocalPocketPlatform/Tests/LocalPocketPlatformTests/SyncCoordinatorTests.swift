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

    // Case: Wi-Fi is on and the app enters the foreground.
    // Expected: networkAllowed is true; the core last hears networkAllowed true and foreground true;
    // the advertiser publishes "LocalPocket-me"; the browser runs; syncNow was called at least once.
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
    // Case: in the foreground on Wi-Fi, Wi-Fi goes away and then comes back.
    // Expected: off Wi-Fi networkAllowed is false, the core hears false, the last advertisement is nil
    // and the browser stops; back on Wi-Fi an advertisement is published and the browser runs again.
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

    // Case: in the foreground on Wi-Fi, the app enters the background.
    // Expected: the core last hears foreground false; the last advertisement is nil; the browser stops;
    // sut.advertised is nil.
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

    // Case: Wi-Fi comes on while the app never entered the foreground.
    // Expected: every advertiser update is nil and the browser is not running, but the core still
    // hears networkAllowed true.
    func testNoDiscoveryInBackgroundEvenOnWiFi() async {
        monitor.emit(true)
        await settle()
        XCTAssertTrue(advertiser.updates.allSatisfy { $0 == nil })
        XCTAssertFalse(browser.running)
        XCTAssertEqual(core.networkAllowed.last, true, "the core still hears the network rule")
    }

    // Case: the browser reports two services: our own "LocalPocket-me" and "LocalPocket-mac".
    // Expected: discovered and the peers handed to the core are exactly [mac].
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

    // Case: the core's discovery info changes to TXT g="newtag" and it sends membersChanged.
    // Expected: the latest advertisement carries txt["g"] == "newtag".
    func testDiscoveryInfoChangeReadvertises() async {
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        core.info = DiscoveryInfo(serviceType: "_localpocket._tcp", instanceName: "LocalPocket-me", port: 47_600, txt: ["v": "1", "g": "newtag"])
        core.send(.membersChanged)
        await settle()
        XCTAssertEqual(advertiser.updates.last??.txt["g"], "newtag")
    }

    // Case: the core's discovery info becomes nil and it sends syncStatusChanged.
    // Expected: the latest advertiser update is nil (advertising stopped).
    func testCoreReturningNilStopsAdvertising() async {
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        core.info = nil
        core.send(.syncStatusChanged)
        await settle()
        XCTAssertNil(advertiser.updates.last!)
    }

    // Case: on Wi-Fi in the foreground, networkOverride is set to false, then back to nil.
    // Expected: with the override networkAllowed is false while monitorAllowed stays true and the core
    // hears false; clearing it makes networkAllowed true again.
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
    // Case: on Wi-Fi in the foreground, syncEntitled is set to false, then true.
    // Expected: not entitled: networkAllowed false, core hears false, advertised nil; entitled again:
    // networkAllowed true and core hears true.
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

    // Case: the browser reports state .permissionDenied.
    // Expected: sut.browserState == .permissionDenied.
    func testBrowserPermissionStateIsExposed() async {
        browser.onStateChange?(.permissionDenied)
        XCTAssertEqual(sut.browserState, .permissionDenied)
    }

    // Case: a coordinator wraps a real MockCore (via CoreAdapter); Wi-Fi on + foreground, then Wi-Fi off.
    // Expected: it advertises serviceType "_localpocket._tcp"; after Wi-Fi off the mock's sync phase
    // is .waitingForWiFi.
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
