import Foundation
import Observation
import LocalPocketKit
import LocalPocketPlatform

/// Strength of a group password (architecture §8.2: at least 10 characters, show strength).
enum PasswordStrength: Int, Comparable {
    case tooShort = 0, weak, fair, good, strong

    static func < (a: Self, b: Self) -> Bool { a.rawValue < b.rawValue }

    static let minimumLength = 10

    static func evaluate(_ pw: String) -> PasswordStrength {
        guard pw.count >= minimumLength else { return .tooShort }
        var classes = 0
        if pw.contains(where: \.isLowercase) { classes += 1 }
        if pw.contains(where: \.isUppercase) { classes += 1 }
        if pw.contains(where: \.isNumber) { classes += 1 }
        if pw.contains(where: { !$0.isLetter && !$0.isNumber }) { classes += 1 }
        let unique = Set(pw.lowercased()).count
        if unique <= 3 { return .weak }
        let common = ["password", "1234567890", "qwertyuiop", "letmein", "iloveyou", "localpocket"]
        if common.contains(where: { pw.lowercased().contains($0) }) { return .weak }
        var score = classes + (pw.count >= 14 ? 1 : 0) + (pw.count >= 18 ? 1 : 0)
        if unique < pw.count / 3 { score -= 1 }
        switch score {
        case ...1: return .weak
        case 2: return .fair
        case 3: return .good
        default: return .strong
        }
    }

    var label: String {
        switch self {
        case .tooShort: return String(localized: "Use at least 10 characters")
        case .weak: return String(localized: "Weak")
        case .fair: return String(localized: "Fair")
        case .good: return String(localized: "Good")
        case .strong: return String(localized: "Strong")
        }
    }

    /// Easy-to-type suggestion like "sunny-kite-48".
    static func suggestion() -> String {
        let a = ["sunny", "velvet", "harbor", "maple", "brisk", "amber", "lucky", "quiet", "violet", "minty", "cozy", "swift"]
        let b = ["kite", "otter", "pocket", "comet", "fern", "pebble", "lantern", "meadow", "falcon", "teacup", "harbor", "willow"]
        return "\(a.randomElement()!)-\(b.randomElement()!)-\(Int.random(in: 10...99))"
    }
}

/// The Devices screen: group, members, password, removal.
@MainActor
@Observable
final class DevicesModel {
    @ObservationIgnored let core: any LocalPocketCore
    @ObservationIgnored let toasts: ToastCenter
    /// Set by AppEnvironment: true when paid features may be used, else opens the subscription screen.
    @ObservationIgnored var requirePaid: () -> Bool = { true }

    private(set) var group = GroupState(hasGroup: false, members: [], passwordChangeRecommended: false, removedFromGroup: false)
    private(set) var revealedPassword: String?
    private(set) var discovery: DiscoveryInfo?
    /// A peer runs an incompatible protocol version.
    var versionMismatchDevice: String?
    var memberToRemove: DeviceInfo?
    var showChangePassword = false
    var startingNewGroup = false
    /// Bonjour discovery (real core). nil with MockCore.
    var sync: SyncCoordinator?

    init(core: any LocalPocketCore, toasts: ToastCenter) {
        self.core = core
        self.toasts = toasts
    }

    var thisDevice: DeviceInfo? { group.members.first(where: \.isThisDevice) }

    /// The Devices screen shows the start (invite nearby, create, join) instead of the group:
    /// no group yet, this Mac was removed, or the user chose to start a new group.
    var showsStartScreen: Bool { !group.hasGroup || group.removedFromGroup || startingNewGroup }

    /// What accepting an invitation leaves behind, or nil when it leaves nothing. "Add my device"
    /// (`mine`): this Mac becomes the inviter's device and leaves My devices and the shared group,
    /// so it stops syncing with every other device. A shared-group invitation: My devices stay
    /// linked (and join too); only a shared group my person is already in is left, so the warning
    /// names the other people's devices there.
    static func leaveWarning(_ g: GroupState, mine: Bool) -> String? {
        guard g.hasGroup, !g.removedFromGroup else { return nil }
        if mine {
            let others = g.members.filter { !$0.isThisDevice }
            guard !others.isEmpty else { return nil }
            let names = ListFormatter.localizedString(byJoining: others.prefix(3).map(\.name))
            return String(localized: "This Mac leaves its current group first and stops syncing with \(names). To link your own devices again, use Add my device.")
        }
        guard g.inShared else { return nil }
        let me = g.myPersonId ?? ""
        let teammates = g.members.filter { !$0.isThisDevice && ($0.personId ?? me) != me }
        guard !teammates.isEmpty else { return nil }
        let names = ListFormatter.localizedString(byJoining: teammates.prefix(3).map(\.name))
        return String(localized: "You leave your current shared group and stop syncing with \(names). Your own devices stay linked.")
    }

