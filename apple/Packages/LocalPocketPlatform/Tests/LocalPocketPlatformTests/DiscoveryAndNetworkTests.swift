import XCTest
import Network
import LocalPocketKit
@testable import LocalPocketPlatform

/// DiscoveryTXT wire format and endpoint mapping beyond the basics in `DiscoveryTests.swift`.
final class DiscoveryTXTWireTests: XCTestCase {
    private func entry(_ s: String) -> [UInt8] { [UInt8(s.utf8.count)] + Array(s.utf8) }
    private func rdata(_ entries: [String]) -> Data { Data(entries.flatMap(entry)) }

    func testConstants() {
        // Case: the service type and TXT keys.
        // Expected: "_localpocket._tcp" and the one-letter keys v, k, n, c, g.
        XCTAssertEqual(DiscoveryTXT.serviceType, "_localpocket._tcp")
        XCTAssertEqual([DiscoveryTXT.versionKey, DiscoveryTXT.kindKey, DiscoveryTXT.nameKey, DiscoveryTXT.codeKey, DiscoveryTXT.groupTagKey],
                       ["v", "k", "n", "c", "g"])
    }

    func testEncodeBoundaryAt255Bytes() {
        // Case: entries of exactly 255 bytes ("n=" + 253 characters) and 256 bytes; a 255-byte entry
        // made of 3-byte characters; a value with multi-byte characters just over the limit.
        // Expected: 255 bytes is kept (length byte 255), 256 is dropped; sizes count UTF-8 bytes, not characters.
        let fits = String(repeating: "x", count: 253)
        let data = DiscoveryTXT.encode(["n": fits])
        XCTAssertEqual(data.count, 256)
        XCTAssertEqual(data.first, 255)
        XCTAssertEqual(DiscoveryTXT.decode(data), ["n": fits])
        XCTAssertEqual([UInt8](DiscoveryTXT.encode(["n": fits + "x"])), [0], "256 bytes: dropped, leaving the empty record")
        let cjk84 = String(repeating: "课", count: 84)   // 252 bytes + "n=" = 254
        XCTAssertEqual(DiscoveryTXT.decode(DiscoveryTXT.encode(["n": cjk84])), ["n": cjk84])
        let cjk85 = String(repeating: "课", count: 85)   // 255 bytes + "n=" = 257
        XCTAssertEqual(DiscoveryTXT.decode(DiscoveryTXT.encode(["n": cjk85])), [:])
    }

    func testEncodeSkipsUnusableKeysAndKeepsEmptyValues() {
        // Case: an empty key, a key containing "=", and a key with an empty value.
        // Expected: the first two are left out; "c=" is written with an empty value.
        let data = DiscoveryTXT.encode(["": "x", "a=b": "y", "c": "", "v": "1"])
        XCTAssertEqual([UInt8](data), entry("c=") + entry("v=1"))
        XCTAssertEqual(DiscoveryTXT.decode(data), ["c": "", "v": "1"])
        XCTAssertEqual([UInt8](DiscoveryTXT.encode(["": "x", "a=b": "y"])), [0], "nothing usable: one empty string")
    }

    func testEncodeIsDeterministic() {
        // Case: the same dictionary built in two insertion orders.
        // Expected: identical bytes, entries in key order (c, g, k, n, v).
        var a: [String: String] = [:], b: [String: String] = [:]
        for (k, v) in [("v", "1"), ("k", "mac"), ("n", "Mac"), ("c", "4F2K"), ("g", "ab")] { a[k] = v }
        for (k, v) in [("g", "ab"), ("c", "4F2K"), ("n", "Mac"), ("k", "mac"), ("v", "1")] { b[k] = v }
        XCTAssertEqual(DiscoveryTXT.encode(a), DiscoveryTXT.encode(b))
        XCTAssertEqual([UInt8](DiscoveryTXT.encode(a)), entry("c=4F2K") + entry("g=ab") + entry("k=mac") + entry("n=Mac") + entry("v=1"))
    }

