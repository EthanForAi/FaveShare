import XCTest
import LocalPocketKit
@testable import LocalPocketPlatform

final class DiscoveryTXTTests: XCTestCase {
    // Case: encode then decode a TXT dictionary with keys v, k, n, c, g.
    // Expected: the decoded dictionary equals the original.
    func testRoundTrip() {
        let txt = ["v": "1", "k": "mac", "n": "Mac", "c": "4F2K", "g": "a1b2c3d4e5f60718"]
        XCTAssertEqual(DiscoveryTXT.decode(DiscoveryTXT.encode(txt)), txt)
    }

    // Case: encode ["v": "1", "k": "mac"].
    // Expected: bytes [5]"k=mac"[3]"v=1" (keys sorted, each entry length-prefixed).
    func testEncodingIsSortedAndLengthPrefixed() {
        let data = DiscoveryTXT.encode(["v": "1", "k": "mac"])
        XCTAssertEqual([UInt8](data), [5] + Array("k=mac".utf8) + [3] + Array("v=1".utf8))
    }

    // Case: encode an empty dictionary; decode the single byte [0].
    // Expected: encoding is [0]; decoding gives [:].
    func testEmptyDictionaryEncodesOneEmptyString() {
        XCTAssertEqual([UInt8](DiscoveryTXT.encode([:])), [0])
        XCTAssertEqual(DiscoveryTXT.decode(Data([0])), [:])
    }

    // Case: encode a 300-character "n" value alongside "v" = "1", then decode.
    // Expected: only ["v": "1"] survives; the oversized entry is dropped.
    func testOversizedEntriesAreDropped() {
        let long = String(repeating: "x", count: 300)
        XCTAssertEqual(DiscoveryTXT.decode(DiscoveryTXT.encode(["n": long, "v": "1"])), ["v": "1"])
    }

    // Case: decode entries "K=mac", "k=iphone", "flag", "v=1=2".
    // Expected: ["k": "mac", "flag": "", "v": "1=2"] (keys lowercased, first wins, bare key is "",
    // value split at the first "=").
    func testDecodeIsCaseInsensitiveFirstWinsAndHandlesBareKeys() {
        var d = Data()
        for s in ["K=mac", "k=iphone", "flag", "v=1=2"] { d.append(UInt8(s.utf8.count)); d.append(contentsOf: Array(s.utf8)) }
        XCTAssertEqual(DiscoveryTXT.decode(d), ["k": "mac", "flag": "", "v": "1=2"])
    }

    // Case: decode "v=1" followed by an entry claiming 9 bytes but holding 3.
    // Expected: ["v": "1"]; the truncated tail is ignored.
    func testDecodeIgnoresTruncatedTail() {
        var d = Data([3]) + Data("v=1".utf8)
        d.append(9); d.append(contentsOf: Array("k=m".utf8)) // claims 9 bytes, has 3
        XCTAssertEqual(DiscoveryTXT.decode(d), ["v": "1"])
    }

    // Case: endpoint from host "Studio-Mac.local.", port 47600 and a full TXT record.
    // Expected: host "Studio-Mac.local" (trailing dot cut), port 47600, kind .mac, name "MacBook",
    // shortCode "4F2K", groupTag "abcd", id "Studio-Mac.local:47600", instanceName nil.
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
    // Case: TXT with "i" = "1"; TXT without "i"; TXT with "I" = "0".
    // Expected: acceptsInvites is true, false, false.
    func testInviteSupportFlag() {
        let new = DiscoveryTXT.endpoint(host: "phone.local.", port: 1, txt: ["k": "iphone", "n": "iPhone 17", "i": "1"])
        XCTAssertTrue(new.acceptsInvites)
        let old = DiscoveryTXT.endpoint(host: "mac.local", port: 1, txt: ["k": "mac", "n": "Mac"])
        XCTAssertFalse(old.acceptsInvites)
        let odd = DiscoveryTXT.endpoint(host: "mac.local", port: 1, txt: ["I": "0"])
        XCTAssertFalse(odd.acceptsInvites)
    }

