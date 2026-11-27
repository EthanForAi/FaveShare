import XCTest
import LocalPocketKit
@testable import LocalPocketPlatform

/// SyncCoordinator: the full (network × override × subscription × foreground) matrix, lifecycle calls
/// in every order, start/shutdown, advertisement refresh, and browse results.
///
/// The rules under test (SyncCoordinator's doc comment, PRD §8.3, TC40):
/// - sync allowed = (override, else what the monitor says) AND the subscription allows it;
/// - the core always hears the current answer;
/// - advertising and browsing run only in the foreground while sync is allowed;
/// - the advertisement is what `core.discoveryInfo()` returns (nothing when it returns nil).
@MainActor
final class SyncCoordinatorMatrixTests: XCTestCase {
    private var core: ScriptedSyncCore!
    private var monitor: CountingMonitor!
    private var advertiser: FakeAdvertiser!
    private var browser: RecordingBrowser!
    private var sut: SyncCoordinator!

    private let groupInfo = DiscoveryInfo(serviceType: "_localpocket._tcp", instanceName: "LocalPocket-me", port: 47_600, txt: ["v": "1", "g": "a1b2c3"])
    private let noGroupInfo = DiscoveryInfo(serviceType: "_localpocket._tcp", instanceName: "LocalPocket-me", port: 47_600, txt: ["v": "1"])

    override func setUp() async throws { build() }
    override func tearDown() async throws { sut.shutdown() }

    private func build(info: DiscoveryInfo? = DiscoveryInfo(serviceType: "_localpocket._tcp", instanceName: "LocalPocket-me", port: 47_600, txt: ["v": "1", "g": "a1b2c3"]),
                       start: Bool = true) {
        sut?.shutdown()
        core = ScriptedSyncCore(info: info)
        monitor = CountingMonitor()
        advertiser = FakeAdvertiser()
        browser = RecordingBrowser()
        sut = SyncCoordinator(core: core, monitor: monitor, advertiser: advertiser, browser: browser)
        if start { sut.start() }
    }

    /// Everything observable, to detect that the coordinator's internal tasks have finished.
    private func snapshot() -> String {
        "\(core.log.count)|\(advertiser.updates.count)|\(browser.starts.count)|\(browser.stops)|\(sut.networkAllowed)|\(sut.monitorAllowed)|\(sut.isForeground)|\(sut.advertised != nil)|\(sut.discovered.count)"
    }

    /// Waits until the coordinator has gone quiet: no observable change over several polls.
    private func settle() async {
        var last = snapshot(), stable = 0
        let deadline = Date().addingTimeInterval(5)
        while stable < 6 && Date() < deadline {
            for _ in 0..<20 { await Task.yield() }
            try? await Task.sleep(for: .milliseconds(2))
            let now = snapshot()
            if now == last { stable += 1 } else { stable = 0; last = now }
        }
    }

    private func peer(_ name: String, host: String, port: UInt16 = 47_600) -> PeerEndpoint {
        PeerEndpoint(host: host, port: port, name: name, kind: .mac, shortCode: nil, groupTag: nil, instanceName: "LocalPocket-\(name)")
    }
    private func service(_ p: PeerEndpoint) -> DiscoveredService { DiscoveredService(instanceName: p.instanceName ?? "", endpoint: p) }

    // MARK: Initial state, start, shutdown

    func testInitialStateBeforeStart() {
        // Case: a coordinator that was created but not started.
        // Expected: nothing allowed, nothing advertised or discovered, browser idle, no calls to the
        // core, the monitor, the advertiser or the browser.
        build(start: false)
        XCTAssertFalse(sut.isStarted)
        XCTAssertFalse(sut.isForeground)
        XCTAssertFalse(sut.networkAllowed)
        XCTAssertFalse(sut.monitorAllowed)
        XCTAssertNil(sut.networkOverride)
        XCTAssertTrue(sut.syncEntitled)
        XCTAssertEqual(sut.browserState, .idle)
        XCTAssertEqual(sut.discovered, [])
        XCTAssertNil(sut.advertised)
        XCTAssertEqual(core.log, [])
        XCTAssertEqual(monitor.starts, 0)
        XCTAssertEqual(advertiser.updates.count, 0)
        XCTAssertEqual(browser.starts, [])
    }

    func testStartIsIdempotent() async {
        // Case: start() three times.
        // Expected: started; the monitor is started once and the core's events are subscribed once.
        sut.start()
        sut.start()
        await settle()
        XCTAssertTrue(sut.isStarted)
        XCTAssertEqual(monitor.starts, 1)
        XCTAssertEqual(core.eventSubscriptions, 1)
    }