    func testRoundTripWithUnicodeValuesAndExtraKeys() {
        // Case: values with CJK, emoji, spaces and "=" signs, plus keys this version does not know.
        // Expected: decode(encode(x)) == x (unknown keys are kept).
        let txt = ["v": "1", "k": "iphone", "n": "文的 iPhone 📱", "c": "7Q1Z", "g": "00ff", "future": "a=b=c", "x-flag": ""]
        XCTAssertEqual(DiscoveryTXT.decode(DiscoveryTXT.encode(txt)), txt)
    }

    func testDecodeEmptyAndDegenerateInput() {
        // Case: no bytes; only zero-length strings; an empty key ("=x"); a zero-length string between entries.
        // Expected: empty input → empty; zero-length strings are skipped; an entry without a key is dropped.
        XCTAssertEqual(DiscoveryTXT.decode(Data()), [:])
        XCTAssertEqual(DiscoveryTXT.decode(Data([0, 0, 0])), [:])
        XCTAssertEqual(DiscoveryTXT.decode(rdata(["=x", "v=1"])), ["v": "1"])
        XCTAssertEqual(DiscoveryTXT.decode(Data(entry("k=mac") + [0] + entry("v=1"))), ["k": "mac", "v": "1"])
    }

    func testDecodeTruncatedAndOverlongRecords() {
        // Case: a length byte with nothing after it; a length byte larger than the remaining bytes
        // after one good entry; a maximum-length (255) entry.
        // Expected: complete entries before the damage are kept, the damaged tail is ignored; a full
        // 255-byte entry decodes.
        XCTAssertEqual(DiscoveryTXT.decode(Data([5])), [:])
        XCTAssertEqual(DiscoveryTXT.decode(Data(entry("v=1") + [200] + Array("k=mac".utf8))), ["v": "1"])
        let value = String(repeating: "z", count: 253)
        XCTAssertEqual(DiscoveryTXT.decode(Data([255] + Array("n=\(value)".utf8))), ["n": value])
    }

    func testDecodeInvalidUTF8DoesNotCrash() {
        // Case: a value with bytes that are not UTF-8 (0xFF 0xFE), and a key made of such bytes.
        // Expected: invalid bytes become U+FFFD replacement characters; valid entries are unaffected.
        let bad = Data([4, UInt8(ascii: "n"), UInt8(ascii: "="), 0xFF, 0xFE] + entry("v=1") + [3, 0xFF, UInt8(ascii: "="), UInt8(ascii: "x")])
        XCTAssertEqual(DiscoveryTXT.decode(bad), ["n": "\u{FFFD}\u{FFFD}", "v": "1", "\u{FFFD}": "x"])
    }

    func testDecodeKeysAreLowercasedValuesAreNot() {
        // Case: upper-case keys and a mixed-case value; the same key twice in different case.
        // Expected: keys are lower-cased; values keep their case; the first occurrence wins.
        XCTAssertEqual(DiscoveryTXT.decode(rdata(["N=MacBook Pro", "V=1", "n=Other"])), ["n": "MacBook Pro", "v": "1"])
    }

    // MARK: Endpoint mapping

    func testEndpointKindAndDefaultNameForEveryKind() {
        // Case: every device kind in the TXT record (also upper case), no name.
        // Expected: the kind is recognised case-insensitively and the name falls back to the kind's
        // generic name; an unknown or missing kind is "other" / "Device".
        let table: [(String?, DeviceKind, String)] = [
            ("mac", .mac, "Mac"), ("iphone", .iphone, "iPhone"), ("ipad", .ipad, "iPad"), ("windows", .windows, "Windows PC"),
            ("android", .android, "Android"), ("other", .other, "Device"), ("MAC", .mac, "Mac"), ("iPad", .ipad, "iPad"),
            ("watch", .other, "Device"), ("", .other, "Device"), (nil, .other, "Device"),
        ]
        for (raw, kind, name) in table {
            let txt: [String: String] = raw.map { ["k": $0] } ?? [:]
            let e = DiscoveryTXT.endpoint(host: "h.local", port: 1, txt: txt)
            XCTAssertEqual(e.kind, kind, "k=\(raw ?? "nil")")
            XCTAssertEqual(e.name, name, "k=\(raw ?? "nil")")
            XCTAssertEqual(DiscoveryTXT.defaultName(for: kind), name)
        }
    }

