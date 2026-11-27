import XCTest
@testable import LocalPocketKit

/// The QR invite models added with per-device joining: `Invite.url(host:)` (what the QR code
/// holds), `ScannedInvite(string:)` (what a scanned code says) and `ScannedInvite.endpoint`.
final class InviteModelsTests: XCTestCase {
    private let expiry = Date(timeIntervalSince1970: 1_800_000_000)

    // MARK: Invite.url

    func testInviteURLForBothKinds() {
        // Case: an "Add my device" and an "Invite family" invite on port 47600, for a Bonjour host
        // name and an IPv4 address.
        // Expected: exactly `faveshare://join?h=<host>&p=47600&c=K7Q2-M9XD&k=<mine|family>`.
        let table: [(label: String, myDevice: Bool, host: String, url: String)] = [
            ("my device, .local", true, "macbook.local", "faveshare://join?h=macbook.local&p=47600&c=K7Q2-M9XD&k=mine"),
            ("family, .local", false, "macbook.local", "faveshare://join?h=macbook.local&p=47600&c=K7Q2-M9XD&k=family"),
            ("my device, IPv4", true, "192.168.1.5", "faveshare://join?h=192.168.1.5&p=47600&c=K7Q2-M9XD&k=mine"),
            ("family, IPv4", false, "10.0.0.2", "faveshare://join?h=10.0.0.2&p=47600&c=K7Q2-M9XD&k=family"),
        ]
        for row in table {
            let invite = Invite(code: "K7Q2-M9XD", myDevice: row.myDevice, expiresAt: expiry, port: 47_600)
            XCTAssertEqual(invite.url(host: row.host)?.absoluteString, row.url, row.label)
        }
    }

    func testInviteURLWithoutAPortIsNil() {
        // Case: an invite whose port is not known (the listener is not open).
        // Expected: no URL (nothing to put in a QR code), for either kind.
        XCTAssertNil(Invite(code: "K7Q2-M9XD", myDevice: true, expiresAt: expiry, port: nil).url(host: "macbook.local"))
        XCTAssertNil(Invite(code: "K7Q2-M9XD", myDevice: false, expiresAt: expiry, port: nil).url(host: "10.0.0.2"))
    }

    func testInviteURLEscapesHostAndCode() {
        // Case: a link-local IPv6 host with a zone ("fe80::1%en0") and a code with characters that
        // mean something in a query ("a&b=c d+e", 9 characters).
        // Expected: they are percent-encoded ("%25", "%26", "%3D", "%20"; "+" stays), and parsing the URL back
        // gives the same host and code.
        let invite = Invite(code: "a&b=c d+e", myDevice: false, expiresAt: expiry, port: 1)
        let url = invite.url(host: "fe80::1%en0")
        XCTAssertEqual(url?.absoluteString, "faveshare://join?h=fe80::1%25en0&p=1&c=a%26b%3Dc%20d+e&k=family")
        let back = url.flatMap { ScannedInvite(string: $0.absoluteString) }
        XCTAssertEqual(back, ScannedInvite(host: "fe80::1%en0", port: 1, code: "a&b=c d+e", myDevice: false))
    }

    func testInviteURLRoundTripsThroughTheScanner() {
        // Case: every combination of kind × port boundary (1, 47600, 65535), turned into a URL and scanned.
        // Expected: the scan gives back host, port, code and kind unchanged.
        for myDevice in [true, false] {
            for port: UInt16 in [1, 47_600, 65_535] {
                let invite = Invite(code: "K7Q2-M9XD", myDevice: myDevice, expiresAt: expiry, port: port)
                let scanned = invite.url(host: "mac.local").flatMap { ScannedInvite(string: $0.absoluteString) }
                XCTAssertEqual(scanned, ScannedInvite(host: "mac.local", port: port, code: "K7Q2-M9XD", myDevice: myDevice),
                               "myDevice \(myDevice), port \(port)")
            }
        }
    }

    // MARK: ScannedInvite(string:)