    func testShutdownStopsEverythingAndIsIdempotent() async {
        // Case: advertising and browsing with one peer found; then shutdown() twice.
        // Expected: the monitor is stopped, the advertisement withdrawn (one nil update), the browser
        // stopped, nothing discovered, not started. The second shutdown adds no advertiser or browser calls.
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        browser.onResults?([service(peer("mac", host: "mac.local"))])
        await settle()
        XCTAssertEqual(sut.discovered.count, 1)
        let updatesBefore = advertiser.updates.count
        sut.shutdown()
        XCTAssertFalse(sut.isStarted)
        XCTAssertNil(sut.advertised)
        XCTAssertEqual(sut.discovered, [])
        XCTAssertEqual(monitor.stops, 1)
        XCTAssertEqual(browser.stops, 1)
        XCTAssertEqual(advertiser.updates.count, updatesBefore + 1)
        XCTAssertNil(advertiser.updates.last!)
        sut.shutdown()
        XCTAssertEqual(browser.stops, 1)
        XCTAssertEqual(advertiser.updates.count, updatesBefore + 1)
        XCTAssertEqual(monitor.stops, 2)
    }

    func testNothingRestartsAfterShutdown() async {
        // Case: discovery is running; shutdown(); afterwards the subscription flips off and on, the
        // demo override is toggled, a late network callback arrives and a core event is sent.
        // Expected: "stop everything" holds: no new advertisement and no new browse; the core still
        // hears the network rule.
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        sut.shutdown()
        let updates = advertiser.updates.count, starts = browser.starts.count
        sut.syncEntitled = false
        await settle()
        sut.syncEntitled = true
        await settle()
        sut.networkOverride = false
        await settle()
        sut.networkOverride = nil
        await settle()
        monitor.fireEvenIfStopped(true)
        await settle()
        core.send(.membersChanged)
        await sut.refreshAdvertisement()
        await settle()
        XCTAssertNil(sut.advertised, "nothing is advertised after shutdown")
        XCTAssertEqual(advertiser.updates.count, updates, "the advertiser is not touched after shutdown")
        XCTAssertEqual(browser.starts.count, starts, "the browser is not restarted after shutdown")
        XCTAssertEqual(core.networkAllowedCalls.last, true, "the core still hears the rule")
    }

    func testStartAgainAfterShutdownResumes() async {
        // Case: running → shutdown() → start() again → the monitor reports Wi-Fi.
        // Expected: advertising and browsing resume (the app is still in the foreground); the monitor
        // was started twice and events are subscribed a second time.
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        sut.shutdown()
        sut.start()
        monitor.emit(true)
        await settle()
        XCTAssertTrue(sut.isStarted)
        XCTAssertEqual(sut.advertised, groupInfo)
        XCTAssertTrue(browser.running)
        XCTAssertEqual(monitor.starts, 2)
        XCTAssertEqual(core.eventSubscriptions, 2)
        core.info = noGroupInfo
        core.send(.membersChanged)
        await settle()
        XCTAssertEqual(sut.advertised, noGroupInfo, "events are handled again after the restart")
    }

    // MARK: The matrix

    func testAllowedAdvertisingAndBrowsingForEveryCombination() async {
        // Case: every combination of what the monitor reports (Wi-Fi yes/no), the override (none, on, off),
        // the subscription (allows/not), foreground/background, and what the core wants advertised
        // (in a group: with tag; not in a group: without tag; nothing): 2 × 3 × 2 × 2 × 3 = 72 runs.
        // Expected: per row, `allowed` as listed (override wins over the monitor; an inactive
        // subscription always blocks); the core's last setNetworkAllowed is that value; browsing runs
        // exactly when allowed and in the foreground; the advertisement is the core's info in that
        // case (in a group or not) and nothing otherwise.
        let rows: [(monitor: Bool, override: Bool?, entitled: Bool, allowed: Bool)] = [
            (true, nil, true, true), (true, nil, false, false),
            (true, true, true, true), (true, true, false, false),
            (true, false, true, false), (true, false, false, false),
            (false, nil, true, false), (false, nil, false, false),
            (false, true, true, true), (false, true, false, false),
            (false, false, true, false), (false, false, false, false),
        ]
        let infos: [(String, DiscoveryInfo?)] = [("in a group", groupInfo), ("not in a group", noGroupInfo), ("core advertises nothing", nil)]
        for row in rows {
            for foreground in [true, false] {
                for (infoLabel, info) in infos {
                    let label = "monitor=\(row.monitor) override=\(String(describing: row.override)) entitled=\(row.entitled) foreground=\(foreground) \(infoLabel)"
                    build(info: info)
                    monitor.emit(row.monitor)
                    sut.networkOverride = row.override
                    sut.syncEntitled = row.entitled
                    if foreground { await sut.enterForeground() }
                    await settle()
                    let discovering = row.allowed && foreground
                    XCTAssertEqual(sut.networkAllowed, row.allowed, label)
                    XCTAssertEqual(sut.monitorAllowed, row.monitor, label)
                    XCTAssertEqual(core.networkAllowedCalls.last, row.allowed, label)
                    XCTAssertEqual(browser.running, discovering, "browsing: \(label)")
                    XCTAssertEqual(sut.advertised, discovering ? info : nil, "advertised: \(label)")
                    XCTAssertEqual(advertiser.current, discovering ? info : nil, "advertiser: \(label)")
                    XCTAssertEqual(core.syncNowCalls, discovering ? 1 : 0, "sync on foreground only when allowed: \(label)")
                    XCTAssertEqual(core.foregroundCalls, foreground ? [true] : [], label)
                }
            }
        }
    }