    func testEndpointShortKeysWinOverLongAliases() {
        // Case: both the short key and its long alias are present with different values; and only aliases.
        // Expected: short keys win; with only aliases, the aliases are used.
        let both = DiscoveryTXT.endpoint(host: "h", port: 1, txt: ["k": "mac", "kind": "iphone", "n": "Short", "name": "Long",
                                                                  "c": "AAAA", "code": "BBBB", "g": "11", "tag": "22"])
        XCTAssertEqual([both.kind.rawValue, both.name, both.shortCode ?? "", both.groupTag ?? ""], ["mac", "Short", "AAAA", "11"])
        let aliases = DiscoveryTXT.endpoint(host: "h", port: 1, txt: ["kind": "ipad", "name": "Long", "code": "BBBB", "tag": "22"])
        XCTAssertEqual([aliases.kind.rawValue, aliases.name, aliases.shortCode ?? "", aliases.groupTag ?? ""], ["ipad", "Long", "BBBB", "22"])
        let upper = DiscoveryTXT.endpoint(host: "h", port: 1, txt: ["K": "mac", "N": "Upper", "C": "CCCC", "G": "33"])
        XCTAssertEqual([upper.kind.rawValue, upper.name, upper.shortCode ?? "", upper.groupTag ?? ""], ["mac", "Upper", "CCCC", "33"])
    }

    func testEndpointIgnoresTheProtocolVersion() {
        // Case: TXT records with v=1, v=99, v="abc" and no version at all.
        // Expected: all four map to the same endpoint: version checks happen in the core's handshake
        // (CoreEvent.versionMismatch), not in discovery, so a newer device is still listed.
        let base = ["k": "mac", "n": "Mac", "c": "4F2K"]
        let expected = PeerEndpoint(host: "m.local", port: 47_600, name: "Mac", kind: .mac, shortCode: "4F2K", groupTag: nil)
        for version in ["1", "99", "abc", nil] as [String?] {
            var txt = base
            txt["v"] = version
            XCTAssertEqual(DiscoveryTXT.endpoint(host: "m.local", port: 47_600, txt: txt), expected, "v=\(version ?? "missing")")
        }
    }

    func testEndpointSanitizesNamesCodesAndTags() {
        // Case: values with control characters, invisible direction overrides, surrounding spaces, and
        // values longer than their limits.
        // Expected: control and format characters are removed, the rest trimmed; name ≤ 64, code ≤ 12,
        // tag ≤ 64 characters; a value that is empty after cleaning counts as missing.
        let e = DiscoveryTXT.endpoint(host: "h", port: 1, txt: [
            "k": "mac", "n": "  Mac\u{0}Book\n\u{202E} Pro  ", "c": String(repeating: "7", count: 30), "g": String(repeating: "a", count: 100),
        ])
        XCTAssertEqual(e.name, "MacBook Pro")
        XCTAssertEqual(e.shortCode, "777777777777")
        XCTAssertEqual(e.groupTag, String(repeating: "a", count: 64))
        let blank = DiscoveryTXT.endpoint(host: "h", port: 1, txt: ["k": "iphone", "n": " \t\n", "c": "\u{7}", "g": ""])
        XCTAssertEqual(blank.name, "iPhone")
        XCTAssertNil(blank.shortCode)
        XCTAssertNil(blank.groupTag)
        let unicode = DiscoveryTXT.endpoint(host: "h", port: 1, txt: ["n": "文的 iPhone 📱"])
        XCTAssertEqual(unicode.name, "文的 iPhone 📱")
        let long = DiscoveryTXT.endpoint(host: "h", port: 1, txt: ["n": String(repeating: "课", count: 70)])
        XCTAssertEqual(long.name, String(repeating: "课", count: 64), "the limit counts characters")
    }

    func testSanitizeDirectly() {
        // Case: nil, empty, whitespace, a plain value, a value at and over the limit.
        // Expected: nil for nil / empty / blank; otherwise the cleaned value cut to maxLength.
        XCTAssertNil(DiscoveryTXT.sanitize(nil, maxLength: 5))
        XCTAssertNil(DiscoveryTXT.sanitize("", maxLength: 5))
        XCTAssertNil(DiscoveryTXT.sanitize("   ", maxLength: 5))
        XCTAssertEqual(DiscoveryTXT.sanitize("abc", maxLength: 5), "abc")
        XCTAssertEqual(DiscoveryTXT.sanitize("abcde", maxLength: 5), "abcde")
        XCTAssertEqual(DiscoveryTXT.sanitize("abcdef", maxLength: 5), "abcde")
        XCTAssertEqual(DiscoveryTXT.sanitize("abc", maxLength: 0), "")
    }