    func testScannedInviteParsing() {
        // Case: valid codes and every way a scanned string can fail the rules (scheme "faveshare",
        // host "join", non-empty h, port 1…65535, code of at least 8 characters).
        // Expected: per row, the parsed invite, or nil.
        let ok = { (h: String, p: UInt16, c: String, mine: Bool) in ScannedInvite(host: h, port: p, code: c, myDevice: mine) }
        let table: [(label: String, input: String, expected: ScannedInvite?)] = [
            ("my device", "faveshare://join?h=mac.local&p=47600&c=K7Q2-M9XD&k=mine", ok("mac.local", 47_600, "K7Q2-M9XD", true)),
            ("family", "faveshare://join?h=mac.local&p=47600&c=K7Q2-M9XD&k=family", ok("mac.local", 47_600, "K7Q2-M9XD", false)),
            ("no kind means family", "faveshare://join?h=mac.local&p=47600&c=K7Q2-M9XD", ok("mac.local", 47_600, "K7Q2-M9XD", false)),
            ("kind is case-sensitive", "faveshare://join?h=a&p=1&c=K7Q2-M9XD&k=MINE", ok("a", 1, "K7Q2-M9XD", false)),
            ("unknown kind means family", "faveshare://join?h=a&p=1&c=K7Q2-M9XD&k=yes", ok("a", 1, "K7Q2-M9XD", false)),
            ("parameters in any order", "faveshare://join?k=mine&c=K7Q2-M9XD&p=2&h=b", ok("b", 2, "K7Q2-M9XD", true)),
            ("first of repeated keys wins", "faveshare://join?h=a&h=b&p=1&p=2&c=K7Q2-M9XD&c=X", ok("a", 1, "K7Q2-M9XD", false)),
            ("extra parameters ignored", "faveshare://join?h=a&p=1&c=K7Q2-M9XD&x=1", ok("a", 1, "K7Q2-M9XD", false)),
            ("code of exactly 8", "faveshare://join?h=a&p=1&c=K7Q2M9XD", ok("a", 1, "K7Q2M9XD", false)),
            ("code of 7", "faveshare://join?h=a&p=1&c=K7Q2M9X", nil),
            ("empty code", "faveshare://join?h=a&p=1&c=", nil),
            ("no code", "faveshare://join?h=a&p=1", nil),
            ("port 65535", "faveshare://join?h=a&p=65535&c=K7Q2-M9XD", ok("a", 65_535, "K7Q2-M9XD", false)),
            ("port 0", "faveshare://join?h=a&p=0&c=K7Q2-M9XD", nil),
            ("port 65536", "faveshare://join?h=a&p=65536&c=K7Q2-M9XD", nil),
            ("negative port", "faveshare://join?h=a&p=-1&c=K7Q2-M9XD", nil),
            ("port not a number", "faveshare://join?h=a&p=http&c=K7Q2-M9XD", nil),
            ("empty port", "faveshare://join?h=a&p=&c=K7Q2-M9XD", nil),
            ("no port", "faveshare://join?h=a&c=K7Q2-M9XD", nil),
            ("empty host", "faveshare://join?h=&p=1&c=K7Q2-M9XD", nil),
            ("no host", "faveshare://join?p=1&c=K7Q2-M9XD", nil),
            ("other scheme", "https://join?h=a&p=1&c=K7Q2-M9XD", nil),
            ("scheme is case-sensitive", "FAVESHARE://join?h=a&p=1&c=K7Q2-M9XD", nil),
            ("other host", "faveshare://invite?h=a&p=1&c=K7Q2-M9XD", nil),
            ("host is case-sensitive", "faveshare://JOIN?h=a&p=1&c=K7Q2-M9XD", nil),
            ("no authority", "faveshare:join?h=a&p=1&c=K7Q2-M9XD", nil),
            ("no query", "faveshare://join", nil),
            ("a typed code alone", "K7Q2-M9XD", nil),
            ("empty", "", nil),
            ("web page", "https://faveshare.wiseengage.ai/", nil),
        ]
        for row in table {
            XCTAssertEqual(ScannedInvite(string: row.input), row.expected, row.label)
        }
    }

    func testScannedInviteEndpoint() {
        // Case: the endpoint a scanned invite dials.
        // Expected: the scanned host and port; the host doubles as the name; kind other; no short
        // code, group tag or Bonjour instance.
        let e = ScannedInvite(host: "192.168.1.5", port: 47_601, code: "K7Q2-M9XD", myDevice: true).endpoint
        XCTAssertEqual(e, PeerEndpoint(host: "192.168.1.5", port: 47_601, name: "192.168.1.5", kind: .other, shortCode: nil, groupTag: nil))
        XCTAssertNil(e.instanceName)
    }

    // MARK: ReceivedFile

    func testReceivedFileKeepsItsFields() {
        // Case: a received clipboard file in each requested × downloaded combination.
        // Expected: the fields read back as given.
        for requested in [false, true] {
            for downloaded in [false, true] {
                let f = ReceivedFile(requested: requested, downloaded: downloaded, expiresAt: expiry)
                XCTAssertEqual(f.requested, requested)
                XCTAssertEqual(f.downloaded, downloaded)
                XCTAssertEqual(f.expiresAt, expiry)
            }
        }
    }

    // MARK: Nearby invites (1.1)

    func testInvitationNumberIsTwoDigits() {
        // Case: numbers 0, 7, 10, 47, 99 (the range both screens show) and 100 (outside it).
        // Expected: "00", "07", "10", "47", "99"; 100 is shown in full ("100"), never cut. The same
        // for outgoing and incoming invitations.
        let table: [(Int, String)] = [(0, "00"), (7, "07"), (10, "10"), (47, "47"), (99, "99"), (100, "100")]
        for (n, text) in table {
            XCTAssertEqual(OutgoingInvite(id: 1, number: n).numberText, text, "outgoing \(n)")
            XCTAssertEqual(IncomingInvite(id: 1, fromName: "Mac", fromKind: .mac, personName: nil, people: [], number: n).numberText,
                           text, "incoming \(n)")
        }
    }