    /// 1.2: TXT `j=1` marks devices in a group that take "Ask to join" requests; older ones lack it.
    // Case: TXT with "j" = "1" (and "i" = "1"); TXT with "i" only (1.1, or in no group); TXT with
    // "J" = "1" (keys are case-insensitive); TXT with "j" = "0".
    // Expected: acceptsJoinRequests is true, false, true, false; acceptsInvites is unaffected.
    func testJoinRequestFlag() {
        let member = DiscoveryTXT.endpoint(host: "mac.local", port: 1, txt: ["k": "mac", "i": "1", "j": "1"])
        XCTAssertTrue(member.acceptsJoinRequests)
        XCTAssertTrue(member.acceptsInvites)
        let older = DiscoveryTXT.endpoint(host: "mac.local", port: 1, txt: ["k": "mac", "i": "1"])
        XCTAssertFalse(older.acceptsJoinRequests)
        XCTAssertTrue(older.acceptsInvites)
        let upper = DiscoveryTXT.endpoint(host: "mac.local", port: 1, txt: ["J": "1"])
        XCTAssertTrue(upper.acceptsJoinRequests)
        let off = DiscoveryTXT.endpoint(host: "mac.local", port: 1, txt: ["j": "0"])
        XCTAssertFalse(off.acceptsJoinRequests)
    }

    // Case: endpoint built with instanceName "lp-7f3a9c".
    // Expected: instanceName "lp-7f3a9c"; id stays "m.local:1" (host:port).
    func testEndpointCarriesInstanceName() {
        let e = DiscoveryTXT.endpoint(host: "m.local", port: 1, txt: ["k": "mac"], instanceName: "lp-7f3a9c")
        XCTAssertEqual(e.instanceName, "lp-7f3a9c")
        XCTAssertEqual(e.id, "m.local:1", "identity for lists stays host:port")
    }

    // Case: TXT with long keys "kind" = "IPHONE", "code" = " 7Q1 " and no name; then kind "toaster"
    // with a name made only of control characters and spaces.
    // Expected: kind .iphone, name "iPhone", shortCode "7Q1", groupTag nil; then kind .other, name "Device".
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

    // Case: a 100-character name in TXT.
    // Expected: the endpoint name is cut to 64 characters.
    func testNamesAreTrimmedAndBounded() {
        let e = DiscoveryTXT.endpoint(host: "h", port: 1, txt: ["k": "mac", "n": String(repeating: "M", count: 100)])
        XCTAssertEqual(e.name.count, 64)
    }
}

final class NetworkPolicyTests: XCTestCase {
    // TC40: a phone on mobile data does not sync; Wi-Fi (including a joined hotspot) does.
    // Case: phone policy against Wi-Fi, Wi-Fi + cellular, Wi-Fi + other, cellular, cellular + other,
    // wired, loopback and no interface.
    // Expected: allowed only for the three sets that include Wi-Fi; false for all others.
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

    // Case: desktop policy against Wi-Fi, wired, cellular, other and no interface.
    // Expected: true for Wi-Fi and wired; false for cellular, other and empty.
    func testDesktopAllowsWiFiAndEthernet() {
        let p = NetworkPolicy.desktop
        XCTAssertTrue(p.allows([.wifi]))
        XCTAssertTrue(p.allows([.wired]))
        XCTAssertFalse(p.allows([.cellular]))
        XCTAssertFalse(p.allows([.other]))
        XCTAssertFalse(p.allows([]))
    }

    // Case: simulator policy against wired and cellular.
    // Expected: wired allowed, cellular not.
    func testSimulatorBehavesLikeTheHostMac() {
        XCTAssertTrue(NetworkPolicy.simulator.allows([.wired]))
        XCTAssertFalse(NetworkPolicy.simulator.allows([.cellular]))
    }

    // Case: phone-policy monitor fed paths [cellular], [wifi], [wifi, cellular].
    // Expected: callbacks [false, true, true]; isAllowed true; interfaces [.wifi, .cellular].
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