    func testNormalizedHost() {
        // Case: host names with trailing dots, surrounding spaces, an IPv4 and a scoped IPv6 address.
        // Expected: trailing dots and surrounding spaces are removed; everything else is unchanged.
        let table: [(String, String)] = [
            ("MacBook.local.", "MacBook.local"), ("MacBook.local", "MacBook.local"), ("host...", "host"), ("  mac.local.  ", "mac.local"),
            ("192.168.1.20", "192.168.1.20"), ("fe80::1%en0", "fe80::1%en0"), (".", ""), ("", ""),
        ]
        for (raw, expected) in table { XCTAssertEqual(DiscoveryTXT.normalizedHost(raw), expected, "\"\(raw)\"") }
        XCTAssertEqual(DiscoveryTXT.endpoint(host: " Studio.local. ", port: 9, txt: [:]).id, "Studio.local:9")
    }

    func testEndpointInviteFlagValues() {
        // Case: TXT `i` (accepts nearby invites, 1.1) with every kind of value, in either key case.
        // Expected: true only for exactly "1" (key "i" or "I", since keys are case-insensitive);
        // missing, empty, "0", "true", "yes", " 1", "1 ", "01", "2" → false (an older device).
        let table: [(label: String, txt: [String: String], expected: Bool)] = [
            ("i=1", ["i": "1"], true), ("I=1", ["I": "1"], true), ("with other keys", ["k": "iphone", "n": "iPhone 17", "i": "1"], true),
            ("missing", ["k": "mac"], false), ("empty", ["i": ""], false), ("0", ["i": "0"], false), ("I=0", ["I": "0"], false),
            ("true", ["i": "true"], false), ("yes", ["i": "yes"], false), ("leading space", ["i": " 1"], false),
            ("trailing space", ["i": "1 "], false), ("01", ["i": "01"], false), ("2", ["i": "2"], false),
            ("long-form key is not an alias", ["invites": "1"], false),
        ]
        for row in table {
            XCTAssertEqual(DiscoveryTXT.endpoint(host: "d.local", port: 1, txt: row.txt).acceptsInvites, row.expected, row.label)
        }
    }

    func testInviteFlagOverTheWire() {
        // Case: TXT rdata with `i=1` (as the 1.1 core advertises), with `I=1`, with `i` and no
        // value, and an older device without the key, encoded, decoded and mapped.
        // Expected: the flag survives the round trip (true for i=1 and I=1); "i" without "="
        // decodes to an empty value → false; no key → false. The other fields are unaffected.
        XCTAssertEqual(DiscoveryTXT.invitesKey, "i")
        let full = ["v": "1", "k": "iphone", "n": "iPhone 17", "c": "4821", "i": "1"]
        let decoded = DiscoveryTXT.decode(DiscoveryTXT.encode(full))
        XCTAssertEqual(decoded, full)
        let e = DiscoveryTXT.endpoint(host: "phone.local.", port: 47_600, txt: decoded, instanceName: "lp-1")
        XCTAssertEqual(e, PeerEndpoint(host: "phone.local", port: 47_600, name: "iPhone 17", kind: .iphone, shortCode: "4821", groupTag: nil,
                                       instanceName: "lp-1", acceptsInvites: true))
        let upper = DiscoveryTXT.decode(DiscoveryTXT.encode(["I": "1"]))
        XCTAssertEqual(upper, ["i": "1"])
        XCTAssertTrue(DiscoveryTXT.endpoint(host: "h", port: 1, txt: upper).acceptsInvites)
        let bare = DiscoveryTXT.decode(Data([1, UInt8(ascii: "i")]))
        XCTAssertEqual(bare, ["i": ""])
        XCTAssertFalse(DiscoveryTXT.endpoint(host: "h", port: 1, txt: bare).acceptsInvites)
        let old = DiscoveryTXT.decode(DiscoveryTXT.encode(["v": "1", "k": "mac"]))
        XCTAssertFalse(DiscoveryTXT.endpoint(host: "h", port: 1, txt: old).acceptsInvites)
    }