    func testInviteOutcomeRawValues() {
        // Case: every outcome's raw value, and parsing them back.
        // Expected: the stable names below; an unknown name is nil.
        let table: [(InviteOutcome, String)] = [(.joined, "joined"), (.declined, "declined"), (.busy, "busy"),
                                                (.alreadyMember, "alreadyMember"), (.noAnswer, "noAnswer"), (.failed, "failed")]
        for (o, raw) in table {
            XCTAssertEqual(o.rawValue, raw)
            XCTAssertEqual(InviteOutcome(rawValue: raw), o)
        }
        XCTAssertNil(InviteOutcome(rawValue: "accepted"))
    }

    func testNewDefaults() {
        // Case: GroupState, PeerEndpoint and IncomingInvite built without the 1.1 arguments.
        // Expected: autoPassword false; acceptsInvites false (an older device); an incoming invitation
        // is a shared-group one (mine false).
        XCTAssertFalse(GroupState(hasGroup: true, members: [], passwordChangeRecommended: false, removedFromGroup: false).autoPassword)
        XCTAssertFalse(PeerEndpoint(host: "h", port: 1, name: "n", kind: .mac, shortCode: nil, groupTag: nil).acceptsInvites)
        XCTAssertFalse(IncomingInvite(id: 1, fromName: "Mac", fromKind: .mac, personName: nil, people: [], number: 1).mine)
    }

    func testNearbyModelsEqualityUsesEveryField() {
        // Case: each nearby-invite value with one field changed at a time.
        // Expected: the changed value is unequal and hashes as a different set member.
        func check<T: Hashable>(_ base: T, _ changes: [(String, (inout T) -> Void)]) {
            for (label, change) in changes {
                var other = base
                change(&other)
                XCTAssertNotEqual(base, other, label)
                XCTAssertEqual(Set([base, other]).count, 2, label)
            }
        }
        check(NearbyDevice(id: "a", model: "iPhone 17", kind: .iphone, shortCode: "4821", inOtherGroup: false), [
            ("id", { $0.id = "b" }), ("model", { $0.model = "iPhone 16" }), ("kind", { $0.kind = .ipad }),
            ("shortCode", { $0.shortCode = nil }), ("inOtherGroup", { $0.inOtherGroup = true }),
        ])
        check(OutgoingInvite(id: 1, number: 47), [("id", { $0.id = 2 }), ("number", { $0.number = 48 })])
        check(IncomingInvite(id: 1, fromName: "Mac", fromKind: .mac, personName: "Wen", people: ["Wen"], number: 47), [
            ("id", { $0.id = 2 }), ("fromName", { $0.fromName = "iMac" }), ("fromKind", { $0.fromKind = .iphone }),
            ("personName", { $0.personName = nil }), ("people", { $0.people = ["Wen", "Anna"] }), ("number", { $0.number = 1 }),
            ("mine", { $0.mine = true }),
        ])
        check(GroupState(hasGroup: true, members: [], passwordChangeRecommended: false, removedFromGroup: false),
              [("autoPassword", { $0.autoPassword = true })])
        check(PeerEndpoint(host: "h", port: 1, name: "n", kind: .mac, shortCode: nil, groupTag: nil),
              [("acceptsInvites", { $0.acceptsInvites = true })])
    }

    func testNearbyInviteEvents() {
        // Case: the four 1.1 events compared with themselves and with variants.
        // Expected: equal only when the case and every associated value match.
        let inv = IncomingInvite(id: 1, fromName: "Mac", fromKind: .mac, personName: nil, people: [], number: 47)
        var other = inv
        other.number = 48
        XCTAssertEqual(CoreEvent.nearbyChanged, .nearbyChanged)
        XCTAssertEqual(CoreEvent.inviteReceived(inv), .inviteReceived(inv))
        XCTAssertNotEqual(CoreEvent.inviteReceived(inv), .inviteReceived(other))
        XCTAssertEqual(CoreEvent.inviteClosed(id: 1), .inviteClosed(id: 1))
        XCTAssertNotEqual(CoreEvent.inviteClosed(id: 1), .inviteClosed(id: 2))
        XCTAssertEqual(CoreEvent.inviteAnswered(id: 1, outcome: .joined, name: "A"), .inviteAnswered(id: 1, outcome: .joined, name: "A"))
        XCTAssertNotEqual(CoreEvent.inviteAnswered(id: 1, outcome: .joined, name: "A"), .inviteAnswered(id: 2, outcome: .joined, name: "A"))
        XCTAssertNotEqual(CoreEvent.inviteAnswered(id: 1, outcome: .joined, name: "A"), .inviteAnswered(id: 1, outcome: .busy, name: "A"))
        XCTAssertNotEqual(CoreEvent.inviteAnswered(id: 1, outcome: .joined, name: "A"), .inviteAnswered(id: 1, outcome: .joined, name: "B"))
        XCTAssertNotEqual(CoreEvent.nearbyChanged, .membersChanged)
        XCTAssertNotEqual(CoreEvent.inviteClosed(id: 1), .nearbyChanged)
    }
}