    func testTheSameInputsInEveryOrderGiveTheSameState() async {
        // Case: the four inputs (monitor reports, override set, subscription set, app comes to the
        // foreground) applied in all 24 orders, for three target situations.
        // Expected: the final state depends only on the inputs, never on their order:
        // A) Wi-Fi, no override, subscribed → allowed, advertising, browsing;
        // B) Wi-Fi, override off ("Leave Wi-Fi") → not allowed, no discovery;
        // C) no Wi-Fi, override on, not subscribed → not allowed, no discovery.
        let targets: [(label: String, monitor: Bool, override: Bool?, entitled: Bool, allowed: Bool)] = [
            ("A", true, nil, true, true), ("B", true, false, true, false), ("C", false, true, false, false),
        ]
        func permutations(_ items: [Int]) -> [[Int]] {
            guard items.count > 1 else { return [items] }
            return items.flatMap { head in permutations(items.filter { $0 != head }).map { [head] + $0 } }
        }
        let orders = permutations([0, 1, 2, 3])
        XCTAssertEqual(orders.count, 24)
        for target in targets {
            for order in orders {
                build()
                for step in order {
                    switch step {
                    case 0: monitor.emit(target.monitor)
                    case 1: sut.networkOverride = target.override
                    case 2: sut.syncEntitled = target.entitled
                    default: await sut.enterForeground()
                    }
                }
                await settle()
                let label = "\(target.label) order \(order)"
                XCTAssertEqual(sut.networkAllowed, target.allowed, label)
                XCTAssertEqual(core.networkAllowedCalls.last, target.allowed, label)
                XCTAssertEqual(browser.running, target.allowed, label)
                XCTAssertEqual(sut.advertised, target.allowed ? groupInfo : nil, label)
                XCTAssertEqual(advertiser.current, target.allowed ? groupInfo : nil, label)
                XCTAssertTrue(sut.isForeground, label)
            }
        }
    }

    func testEveryInputFlipTurnsDiscoveryOffAndOnAgain() async {
        // Case: discovery is running (Wi-Fi, subscribed, foreground). Each input is switched to its
        // blocking value and back, one at a time: monitor off/on, override off/none, subscription
        // off/on, background/foreground.
        // Expected: after each "off" step nothing is advertised or browsed and (except for
        // background) the core heard `false`; after each "on" step discovery runs again.
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        let flips: [(label: String, off: () async -> Void, on: () async -> Void, coreHearsFalse: Bool)] = [
            ("monitor", { self.monitor.emit(false) }, { self.monitor.emit(true) }, true),
            ("override", { self.sut.networkOverride = false }, { self.sut.networkOverride = nil }, true),
            ("subscription", { self.sut.syncEntitled = false }, { self.sut.syncEntitled = true }, true),
            ("background", { await self.sut.enterBackground() }, { await self.sut.enterForeground() }, false),
        ]
        for flip in flips {
            await flip.off()
            await settle()
            XCTAssertNil(sut.advertised, "\(flip.label) off")
            XCTAssertNil(advertiser.current, "\(flip.label) off")
            XCTAssertFalse(browser.running, "\(flip.label) off")
            XCTAssertEqual(core.networkAllowedCalls.last, !flip.coreHearsFalse, "\(flip.label) off")
            await flip.on()
            await settle()
            XCTAssertEqual(sut.advertised, groupInfo, "\(flip.label) on")
            XCTAssertTrue(browser.running, "\(flip.label) on")
            XCTAssertEqual(core.networkAllowedCalls.last, true, "\(flip.label) on")
        }
    }