    func testEndpointPortsAndInstanceName() {
        // Case: the lowest and highest port, with an instance name.
        // Expected: the port and instance name are passed through; the id is "host:port".
        let low = DiscoveryTXT.endpoint(host: "h", port: 0, txt: [:], instanceName: "lp-1")
        XCTAssertEqual(low.port, 0)
        XCTAssertEqual(low.id, "h:0")
        XCTAssertEqual(low.instanceName, "lp-1")
        let high = DiscoveryTXT.endpoint(host: "h", port: 65_535, txt: [:])
        XCTAssertEqual(high.id, "h:65535")
    }
}

/// The Wi-Fi-only rule as a table, the monitor's bookkeeping, and the pure parts of the Bonjour types.
final class NetworkRuleTableTests: XCTestCase {
    func testPolicyTable() {
        // Case: each policy against each relevant set of interfaces that are up (TC40, TC19).
        // Expected: per row (interfaces → phone, desktop, simulator), a phone needs Wi-Fi; a Mac (and
        // the simulator) needs Wi-Fi or Ethernet; cellular, loopback and VPN ("other") alone never count.
        let table: [(Set<InterfaceKind>, phone: Bool, desktop: Bool, simulator: Bool)] = [
            ([], false, false, false),
            ([.wifi], true, true, true),
            ([.wired], false, true, true),
            ([.cellular], false, false, false),
            ([.loopback], false, false, false),
            ([.other], false, false, false),
            ([.wifi, .cellular], true, true, true),
            ([.wifi, .wired], true, true, true),
            ([.wired, .cellular], false, true, true),
            ([.cellular, .other], false, false, false),
            ([.cellular, .loopback, .other], false, false, false),
            ([.wifi, .other], true, true, true),
            ([.wired, .other], false, true, true),
            ([.loopback, .other], false, false, false),
            ([.wifi, .wired, .cellular, .loopback, .other], true, true, true),
        ]
        for row in table {
            XCTAssertEqual(NetworkPolicy.phone.allows(row.0), row.phone, "phone \(row.0)")
            XCTAssertEqual(NetworkPolicy.desktop.allows(row.0), row.desktop, "desktop \(row.0)")
            XCTAssertEqual(NetworkPolicy.simulator.allows(row.0), row.simulator, "simulator \(row.0)")
        }
    }

    func testPolicyRawValuesAndCurrent() {
        // Case: the policy names, and the policy picked for the platform running the tests.
        // Expected: raw values phone / desktop / simulator; on macOS (where `swift test` runs) → desktop.
        XCTAssertEqual([NetworkPolicy.phone, .desktop, .simulator].map(\.rawValue), ["phone", "desktop", "simulator"])
        #if os(macOS)
        XCTAssertEqual(NetworkPolicy.current, .desktop)
        #endif
    }

    func testInterfaceKindMapping() {
        // Case: each NWInterface type.
        // Expected: wifi → wifi, wiredEthernet → wired, cellular → cellular, loopback → loopback, other → other.
        let table: [(NWInterface.InterfaceType, InterfaceKind)] = [(.wifi, .wifi), (.wiredEthernet, .wired), (.cellular, .cellular),
                                                                    (.loopback, .loopback), (.other, .other)]
        for (type, kind) in table { XCTAssertEqual(InterfaceKind(type), kind, "\(type)") }
        XCTAssertEqual([InterfaceKind.wifi, .wired, .cellular, .loopback, .other].map(\.rawValue), ["wifi", "wired", "cellular", "loopback", "other"])
    }

    @MainActor
    func testMonitorStartsNotAllowedAndTracksInterfaces() {
        // Case: a new monitor for each policy; then path updates are applied by hand.
        // Expected: not allowed and no interfaces before the first path; afterwards `isAllowed`
        // follows the policy and `interfaces` holds the last set.
        for policy in [NetworkPolicy.phone, .desktop, .simulator] {
            let m = NetworkMonitor(policy: policy)
            XCTAssertEqual(m.policy, policy)
            XCTAssertFalse(m.isAllowed)
            XCTAssertEqual(m.interfaces, [])
            m.apply([.wired, .loopback])
            XCTAssertEqual(m.isAllowed, policy != .phone, "\(policy)")
            XCTAssertEqual(m.interfaces, [.wired, .loopback])
            m.apply([])
            XCTAssertFalse(m.isAllowed)
            XCTAssertEqual(m.interfaces, [])
        }
    }