    /// "Valid for 9:59" under a code, or nil once it expired.
    static func validFor(_ expiresAt: Date, now: Date) -> String? {
        let left = Int(expiresAt.timeIntervalSince(now))
        guard expiresAt > now else { return nil }
        return String(localized: "Valid for \(left / 60):\(String(format: "%02d", left % 60))")
    }
    var others: [DeviceInfo] { group.members.filter { !$0.isThisDevice } }

    func refresh() async {
        if let g = try? await core.groupState() {
            // A device joined while a code was showing: the code is used up, so stop showing it.
            let known = Set(group.members.map(\.id))
            if invite != nil, group.hasGroup, let joined = g.members.first(where: { !known.contains($0.id) && !$0.isThisDevice }) {
                invite = nil
                toasts.show(String(localized: "\(joined.name) joined the group"), style: .success)
            }
            group = g
            if !g.hasGroup { revealedPassword = nil }
        }
        discovery = await core.discoveryInfo()
    }

    func toggleReveal() async {
        if revealedPassword != nil { revealedPassword = nil; return }
        do {
            revealedPassword = try await core.revealPassword()
            if revealedPassword == nil { toasts.show(String(localized: "The password wasn't typed on this Mac, so it can't be shown. You can set a new one.")) }
        } catch { toasts.show(error: error) }
    }

    /// Creates the group. Returns an error message for the form, or nil on success.
    func createGroup(password: String, personName: String? = nil) async -> String? {
        guard PasswordStrength.evaluate(password) != .tooShort else { return PasswordStrength.tooShort.label }
        let name = personName?.trimmingCharacters(in: .whitespacesAndNewlines)
        do {
            try await core.createGroup(password: password, personName: (name?.isEmpty ?? true) ? nil : name)
            startingNewGroup = false
            revealedPassword = nil
            toasts.show(String(localized: "Sync group created. Add your iPhone next."), style: .success)
            await refresh()
            return nil
        } catch {
            return (error as? LocalizedError)?.errorDescription ?? String(localized: "Something went wrong. Try again.")
        }
    }

    func changePassword(_ password: String) async -> String? {
        guard PasswordStrength.evaluate(password) != .tooShort else { return PasswordStrength.tooShort.label }
        do {
            try await core.changePassword(password)
            showChangePassword = false
            revealedPassword = nil
            toasts.show(String(localized: "Group password changed"), style: .success)
            await refresh()
            return nil
        } catch {
            return (error as? LocalizedError)?.errorDescription ?? String(localized: "Something went wrong. Try again.")
        }
    }

    func confirmRemove() async {
        guard let d = memberToRemove else { return }
        memberToRemove = nil
        do {
            try await core.removeMember(deviceId: d.id)
            toasts.show(String(localized: "\(d.name) removed from your sync group"))
            await refresh()
        } catch { toasts.show(error: error) }
    }

    // MARK: Discovery

    /// Short code this Mac shows during setup, so the user can pick it on the new device.
    var shortCode: String? { group.shortCode ?? discovery?.txt["c"] }

    /// Addresses for the manual "enter the Mac's address" fallback: "Studio-Mac.local:52011", "192.168.1.20:52011".
    var manualAddresses: [String] {
        guard let port = discovery?.port else { return [] }
        return [LocalAddress.hostName(), LocalAddress.ipv4()].compactMap { $0 }.map { "\($0):\(port)" }
    }

    /// First manual address (kept for callers that show one).
    var manualAddress: String? { manualAddresses.last ?? manualAddresses.first }

    /// The user turned off Local Network access for FaveShare.
    var localNetworkDenied: Bool { sync?.browserState == .permissionDenied }

    /// Sync may not use the current network (no Wi-Fi or Ethernet).
    var networkUnavailable: Bool { sync.map { $0.isStarted && !$0.networkAllowed } ?? false }