    // MARK: Foreground / background

    func testForegroundWithoutNetworkTellsTheCoreButDoesNotSync() async {
        // Case: the app becomes active while off Wi-Fi.
        // Expected: the core hears foreground=true and networkAllowed=false; no "sync now", no discovery.
        await sut.enterForeground()
        await settle()
        XCTAssertTrue(sut.isForeground)
        XCTAssertEqual(core.foregroundCalls, [true])
        XCTAssertEqual(core.networkAllowedCalls, [false])
        XCTAssertEqual(core.syncNowCalls, 0)
        XCTAssertEqual(browser.starts, [])
        XCTAssertEqual(advertiser.updates.count, 0)
    }

    func testRepeatedForegroundCallsDoNotDuplicateDiscovery() async {
        // Case: enterForeground() three times on Wi-Fi.
        // Expected: the core hears foreground three times and syncs three times, but the service is
        // advertised once and the browser started once.
        monitor.emit(true)
        await settle()
        await sut.enterForeground()
        await sut.enterForeground()
        await sut.enterForeground()
        await settle()
        XCTAssertEqual(core.foregroundCalls, [true, true, true])
        XCTAssertEqual(core.syncNowCalls, 3)
        XCTAssertEqual(advertiser.updates, [groupInfo])
        XCTAssertEqual(browser.starts, ["_localpocket._tcp"])
    }

    func testBackgroundClearsDiscoveryAndRepeatedCallsAreHarmless() async {
        // Case: discovery runs with one peer found; enterBackground() twice.
        // Expected: not foreground, advertisement withdrawn once, browser stopped once, nothing
        // discovered; the core hears foreground=false twice; the network rule stays as it was.
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        browser.onResults?([service(peer("mac", host: "mac.local"))])
        await settle()
        await sut.enterBackground()
        await sut.enterBackground()
        await settle()
        XCTAssertFalse(sut.isForeground)
        XCTAssertNil(sut.advertised)
        XCTAssertEqual(sut.discovered, [])
        XCTAssertEqual(advertiser.updates, [groupInfo, nil])
        XCTAssertEqual(browser.stops, 1)
        XCTAssertEqual(core.foregroundCalls, [true, false, false])
        XCTAssertTrue(sut.networkAllowed)
    }

    func testNetworkChangesInTheBackgroundReachTheCoreOnly() async {
        // Case: in the background the network goes away and comes back; then the app returns to the foreground.
        // Expected: the core hears false then true while in the background, with no discovery; on
        // foreground discovery starts with the current state.
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        await sut.enterBackground()
        monitor.emit(false)
        await settle()
        monitor.emit(true)
        await settle()
        XCTAssertEqual(Array(core.networkAllowedCalls.suffix(2)), [false, true])
        XCTAssertNil(sut.advertised)
        XCTAssertFalse(browser.running)
        XCTAssertEqual(browser.starts.count, 1, "no browse was started in the background")
        await sut.enterForeground()
        await settle()
        XCTAssertEqual(sut.advertised, groupInfo)
        XCTAssertEqual(browser.starts.count, 2)
    }

    func testForegroundBeforeStartThenStart() async {
        // Case: enterForeground() is called before start(); then start() and the monitor reports Wi-Fi.
        // Expected: before start nothing is discovered (the network is unknown, so not allowed);
        // after start and the first Wi-Fi report, discovery runs.
        build(start: false)
        await sut.enterForeground()
        await settle()
        XCTAssertEqual(core.networkAllowedCalls, [false])
        XCTAssertNil(sut.advertised)
        XCTAssertEqual(browser.starts, [])
        sut.start()
        monitor.emit(true)
        await settle()
        XCTAssertEqual(sut.advertised, groupInfo)
        XCTAssertTrue(browser.running)
    }

    func testManualSyncNowAlwaysReachesTheCore() async {
        // Case: "Sync now" pressed off Wi-Fi and on Wi-Fi.
        // Expected: each press calls the core once (the core decides what it can do).
        await sut.syncNow()
        XCTAssertEqual(core.syncNowCalls, 1)
        monitor.emit(true)
        await settle()
        await sut.syncNow()
        XCTAssertEqual(core.syncNowCalls, 2)
    }

    // MARK: Inputs that do not change