    @MainActor
    func testMonitorReportsEveryPathToTheLatestHandlerOnly() {
        // Case: path updates before any handler; then a handler is installed by start(), replaced by
        // a second start(), and the monitor is stopped. (stop() right after start() keeps the system
        // monitor from interfering; updates are applied by hand.)
        // Expected: without a handler nothing is reported; the second start() reports the current
        // value to the new handler at once if the monitor is already running; later updates go to the
        // newest handler only, including updates that repeat the same value.
        let m = NetworkMonitor(policy: .phone)
        m.apply([.wifi])
        XCTAssertTrue(m.isAllowed)
        var first: [Bool] = [], second: [Bool] = []
        m.start { first.append($0) }
        m.start { second.append($0) }
        m.stop()
        XCTAssertEqual(second.first, true, "a second start() while running reports the current value immediately")
        first.removeAll()
        second.removeAll()
        m.apply([.wifi])
        m.apply([.wifi])
        m.apply([.cellular])
        XCTAssertEqual(second, [true, true, false])
        XCTAssertEqual(first, [], "the replaced handler hears nothing more")
        m.stop()   // stopping twice is harmless
        XCTAssertFalse(m.isAllowed)
    }

    @MainActor
    func testPolicyDeniedDetection() {
        // Case: NWBrowser errors: DNS-SD "policy denied" (-65570), another DNS-SD error (-65563), a POSIX error.
        // Expected: only the policy-denied DNS error means "Local Network permission is off".
        XCTAssertTrue(BonjourBrowser.isPolicyDenied(.dns(-65570)))
        XCTAssertFalse(BonjourBrowser.isPolicyDenied(.dns(-65563)))
        XCTAssertFalse(BonjourBrowser.isPolicyDenied(.dns(0)))
        XCTAssertFalse(BonjourBrowser.isPolicyDenied(.posix(.ENETDOWN)))
    }

    func testBrowserStateAndDiscoveredServiceEquality() {
        // Case: browser states with and without messages; discovered services that differ in one part.
        // Expected: states are equal only for the same case and message; services compare the
        // instance name and the whole endpoint.
        XCTAssertEqual(BrowserState.idle, .idle)
        XCTAssertNotEqual(BrowserState.idle, .browsing)
        XCTAssertEqual(BrowserState.waiting("a"), .waiting("a"))
        XCTAssertNotEqual(BrowserState.waiting("a"), .waiting("b"))
        XCTAssertNotEqual(BrowserState.waiting("a"), .failed("a"))
        XCTAssertNotEqual(BrowserState.permissionDenied, .failed("denied"))
        let e = PeerEndpoint(host: "h", port: 1, name: "n", kind: .mac, shortCode: nil, groupTag: nil)
        var other = e
        other.port = 2
        XCTAssertEqual(DiscoveredService(instanceName: "i", endpoint: e), DiscoveredService(instanceName: "i", endpoint: e))
        XCTAssertNotEqual(DiscoveredService(instanceName: "i", endpoint: e), DiscoveredService(instanceName: "j", endpoint: e))
        XCTAssertNotEqual(DiscoveredService(instanceName: "i", endpoint: e), DiscoveredService(instanceName: "i", endpoint: other))
    }

    @MainActor
    func testStoppingABrowserThatNeverStarted() {
        // Case: stop() on a new BonjourBrowser (no network is touched).
        // Expected: it stays idle, reports an empty result list once, and no state change.
        let b = BonjourBrowser()
        var results: [[DiscoveredService]] = [], states: [BrowserState] = []
        b.onResults = { results.append($0) }
        b.onStateChange = { states.append($0) }
        XCTAssertEqual(b.state, .idle)
        b.stop()
        XCTAssertEqual(b.state, .idle)
        XCTAssertEqual(results, [[]])
        XCTAssertEqual(states, [])
    }