    /// FaveShare devices nearby (Bonjour), for joining an existing group.
    var nearby: [PeerEndpoint] {
        (sync?.discovered ?? []).sorted { ($0.name, $0.host) < ($1.name, $1.host) }
    }

    // MARK: Nearby invites

    /// Devices on this network that can be invited (not in this group).
    private(set) var invitable: [NearbyDevice] = []
    /// An invitation another device sent here (sheet on the main window).
    var incomingInvite: IncomingInvite?
    /// The invitation this Mac sent, while it waits and once it was answered.
    var outgoing: Outgoing?

    struct Outgoing: Identifiable, Hashable {
        var invite: OutgoingInvite
        var model: String
        /// "Add my device" (else invited to the shared group).
        var mine = false
        var outcome: InviteOutcome?
        var answeredName: String?
        var id: UInt64 { invite.id }
    }

    func reloadNearby() async {
        let list = await core.nearbyDevices()
        if list != invitable { invitable = list }
    }

    func invite(_ d: NearbyDevice, mine: Bool = false) async {
        guard requirePaid() else { return }
        do {
            let inv = try await core.invite(nearbyId: d.id, mine: mine)
            outgoing = Outgoing(invite: inv, model: d.model, mine: mine)
        } catch {
            toasts.show(error: error)
            await reloadNearby()
        }
    }

    func cancelOutgoing() async {
        if let o = outgoing, o.outcome == nil { await core.cancelInvite(id: o.invite.id) }
        outgoing = nil
    }

    func inviteAnswered(id: UInt64, outcome: InviteOutcome, name: String) {
        guard outgoing?.invite.id == id else { return }
        outgoing?.outcome = outcome
        outgoing?.answeredName = name
        if outcome == .joined { Task { await refresh(); await reloadNearby() } }
    }

    /// Accept or decline the invitation on screen. Returns an error message, or nil when done.
    func answerInvite(_ inv: IncomingInvite, accept: Bool, name: String) async -> String? {
        if accept && !requirePaid() { return String(localized: "Syncing needs a FaveShare subscription.") }
        let n = name.trimmingCharacters(in: .whitespacesAndNewlines)
        do {
            try await core.answerInvite(id: inv.id, accept: accept, name: n.isEmpty ? nil : n)
            if incomingInvite?.id == inv.id { incomingInvite = nil }
            if accept {
                startingNewGroup = false
                toasts.show(inv.mine ? String(localized: "This Mac is now linked with \(inv.fromName)")
                                     : String(localized: "You joined \(inv.personName ?? inv.fromName)'s shared group"), style: .success)
                await refresh()
            }
            return nil
        } catch {
            if incomingInvite?.id == inv.id { incomingInvite = nil }
            toasts.show(error: error)
            return nil
        }
    }

    func outcomeText(_ o: InviteOutcome, name: String, mine: Bool = false) -> String {
        switch o {
        case .joined: return mine ? String(localized: "\(name) is now one of your devices") : String(localized: "\(name) joined your shared group")
        case .declined: return String(localized: "\(name) said no this time")
        case .busy: return String(localized: "\(name) is answering another invitation. Try again in a moment.")
        case .alreadyMember: return String(localized: "\(name) is already in your group")
        case .noAnswer: return String(localized: "No answer from \(name). Make sure FaveShare is open on it, then try again.")
        case .failed: return String(localized: "\(name) couldn't be added. Try again.")
        }
    }

    // MARK: Invites, leaving, removing people

    /// The invite this Mac shows (QR code and text).
    var invite: Invite?
    /// The teammate waiting for the "Remove person" confirmation.
    var personToRemove: PersonGroup?

    /// What the QR code holds: the invite with this Mac's address.
    var inviteURL: URL? {
        guard let invite, let host = LocalAddress.ipv4() ?? LocalAddress.hostName() else { return nil }
        return invite.url(host: host)
    }

    func makeInvite(myDevice: Bool) async {
        guard requirePaid() else { return }
        do { invite = try await core.newInvite(myDevice: myDevice) } catch { toasts.show(error: error) }
    }

