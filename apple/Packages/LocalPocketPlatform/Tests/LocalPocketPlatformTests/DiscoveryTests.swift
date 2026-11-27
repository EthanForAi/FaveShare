import XCTest
import LocalPocketKit
@testable import LocalPocketPlatform

final class DiscoveryTXTTests: XCTestCase {
    func testRoundTrip() {
        let txt = ["v": "1", "k": "mac", "n": "Mac", "c": "4F2K", "g": "a1b2c3d4e5f60718"]
        XCTAssertEqual(DiscoveryTXT.decode(DiscoveryTXT.encode(txt)), txt)
    }

    func testEncodingIsSortedAndLengthPrefixed() {
        let data = DiscoveryTXT.encode(["v": "1", "k": "mac"])
        XCTAssertEqual([UInt8](data), [5] + Array("k=mac".utf8) + [3] + Array("v=1".utf8))
    }

    func testEmptyDictionaryEncodesOneEmptyString() {
        XCTAssertEqual([UInt8](DiscoveryTXT.encode([:])), [0])
        XCTAssertEqual(DiscoveryTXT.decode(Data([0])), [:])
    }

    func testOversizedEntriesAreDropped() {
        let long = String(repeating: "x", count: 300)
        XCTAssertEqual(DiscoveryTXT.decode(DiscoveryTXT.encode(["n": long, "v": "1"])), ["v": "1"])
    }

    func testDecodeIsCaseInsensitiveFirstWinsAndHandlesBareKeys() {
        var d = Data()
        for s in ["K=mac", "k=iphone", "flag", "v=1=2"] { d.append(UInt8(s.utf8.count)); d.append(contentsOf: Array(s.utf8)) }
        XCTAssertEqual(DiscoveryTXT.decode(d), ["k": "mac", "flag": "", "v": "1=2"])
    }

    func testDecodeIgnoresTruncatedTail() {
        var d = Data([3]) + Data("v=1".utf8)
        d.append(9); d.append(contentsOf: Array("k=m".utf8)) // claims 9 bytes, has 3
        XCTAssertEqual(DiscoveryTXT.decode(d), ["v": "1"])
    }

    func testEndpointMapping() {
        let e = DiscoveryTXT.endpoint(host: "Studio-Mac.local.", port: 47_600, txt: ["v": "1", "k": "mac", "n": "MacBook", "c": "4F2K", "g": "abcd"])
        XCTAssertEqual(e.host, "Studio-Mac.local")
        XCTAssertEqual(e.port, 47_600)
        XCTAssertEqual(e.kind, .mac)
        XCTAssertEqual(e.name, "MacBook")
        XCTAssertEqual(e.shortCode, "4F2K")
        XCTAssertEqual(e.groupTag, "abcd")
        XCTAssertEqual(e.id, "Studio-Mac.local:47600")
        XCTAssertNil(e.instanceName)
    }

    /// APP-01: TXT `i=1` marks devices that accept nearby invites (1.1); older ones lack it.
    func testInviteSupportFlag() {
        let new = DiscoveryTXT.endpoint(host: "phone.local.", port: 1, txt: ["k": "iphone", "n": "iPhone 17", "i": "1"])
        XCTAssertTrue(new.acceptsInvites)
        let old = DiscoveryTXT.endpoint(host: "mac.local", port: 1, txt: ["k": "mac", "n": "Mac"])
        XCTAssertFalse(old.acceptsInvites)
        let odd = DiscoveryTXT.endpoint(host: "mac.local", port: 1, txt: ["I": "0"])
        XCTAssertFalse(odd.acceptsInvites)
    }

    func testEndpointCarriesInstanceName() {
        let e = DiscoveryTXT.endpoint(host: "m.local", port: 1, txt: ["k": "mac"], instanceName: "lp-7f3a9c")
        XCTAssertEqual(e.instanceName, "lp-7f3a9c")
        XCTAssertEqual(e.id, "m.local:1", "identity for lists stays host:port")
    }

    func testEndpointFallbacksForStrangers() {
        // §8.5: a device that is not in a group shows as "Mac"/"iPhone" plus a short code.
        let e = DiscoveryTXT.endpoint(host: "x.local", port: 1, txt: ["kind": "IPHONE", "code": " 7Q1 "])
        XCTAssertEqual(e.kind, .iphone)
        XCTAssertEqual(e.name, "iPhone")
        XCTAssertEqual(e.shortCode, "7Q1")
        XCTAssertNil(e.groupTag)

        let unknown = DiscoveryTXT.endpoint(host: "y", port: 2, txt: ["k": "toaster", "n": "\u{7}\n "])
        XCTAssertEqual(unknown.kind, .other)
        XCTAssertEqual(unknown.name, "Device")
    }

    func testNamesAreTrimmedAndBounded() {
        let e = DiscoveryTXT.endpoint(host: "h", port: 1, txt: ["k": "mac", "n": String(repeating: "M", count: 100)])
        XCTAssertEqual(e.name.count, 64)
    }
}

final class NetworkPolicyTests: XCTestCase {
    // TC40: a phone on mobile data does not sync; Wi-Fi (including a joined hotspot) does.
    func testPhoneAllowsOnlyWiFi() {
        let p = NetworkPolicy.phone
        XCTAssertTrue(p.allows([.wifi]))
        XCTAssertTrue(p.allows([.wifi, .cellular]))
        XCTAssertTrue(p.allows([.wifi, .other]))          // VPN over Wi-Fi
        XCTAssertFalse(p.allows([.cellular]))
        XCTAssertFalse(p.allows([.cellular, .other]))     // VPN over cellular
        XCTAssertFalse(p.allows([.wired]))
        XCTAssertFalse(p.allows([.loopback]))
        XCTAssertFalse(p.allows([]))
    }

    func testDesktopAllowsWiFiAndEthernet() {
        let p = NetworkPolicy.desktop
        XCTAssertTrue(p.allows([.wifi]))
        XCTAssertTrue(p.allows([.wired]))
        XCTAssertFalse(p.allows([.cellular]))
        XCTAssertFalse(p.allows([.other]))
        XCTAssertFalse(p.allows([]))
    }

    func testSimulatorBehavesLikeTheHostMac() {
        XCTAssertTrue(NetworkPolicy.simulator.allows([.wired]))
        XCTAssertFalse(NetworkPolicy.simulator.allows([.cellular]))
    }

    @MainActor
    func testMonitorAppliesPolicyAndReportsEveryPath() {
        let m = NetworkMonitor(policy: .phone)
        var seen: [Bool] = []
        m.start { seen.append($0) }
        m.stop()
        seen.removeAll()
        m.apply([.cellular])
        m.apply([.wifi])
        m.apply([.wifi, .cellular])
        XCTAssertEqual(seen, [false, true, true])
        XCTAssertTrue(m.isAllowed)
        XCTAssertEqual(m.interfaces, [.wifi, .cellular])
    }
}