    func testSettingTheSameOverrideOrEntitlementDoesNothing() async {
        // Case: assign the values the properties already have (override nil → nil, entitled true → true),
        // then real changes, then the same values again.
        // Expected: only real changes make the coordinator re-apply the rule: the core is called
        // exactly once per real change.
        sut.networkOverride = nil
        sut.syncEntitled = true
        await settle()
        XCTAssertEqual(core.networkAllowedCalls, [])
        sut.networkOverride = true
        await settle()
        sut.networkOverride = true
        await settle()
        XCTAssertEqual(core.networkAllowedCalls, [true])
        sut.syncEntitled = false
        await settle()
        sut.syncEntitled = false
        await settle()
        XCTAssertEqual(core.networkAllowedCalls, [true, false])
    }

    func testSwitchingBetweenWiFiNetworksKeepsDiscoveryRunning() async {
        // Case: discovery runs; the monitor reports "allowed" again (a switch to another Wi-Fi network).
        // Expected: the core hears the rule again (so it can reconnect); the advertisement and the
        // browser are left running untouched (one advertise, one browse start, no stop).
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        let callsBefore = core.networkAllowedCalls.count
        monitor.emit(true)
        await settle()
        XCTAssertEqual(core.networkAllowedCalls.count, callsBefore + 1)
        XCTAssertEqual(core.networkAllowedCalls.last, true)
        XCTAssertEqual(advertiser.updates, [groupInfo])
        XCTAssertEqual(browser.starts.count, 1)
        XCTAssertEqual(browser.stops, 0)
    }

    // MARK: Advertisement

    func testAdvertisementFollowsTheCore() async {
        // Case: while discovering, the core's info changes (new group tag), stays the same, becomes
        // nil, stays nil, and comes back; each time a core event asks for a refresh.
        // Expected: the advertiser is updated only on real changes: info → new info → nil → info (4 updates in total).
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        let rotated = DiscoveryInfo(serviceType: "_localpocket._tcp", instanceName: "LocalPocket-me", port: 47_600, txt: ["v": "1", "g": "ffff00"])
        core.info = rotated
        core.send(.membersChanged)
        await settle()
        core.send(.syncStatusChanged)   // unchanged info
        await settle()
        core.info = nil
        core.send(.removedFromGroup)
        await settle()
        core.send(.membersChanged)      // still nil
        await settle()
        core.info = noGroupInfo
        core.send(.membersChanged)
        await settle()
        XCTAssertEqual(advertiser.updates, [groupInfo, rotated, nil, noGroupInfo])
        XCTAssertEqual(sut.advertised, noGroupInfo)
        XCTAssertTrue(browser.running, "browsing continues while the core advertises nothing")
        XCTAssertEqual(browser.stops, 0)
    }

    func testOnlyGroupAndStatusEventsRefreshTheAdvertisement() async {
        // Case: each kind of core event is sent once while discovering.
        // Expected: membersChanged, syncStatusChanged and removedFromGroup each ask the core for its
        // discovery info once; the 7 other events do not.
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        let refreshing: [CoreEvent] = [.membersChanged, .syncStatusChanged, .removedFromGroup]
        let ignored: [CoreEvent] = [.libraryChanged, .historyChanged, .itemArrived(id: "a", title: "t", fromDevice: "Mac"),
                                    .transferProgress(favoriteId: "a", done: 1, total: 2), .transferFinished(favoriteId: "a", ok: true),
                                    .transferPaused(favoriteId: "a", reason: .disconnected), .versionMismatch(deviceName: "Mac")]
        for event in refreshing {
            let before = core.discoveryInfoCalls
            core.send(event)
            await settle()
            XCTAssertEqual(core.discoveryInfoCalls, before + 1, "\(event)")
        }
        for event in ignored {
            let before = core.discoveryInfoCalls
            core.send(event)
            await settle()
            XCTAssertEqual(core.discoveryInfoCalls, before, "\(event)")
        }
    }

    func testCoreIsNotAskedForDiscoveryInfoWhenDiscoveryIsOff() async {
        // Case: refreshAdvertisement() in the background on Wi-Fi, and in the foreground off Wi-Fi.
        // Expected: the core is not asked at all and nothing is advertised.
        monitor.emit(true)
        await settle()
        await sut.refreshAdvertisement()
        XCTAssertEqual(core.discoveryInfoCalls, 0, "background")
        monitor.emit(false)
        await sut.enterForeground()
        await settle()
        await sut.refreshAdvertisement()
        XCTAssertEqual(core.discoveryInfoCalls, 0, "foreground, off Wi-Fi")
        XCTAssertEqual(advertiser.updates.count, 0)
    }