    /// Joins with the code another device shows. Returns an error message, or nil on success.
    func joinWithCode(_ endpoint: PeerEndpoint, code: String, name: String?) async -> String? {
        guard requirePaid() else { return String(localized: "Syncing needs a FaveShare subscription.") }
        guard code.filter({ $0.isLetter || $0.isNumber }).count >= 8 else {
            return String(localized: "Type the 8-character code the other device shows.")
        }
        do {
            try await core.joinWithInvite(endpoint: endpoint, code: code, name: name)
            startingNewGroup = false
            toasts.show(String(localized: "Joined. Your favorites are on their way."), style: .success)
            await refresh()
            return nil
        } catch {
            return (error as? LocalizedError)?.errorDescription ?? String(localized: "Something went wrong. Try again.")
        }
    }

    func leaveGroup() async {
        do {
            try await core.leaveGroup()
            invite = nil
            toasts.show(String(localized: "This Mac stopped syncing. Its favorites stay here."))
            await refresh()
        } catch { toasts.show(error: error) }
    }

    func confirmRemovePerson() async {
        guard let p = personToRemove else { return }
        personToRemove = nil
        do {
            try await core.removePerson(personId: p.id)
            toasts.show(String(localized: "\(p.name ?? String(localized: "Teammate")) removed from the group"))
            await refresh()
        } catch { toasts.show(error: error) }
    }

    // MARK: Teams

    /// The "Add my device" code this Mac shows, and until when it is valid.
    var deviceCode: String?
    var deviceCodeExpires: Date?

    /// Shows a new one-time code for adding another of this person's devices.
    func makeDeviceCode() async {
        do {
            deviceCode = try await core.newDeviceCode()
            deviceCodeExpires = Date().addingTimeInterval(10 * 60)
        } catch { toasts.show(error: error) }
    }

    /// Sets the name teammates see. Returns an error message, or nil on success.
    func setPersonName(_ name: String) async -> String? {
        let n = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !n.isEmpty else { return String(localized: "Type your name.") }
        do {
            try await core.setPersonName(n)
            // The core cleans the name (64 characters, 128 bytes): say the name it kept.
            await refresh()
            let kept = group.myPersonName ?? n
            toasts.show(String(localized: "Teammates now see you as \(kept)"), style: .success)
            return nil
        } catch {
            return (error as? LocalizedError)?.errorDescription ?? String(localized: "Something went wrong. Try again.")
        }
    }

    /// Joins the group of another device. Returns an error message for the form, or nil on success.
    func join(_ endpoint: PeerEndpoint, password: String, as joinAs: JoinAs) async -> String? {
        guard requirePaid() else { return String(localized: "Syncing needs a FaveShare subscription.") }
        guard !password.isEmpty else { return String(localized: "Type the group password.") }
        if case .myDevice(let code) = joinAs, code.trimmingCharacters(in: .whitespaces).isEmpty {
            return String(localized: "Type the code your other device shows under Devices › Add my device.")
        }
        do {
            try await core.join(endpoint: endpoint, password: password, as: joinAs)
            startingNewGroup = false
            toasts.show(String(localized: "Joined. Your favorites are on their way."), style: .success)
            await refresh()
            return nil
        } catch {
            return (error as? LocalizedError)?.errorDescription ?? String(localized: "Something went wrong. Try again.")
        }
    }

    /// Joins through a typed address ("192.168.1.20:52011").
    func join(address: String, password: String, as joinAs: JoinAs) async -> String? {
        guard requirePaid() else { return String(localized: "Syncing needs a FaveShare subscription.") }
        guard let a = LocalAddress.parse(address) else { return String(localized: "Type the address as shown on the other device, like 192.168.1.20:52011.") }
        let endpoint = PeerEndpoint(host: a.host, port: a.port, name: a.host, kind: .other, shortCode: nil, groupTag: nil)
        return await join(endpoint, password: password, as: joinAs)
    }

    /// Remembers a member's address when Bonjour can't find it (kept across restarts).
    func connect(address: String) async -> String? {
        guard let a = LocalAddress.parse(address) else { return String(localized: "Type the address as shown on the other device, like 192.168.1.20:52011.") }
        do {
            try await core.addPeer(host: a.host, port: a.port)
            toasts.show(String(localized: "Connecting to \(a.host)…"))
            return nil
        } catch {
            return (error as? LocalizedError)?.errorDescription ?? String(localized: "Something went wrong. Try again.")
        }
    }
}