    @MainActor
    func testWithdrawingWhenNothingIsAdvertised() {
        // Case: update(nil) and stop() on a new BonjourAdvertiser (no registration exists).
        // Expected: nothing is advertised, no error is recorded and the error callback is not called.
        let a = BonjourAdvertiser()
        var errors: [Int32] = []
        a.onError = { errors.append($0) }
        a.update(nil)
        a.stop()
        a.update(nil)
        XCTAssertNil(a.current)
        XCTAssertNil(a.lastError)
        XCTAssertEqual(errors, [])
    }
}

/// `CoreAdapter` forwards each narrow-protocol call to the core unchanged.
final class CoreAdapterTests: XCTestCase {
    func testSyncCallsAreForwarded() async throws {
        // Case: each `SyncControllable` call on an adapter around a MockCore.
        // Expected: the MockCore shows the effect: network off → nothing to advertise and phase
        // "waitingForWiFi"; network on → the mock's discovery info; events from the core arrive on
        // the adapter's stream; peersChanged / setForeground / syncNow return without changing the library.
        let mock = MockCore(deviceName: "iPhone", kind: .iphone)
        let adapter = CoreAdapter(mock)
        XCTAssertTrue(adapter.core === mock)
        let stream = adapter.events()
        await adapter.setNetworkAllowed(false)
        let off = await adapter.discoveryInfo()
        XCTAssertNil(off)
        let phase = await mock.syncStatus().phase
        XCTAssertEqual(phase, .waitingForWiFi)
        await adapter.setNetworkAllowed(true)
        let on = await adapter.discoveryInfo()
        XCTAssertEqual(on, DiscoveryInfo(serviceType: "_localpocket._tcp", instanceName: "LocalPocket-\(mock.deviceId.prefix(6))", port: 47_600, txt: ["v": "1"]))
        var seen: [CoreEvent] = []
        for await e in stream {
            seen.append(e)
            if seen.count == 4 { break }
        }
        XCTAssertEqual(seen, [.syncStatusChanged, .libraryChanged, .syncStatusChanged, .libraryChanged], "two network changes, as emitted by the core")
        await adapter.peersChanged([PeerEndpoint(host: "m.local", port: 1, name: "Mac", kind: .mac, shortCode: nil, groupTag: nil)])
        await adapter.setForeground(false)
        await adapter.syncNow()
        let count = try await mock.favorites(FavoriteQuery()).count
        XCTAssertEqual(count, 8)
    }

    func testImportCallsAreForwardedWithAllArguments() async throws {
        // Case: createText and importFile through the adapter, with a title and a collection.
        // Expected: the MockCore holds both favorites with exactly those values; errors from the core
        // come through unchanged (blank body → invalid, missing file → sourceMissing).
        let mock = MockCore(deviceName: "iPhone", kind: .iphone)
        let adapter = CoreAdapter(mock)
        let collection = "c0000000000000000000000000000002"
        let id = try await adapter.createText(title: "Shared", body: "https://example.com", kind: .link, collectionId: collection)
        let text = try await mock.favorite(id: id)
        XCTAssertEqual([text.summary.title, text.body ?? "", text.summary.collectionId ?? "", text.summary.kind.rawValue],
                       ["Shared", "https://example.com", collection, "link"])
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("lp-adapter-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let file = dir.appendingPathComponent("Photo.jpg")
        try Data(repeating: 9, count: 77).write(to: file)
        let saved = try await adapter.importFile(at: file, title: "Holiday", collectionId: collection)
        XCTAssertNil(saved.alreadyIn)
        let photo = try await mock.favorite(id: saved.favoriteId)
        XCTAssertEqual([photo.summary.title, photo.filename ?? "", photo.summary.collectionId ?? "", photo.summary.kind.rawValue],
                       ["Holiday", "Photo.jpg", collection, "image"])
        XCTAssertEqual(photo.summary.byteSize, 77)
        do {
            _ = try await adapter.createText(title: nil, body: " ", kind: .text, collectionId: nil)
            XCTFail("a blank body must be refused")
        } catch { XCTAssertEqual(error as? CoreError, .invalid("Write something first.")) }
        do {
            _ = try await adapter.importFile(at: dir.appendingPathComponent("missing.bin"), title: nil, collectionId: nil)
            XCTFail("a missing file must be refused")
        } catch { XCTAssertEqual(error as? CoreError, .sourceMissing) }
    }
}
