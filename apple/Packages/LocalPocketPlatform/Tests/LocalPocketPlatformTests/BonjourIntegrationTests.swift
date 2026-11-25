import XCTest
import LocalPocketKit
@testable import LocalPocketPlatform

/// Real DNS-SD round trip: advertise with `BonjourAdvertiser`, find and resolve with `BonjourBrowser`.
/// Opt-in (`LP_BONJOUR_IT=1 swift test`) because it needs mDNS on the host and may trigger the
/// macOS Local Network prompt.
@MainActor
final class BonjourIntegrationTests: XCTestCase {
    func testAdvertiseThenBrowseAndResolve() async throws {
        try XCTSkipUnless(ProcessInfo.processInfo.environment["LP_BONJOUR_IT"] == "1", "set LP_BONJOUR_IT=1 to run")
        let instance = "LocalPocket-it-\(Int.random(in: 1000...9999))"
        let advertiser = BonjourAdvertiser()
        advertiser.update(DiscoveryInfo(serviceType: "_localpocket._tcp", instanceName: instance, port: 47_999,
                                        txt: ["v": "1", "k": "mac", "n": "Mac", "c": "IT42"]))
        let browser = BonjourBrowser()
        let found = expectation(description: "resolved")
        var endpoint: PeerEndpoint?
        browser.onResults = { services in
            if let s = services.first(where: { $0.instanceName == instance }), endpoint == nil {
                endpoint = s.endpoint
                found.fulfill()
            }
        }
        browser.start(serviceType: "_localpocket._tcp")
        await fulfillment(of: [found], timeout: 15)
        XCTAssertEqual(endpoint?.port, 47_999)
        XCTAssertEqual(endpoint?.kind, .mac)
        XCTAssertEqual(endpoint?.shortCode, "IT42")
        XCTAssertFalse(endpoint?.host.isEmpty ?? true)

        // TXT-only change is applied in place.
        advertiser.update(DiscoveryInfo(serviceType: "_localpocket._tcp", instanceName: instance, port: 47_999,
                                        txt: ["v": "1", "k": "mac", "n": "Mac", "c": "IT43"]))
        XCTAssertNil(advertiser.lastError)
        browser.stop()
        advertiser.update(nil)
        XCTAssertNil(advertiser.current)
    }
}