    func testGoingToBackgroundWhileTheCoreAnswersDoesNotAdvertise() async {
        // Case: the core is slow to answer discoveryInfo(); while it is thinking the app goes to the background.
        // Expected: when the answer arrives it is discarded: nothing is advertised.
        monitor.emit(true)
        await settle()
        core.holdDiscoveryInfo = true
        let entering = Task { await self.sut.enterForeground() }
        let asked = await waitUntil { self.core.discoveryInfoCalls == 1 }
        XCTAssertTrue(asked)
        await sut.enterBackground()
        core.releaseDiscoveryInfo()
        await entering.value
        await settle()
        XCTAssertNil(sut.advertised)
        XCTAssertTrue(advertiser.updates.allSatisfy { $0 == nil }, "no advertisement was published: \(advertiser.updates)")
        XCTAssertNil(advertiser.current)
    }

    // MARK: Browser

    func testBrowserUsesTheAdvertisedServiceTypeOrTheDefault() async {
        // Case: the core advertises a custom service type; another core advertises nothing.
        // Expected: the browser is started with the advertised type, or with "_localpocket._tcp" when
        // nothing is advertised.
        build(info: DiscoveryInfo(serviceType: "_lp-test._tcp", instanceName: "x", port: 1, txt: [:]))
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        XCTAssertEqual(browser.starts, ["_lp-test._tcp"])
        build(info: nil)
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        XCTAssertEqual(browser.starts, ["_localpocket._tcp"])
    }

    func testLosingTheNetworkClearsPeersAndTellsTheCore() async {
        // Case: two peers are found; then Wi-Fi is lost.
        // Expected: the browser is stopped, `discovered` is empty and the core is told there are no peers.
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        let a = peer("mac", host: "mac.local"), b = peer("ipad", host: "ipad.local")
        browser.onResults?([service(a), service(b)])
        await settle()
        XCTAssertEqual(core.peersCalls.last, [a, b])
        monitor.emit(false)
        await settle()
        XCTAssertEqual(sut.discovered, [])
        XCTAssertEqual(core.peersCalls.last, [])
        XCTAssertEqual(browser.stops, 1)
    }

    func testBrowseResultsAddUpdateRemoveAndDuplicate() async {
        // Case: successive browse results: [A] → [A, B] → [A renamed, B] → [B] → [B, B] → [].
        // Expected: `discovered` and the list given to the core equal each result as delivered, in
        // order (a duplicate entry is passed on as is; the browser already merges interfaces).
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        let a = peer("mac", host: "mac.local"), b = peer("ipad", host: "ipad.local")
        var renamed = a
        renamed.name = "Studio Mac"
        let steps: [[PeerEndpoint]] = [[a], [a, b], [renamed, b], [b], [b, b], []]
        for (i, step) in steps.enumerated() {
            browser.onResults?(step.map(service))
            await settle()
            XCTAssertEqual(sut.discovered, step, "step \(i)")
            XCTAssertEqual(core.peersCalls.last, step, "step \(i)")
        }
        XCTAssertEqual(core.peersCalls, steps)
    }

    func testOwnAdvertisementIsRecognisedByInstanceNameOnly() async {
        // Case: results contain a service with our instance name but another host, and a service on
        // our host and port with another instance name.
        // Expected: only the one with our instance name is dropped.
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        let mine = DiscoveredService(instanceName: "LocalPocket-me", endpoint: peer("me", host: "elsewhere.local"))
        let lookalike = DiscoveredService(instanceName: "LocalPocket-other", endpoint: PeerEndpoint(host: "me.local", port: 47_600, name: "Me too", kind: .iphone, shortCode: nil, groupTag: nil))
        browser.onResults?([mine, lookalike])
        await settle()
        XCTAssertEqual(sut.discovered, [lookalike.endpoint])
    }

    func testNothingIsFilteredWhileTheCoreAdvertisesNothing() async {
        // Case: the core advertises nothing (so this device has no instance name on the network);
        // results arrive.
        // Expected: every result is passed on.
        build(info: nil)
        monitor.emit(true)
        await sut.enterForeground()
        await settle()
        let a = peer("me", host: "a.local"), b = peer("mac", host: "b.local")
        browser.onResults?([service(a), service(b)])
        await settle()
        XCTAssertEqual(sut.discovered, [a, b])
    }

    func testBrowserStatesAreExposed() {
        // Case: the browser reports each of its states.
        // Expected: `browserState` shows exactly that state.
        let states: [BrowserState] = [.browsing, .permissionDenied, .waiting("no network"), .failed("-65563"), .idle]
        for state in states {
            browser.onStateChange?(state)
            XCTAssertEqual(sut.browserState, state)
        }
    }

    // MARK: With real collaborators

    func testSubscriptionStateDrivesTheGate() async {
        // Case: the app wiring: `syncEntitled = subscription.allowsPaidFeatures` for an inactive, a
        // checking, a trial and an always-unlocked subscription (Wi-Fi, foreground).
        // Expected: inactive → no discovery and the core hears false; checking, trial and unlocked → discovery.
        let table: [(String, Subscription, Bool)] = [
            ("inactive", Subscription(alwaysUnlocked: false, forced: .inactive), false),
            ("checking", Subscription(alwaysUnlocked: false, forced: .checking), true),
            ("trial", Subscription(alwaysUnlocked: false, forced: .active(expires: nil, inTrial: true)), true),
            ("unlocked", Subscription(alwaysUnlocked: true), true),
            ("unlocked but forced inactive", Subscription(alwaysUnlocked: true, forced: .inactive), true),
        ]
        for (label, subscription, expected) in table {
            build()
            sut.syncEntitled = subscription.allowsPaidFeatures
            monitor.emit(true)
            await sut.enterForeground()
            await settle()
            XCTAssertEqual(sut.networkAllowed, expected, label)
            XCTAssertEqual(core.networkAllowedCalls.last, expected, label)
            XCTAssertEqual(browser.running, expected, label)
            XCTAssertEqual(sut.advertised != nil, expected, label)
        }
    }

    func testMockCoreInAGroupAndWithoutOne() async {
        // Case: the coordinator drives a MockCore that is in a group, and one that is not (onboarding:
        // the device has to be findable to join).
        // Expected: both advertise "_localpocket._tcp" on port 47600 with TXT v=1 while allowed;
        // off Wi-Fi the core reports waitingForWiFi (in a group) or noGroup and nothing is advertised.
        for (inGroup, offPhase) in [(true, SyncPhase.waitingForWiFi), (false, SyncPhase.noGroup)] {
            let mock = MockCore(deviceName: "iPhone", kind: .iphone, hasGroup: inGroup)
            let adv = FakeAdvertiser(), mon = CountingMonitor()
            let c = SyncCoordinator(core: CoreAdapter(mock), monitor: mon, advertiser: adv, browser: RecordingBrowser())
            c.start()
            mon.emit(true)
            await c.enterForeground()
            let advertised = await waitUntil { c.advertised != nil }
            XCTAssertTrue(advertised, "in group: \(inGroup)")
            XCTAssertEqual(c.advertised, DiscoveryInfo(serviceType: "_localpocket._tcp", instanceName: "LocalPocket-\(mock.deviceId.prefix(6))",
                                                       port: 47_600, txt: ["v": "1"]), "in group: \(inGroup)")
            mon.emit(false)
            let withdrawn = await waitUntil { c.advertised == nil }
            XCTAssertTrue(withdrawn, "in group: \(inGroup)")
            let phase = await mock.syncStatus().phase
            XCTAssertEqual(phase, offPhase, "in group: \(inGroup)")
            c.shutdown()
        }
    }

    func testMockCorePhoneThroughBackgroundAndBack() async {
        // Case: the coordinator drives an iPhone MockCore on Wi-Fi: foreground, background, foreground.
        // Expected: advertised in the foreground; in the background nothing is advertised and the
        // core itself also reports no discovery info (a phone's network gate closes in the
        // background, as in the Rust core); back in the foreground the same advertisement returns.
        let mock = MockCore(deviceName: "iPhone", kind: .iphone)
        let adv = FakeAdvertiser(), mon = CountingMonitor()
        let c = SyncCoordinator(core: CoreAdapter(mock), monitor: mon, advertiser: adv, browser: RecordingBrowser())
        defer { c.shutdown() }
        c.start()
        mon.emit(true)
        await c.enterForeground()
        let expected = DiscoveryInfo(serviceType: "_localpocket._tcp", instanceName: "LocalPocket-\(mock.deviceId.prefix(6))", port: 47_600, txt: ["v": "1"])
        let first = await waitUntil { c.advertised == expected }
        XCTAssertTrue(first)
        await c.enterBackground()
        XCTAssertNil(c.advertised)
        let coreInfo = await mock.discoveryInfo()
        XCTAssertNil(coreInfo)
        await c.enterForeground()
        let again = await waitUntil { c.advertised == expected }
        XCTAssertTrue(again)
    }

    private func waitUntil(timeout: TimeInterval = 5, _ condition: @escaping @MainActor () -> Bool) async -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if condition() { return true }
            try? await Task.sleep(for: .milliseconds(2))
        }
        return condition()
    }
}

// MARK: Fakes

/// A `SyncControllable` that records every call in order and can hold `discoveryInfo()` open.
final class ScriptedSyncCore: SyncControllable, @unchecked Sendable {
    private let lock = NSLock()
    private var _info: DiscoveryInfo?
    private var _log: [String] = []
    private var _network: [Bool] = []
    private var _foreground: [Bool] = []
    private var _peers: [[PeerEndpoint]] = []
    private var _syncNow = 0
    private var _discoveryCalls = 0
    private var _subscriptions = 0
    private var conts: [AsyncStream<CoreEvent>.Continuation] = []
    private var _hold = false
    private var waiters: [CheckedContinuation<Void, Never>] = []

    init(info: DiscoveryInfo?) { _info = info }

    var info: DiscoveryInfo? {
        get { lock.withLock { _info } }
        set { lock.withLock { _info = newValue } }
    }
    var log: [String] { lock.withLock { _log } }
    var networkAllowedCalls: [Bool] { lock.withLock { _network } }
    var foregroundCalls: [Bool] { lock.withLock { _foreground } }
    var peersCalls: [[PeerEndpoint]] { lock.withLock { _peers } }
    var syncNowCalls: Int { lock.withLock { _syncNow } }
    var discoveryInfoCalls: Int { lock.withLock { _discoveryCalls } }
    var eventSubscriptions: Int { lock.withLock { _subscriptions } }
    var holdDiscoveryInfo: Bool {
        get { lock.withLock { _hold } }
        set { lock.withLock { _hold = newValue } }
    }

    func releaseDiscoveryInfo() {
        let w: [CheckedContinuation<Void, Never>] = lock.withLock { _hold = false; let w = waiters; waiters = []; return w }
        w.forEach { $0.resume() }
    }

    func events() -> AsyncStream<CoreEvent> {
        AsyncStream { c in lock.withLock { _subscriptions += 1; _log.append("events"); conts.append(c) } }
    }
    func send(_ e: CoreEvent) { lock.withLock { conts }.forEach { $0.yield(e) } }
    func setNetworkAllowed(_ a: Bool) async { lock.withLock { _network.append(a); _log.append("network \(a)") } }
    func discoveryInfo() async -> DiscoveryInfo? {
        let hold: Bool = lock.withLock { _discoveryCalls += 1; _log.append("discoveryInfo"); return _hold }
        if hold {
            await withCheckedContinuation { (c: CheckedContinuation<Void, Never>) in
                let resumeNow: Bool = lock.withLock {
                    if _hold { waiters.append(c); return false }
                    return true
                }
                if resumeNow { c.resume() }
            }
        }
        return lock.withLock { _info }
    }
    func peersChanged(_ e: [PeerEndpoint]) async { lock.withLock { _peers.append(e); _log.append("peers \(e.count)") } }
    func setForeground(_ f: Bool) async { lock.withLock { _foreground.append(f); _log.append("foreground \(f)") } }
    func syncNow() async { lock.withLock { _syncNow += 1; _log.append("syncNow") } }
}

/// A monitor that counts start/stop and can deliver a late callback after `stop()` (as a real
/// `NWPathMonitor` update that was already on its way does).
@MainActor
final class CountingMonitor: NetworkPathProviding {
    var isAllowed = false
    private(set) var starts = 0
    private(set) var stops = 0
    private var onChange: (@MainActor (Bool) -> Void)?
    private var lastHandler: (@MainActor (Bool) -> Void)?
    func start(onChange: @escaping @MainActor (Bool) -> Void) { starts += 1; self.onChange = onChange; lastHandler = onChange }
    func stop() { stops += 1; onChange = nil }
    func emit(_ v: Bool) { isAllowed = v; onChange?(v) }
    func fireEvenIfStopped(_ v: Bool) { isAllowed = v; lastHandler?(v) }
}

/// A browser that records what it was asked to do.
@MainActor
final class RecordingBrowser: ServiceBrowsing {
    var onResults: (([DiscoveredService]) -> Void)?
    var onStateChange: ((BrowserState) -> Void)?
    private(set) var starts: [String] = []
    private(set) var stops = 0
    private(set) var running = false
    func start(serviceType: String) { starts.append(serviceType); running = true }
    func stop() { stops += 1; running = false }
}

extension FakeAdvertiser {
    /// What is published now according to the calls received.
    var current: DiscoveryInfo? { updates.last ?? nil }
}
