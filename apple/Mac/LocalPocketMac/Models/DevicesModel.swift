import Foundation
import Observation
import LocalPocketKit
import LocalPocketPlatform

/// The group password the core still needs internally. Nobody types or sees it: devices join
/// only through invitations and "Ask to join".
enum GroupSecret {
    /// 32 random characters (about 190 bits).
    static func random() -> String {
        let chars = Array("abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789")
        var rng = SystemRandomNumberGenerator()
        return String((0..<32).map { _ in chars.randomElement(using: &rng)! })
    }
}

/// The Devices screen: group, members, invitations, removal.
@MainActor
@Observable
final class DevicesModel {
    @ObservationIgnored let core: any LocalPocketCore
    @ObservationIgnored let toasts: ToastCenter
    /// Set by AppEnvironment: true when paid features may be used, else opens the subscription screen.
    @ObservationIgnored var requirePaid: () -> Bool = { true }

    private(set) var group = GroupState(hasGroup: false, members: [], passwordChangeRecommended: false, removedFromGroup: false)
    private(set) var discovery: DiscoveryInfo?
    /// A peer runs an incompatible protocol version.
    var versionMismatchDevice: String?
    var memberToRemove: DeviceInfo?
    var startingNewGroup = false
    /// The step after "Create group" (get FaveShare on the other device), until it is closed
    /// or another device is linked.
    private(set) var showsGetOther = false
    /// Bonjour discovery (real core). nil with MockCore.
    var sync: SyncCoordinator?

    /// Small state that must outlive a relaunch (unit tests use their own suite).
    @ObservationIgnored let stateDefaults: UserDefaults
    /// True while this Mac leaves on the user's own request (Leave shared group, Stop syncing),
    /// so the group change that follows is not taken for a removal.
    @ObservationIgnored private var leavingOnPurpose = false
    static let removedFromSharedKey = "LPRemovedFromSharedGroup"

    /// This Mac was only in someone else's shared group (no devices of its own linked) and a
    /// teammate removed it. The core then reports "no group", not "removed" (that is about My
    /// devices), so the start screen would look like a new install; this keeps the removed note.
    private(set) var removedFromSharedGroup: Bool {
        didSet {
            if removedFromSharedGroup { stateDefaults.set(true, forKey: Self.removedFromSharedKey) }
            else { stateDefaults.removeObject(forKey: Self.removedFromSharedKey) }
        }
    }

    /// `stateDefaults` nil: the app's own defaults, except under unit tests, whose host app has the
    /// installed app's bundle id (and so its defaults): they get a fresh private suite.
    init(core: any LocalPocketCore, toasts: ToastCenter, stateDefaults: UserDefaults? = nil) {
        self.core = core
        self.toasts = toasts
        let defaults = stateDefaults
            ?? (AppRuntime.isTesting ? UserDefaults(suiteName: "lp-devices-test-\(UUID().uuidString)")! : .standard)
        self.stateDefaults = defaults
        self.removedFromSharedGroup = defaults.bool(forKey: Self.removedFromSharedKey)
    }

    var thisDevice: DeviceInfo? { group.members.first(where: \.isThisDevice) }

    /// The Devices screen shows the start (invite nearby, create, join) instead of the group:
    /// no group yet, this Mac was removed, or the user chose to start a new group.
    var showsStartScreen: Bool { !group.hasGroup || group.removedFromGroup || startingNewGroup }

    /// What accepting an invitation means for my other devices, or nil when there is nothing to
    /// say. "Add my device" (`mine`): this Mac becomes the inviter's device and my other devices
    /// come along (any number of devices can be linked); a shared group my person is in is left.
    /// A shared-group invitation: My devices stay linked (and join too); only a shared group my
    /// person is already in is left, so the warning names the other people's devices there.
    static func leaveWarning(_ g: GroupState, mine: Bool) -> String? {
        guard g.hasGroup, !g.removedFromGroup else { return nil }
        let me = g.myPersonId ?? ""
        let teammates = g.inShared ? g.members.filter { !$0.isThisDevice && ($0.personId ?? me) != me } : []
        let leaving = teammates.isEmpty ? nil : String(localized: "You leave your current shared group and stop syncing with \(ListFormatter.localizedString(byJoining: teammates.prefix(3).map(\.name))). Your own devices stay linked.")
        guard mine else { return leaving }
        // "Add my device": my other devices come along (any number of devices can be linked).
        let own = g.members.filter { !$0.isThisDevice && ($0.personId ?? me) == me }
        let along = own.isEmpty ? nil : String(localized: "Your other devices come along: \(ListFormatter.localizedString(byJoining: own.prefix(3).map(\.name))). All your devices stay linked.")
        let parts = [along, leaving].compactMap { $0 }
        return parts.isEmpty ? nil : parts.joined(separator: " ")
    }

    var others: [DeviceInfo] { group.members.filter { !$0.isThisDevice } }

    /// One of my own devices (no person id counts as mine).
    static func isMine(_ d: DeviceInfo, in g: GroupState) -> Bool {
        let me = g.myPersonId ?? ""
        return (d.personId ?? me) == me
    }

    func refresh() async {
        if let g = try? await core.groupState() {
            // Compare with the state as it is now, after the await: refreshes overlap, and only the
            // one that actually changes it may see "was in a group".
            let before = group
            group = g
            if !others.isEmpty { showsGetOther = false }
            noteRemovalFromShared(before: before)
        }
        discovery = await core.discoveryInfo()
    }

    /// Out of every group without asking, coming from a shared group: a teammate removed this Mac
    /// from the shared group it was only in (its own My devices would have kept it in a group, and
    /// a removal from those makes the core say "removed"). In a group again: the note is done.
    private func noteRemovalFromShared(before: GroupState) {
        if group.hasGroup {
            if removedFromSharedGroup { removedFromSharedGroup = false }
        } else if before.hasGroup, !group.removedFromGroup {
            if leavingOnPurpose {
                leavingOnPurpose = false   // the user's own Leave / Stop syncing, used up by the refresh that sees it
            } else if before.inShared {
                removedFromSharedGroup = true
            }
        }
    }

    /// Leave the shared group (Devices › Leave shared group…); not a removal.
    func leaveSharedGroup() async {
        ActivityLog.ui("Leave shared group")
        leavingOnPurpose = true
        defer { leavingOnPurpose = false }
        do {
            try await core.leaveSharedGroup()
            await refresh()
            toasts.show(String(localized: "You left the shared group. Your devices are still linked."))
        } catch { toasts.show(error: error) }
    }

    /// Creates the group (no password to pick). Returns an error message for the form, or nil on success.
    func createGroup(personName: String? = nil) async -> String? {
        ActivityLog.ui("Create group")
        let name = personName?.trimmingCharacters(in: .whitespacesAndNewlines)
        do {
            try await core.createGroup(password: GroupSecret.random(), personName: (name?.isEmpty ?? true) ? nil : name)
            startingNewGroup = false
            showsGetOther = true
            toasts.show(String(localized: "Sync group created. Add your iPhone next."), style: .success)
            await refresh()
            return nil
        } catch {
            return (error as? LocalizedError)?.errorDescription ?? String(localized: "Something went wrong. Try again.")
        }
    }

    func closeGetOther() {
        ActivityLog.ui("Closed Get FaveShare on your other device")
        showsGetOther = false
    }

    /// Removes one of my own devices (a teammate's devices go only with "Remove <person>").
    // `shown`: what the sheet/alert showed. Its button runs this in a Task, and closing the
    // sheet/alert clears the model's copy first, so the button passes it in.
    func confirmRemove(_ shown: DeviceInfo? = nil) async {
        ActivityLog.ui("Confirmed Remove device")
        guard let d = shown ?? memberToRemove else { return }
        guard Self.isMine(d, in: group) else { memberToRemove = nil; return }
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
    var incomingInvite: IncomingInvite? {
        didSet { if let i = incomingInvite, i.id != oldValue?.id { ActivityLog.screen("Invitation received (\(i.mine ? "my devices" : "shared group"))") } }
    }
    /// The invitation this Mac sent, while it waits and once it was answered.
    var outgoing: Outgoing? {
        didSet {
            if let o = outgoing, o.id != oldValue?.id { ActivityLog.screen("Inviting sheet") }
            if let r = outgoing?.outcome, oldValue?.outcome == nil { ActivityLog.info("invite", "Invitation answered: \(r.rawValue)") }
        }
    }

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
        ActivityLog.ui(mine ? "Add my device (\(d.kind.rawValue))" : "Invite (\(d.kind.rawValue))")
        guard requirePaid() else { return }
        do {
            let inv = try await core.invite(nearbyId: d.id, mine: mine)
            outgoing = Outgoing(invite: inv, model: d.model, mine: mine)
        } catch {
            toasts.show(error: error)
            await reloadNearby()
        }
    }

    // `shown`: what the sheet/alert showed. Its button runs this in a Task, and closing the
    // sheet/alert clears the model's copy first, so the button passes it in.
    func cancelOutgoing(_ shown: Outgoing? = nil) async {
        ActivityLog.ui("Closed inviting sheet")
        if let o = shown ?? outgoing, o.outcome == nil { await core.cancelInvite(id: o.invite.id) }
        if shown == nil || outgoing?.id == shown?.id { outgoing = nil }
    }

    func inviteAnswered(id: UInt64, outcome: InviteOutcome, name: String) {
        guard outgoing?.invite.id == id else { return }
        outgoing?.outcome = outcome
        outgoing?.answeredName = name
        if outcome == .joined { Task { await refresh(); await reloadNearby() } }
    }

    /// Accept or decline the invitation on screen. Returns an error message, or nil when done.
    func answerInvite(_ inv: IncomingInvite, accept: Bool, name: String) async -> String? {
        ActivityLog.ui(accept ? "Accept invitation" : "Decline invitation")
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

    // MARK: Ask to join

    /// Someone nearby asks to join this Mac's shared group (sheet on the main window).
    var incomingJoin: IncomingJoinRequest? {
        didSet { if let r = incomingJoin, r.id != oldValue?.id { ActivityLog.screen("Join request received") } }
    }
    /// The request this Mac sent, while it waits and once it was answered.
    var outgoingJoin: OutgoingJoin? {
        didSet {
            if let o = outgoingJoin, o.id != oldValue?.id { ActivityLog.screen("Asking to join sheet") }
            if let r = outgoingJoin?.outcome, oldValue?.outcome == nil { ActivityLog.info("ask", "Join request answered: \(r.rawValue)") }
        }
    }

    struct OutgoingJoin: Identifiable, Hashable {
        var request: OutgoingJoinRequest
        var model: String
        var outcome: InviteOutcome?
        var id: UInt64 { request.id }
    }

    /// Nearby devices whose shared group this Mac can ask to join.
    var joinable: [NearbyDevice] { invitable.filter(\.canAskToJoin) }

    /// Asks a nearby device to let this person join its shared group, as `name` (else my name in the team).
    func askToJoin(_ d: NearbyDevice, name: String? = nil) async {
        ActivityLog.ui("Ask to join (\(d.kind.rawValue))")
        guard requirePaid() else { return }
        let typed = name?.trimmingCharacters(in: .whitespacesAndNewlines)
        let n = (typed?.isEmpty ?? true) ? group.myPersonName : typed
        do {
            let req = try await core.askToJoin(nearbyId: d.id, name: n)
            outgoingJoin = OutgoingJoin(request: req, model: d.model)
        } catch {
            toasts.show(error: error)
            await reloadNearby()
        }
    }

    // `shown`: what the sheet/alert showed. Its button runs this in a Task, and closing the
    // sheet/alert clears the model's copy first, so the button passes it in.
    func cancelOutgoingJoin(_ shown: OutgoingJoin? = nil) async {
        ActivityLog.ui("Closed asking to join sheet")
        if let o = shown ?? outgoingJoin, o.outcome == nil { await core.cancelJoinRequest(id: o.request.id) }
        if shown == nil || outgoingJoin?.id == shown?.id { outgoingJoin = nil }
    }

    func joinRequestAnswered(id: UInt64, outcome: InviteOutcome) {
        guard outgoingJoin?.request.id == id else { return }
        outgoingJoin?.outcome = outcome
        if outcome == .joined {
            startingNewGroup = false
            Task { await refresh(); await reloadNearby() }
        }
    }

    /// Accept (they join as a new person) or decline the request on screen.
    func answerJoinRequest(_ req: IncomingJoinRequest, accept: Bool) async {
        ActivityLog.ui(accept ? "Accept join request" : "Decline join request")
        if accept && !requirePaid() { return }
        do {
            try await core.answerJoinRequest(id: req.id, accept: accept)
            if incomingJoin?.id == req.id { incomingJoin = nil }
            if accept {
                toasts.show(String(localized: "\(req.fromName) joined your shared group"), style: .success)
                await refresh()
            }
        } catch {
            if incomingJoin?.id == req.id { incomingJoin = nil }
            toasts.show(error: error)
        }
    }

    func joinOutcomeText(_ o: InviteOutcome, model: String) -> String {
        switch o {
        case .joined: return String(localized: "You joined the shared group on \(model)")
        case .declined: return String(localized: "\(model) said no this time")
        case .busy: return String(localized: "\(model) is answering someone else. Try again in a moment.")
        case .alreadyMember: return String(localized: "You're already in this group")
        case .noAnswer: return String(localized: "No answer from \(model). Make sure FaveShare is open on it, then try again.")
        case .failed: return String(localized: "Couldn't join through \(model). Try again.")
        }
    }

    // MARK: Leaving, removing people

    /// The teammate waiting for the "Remove <person>" confirmation.
    var personToRemove: PersonGroup?

    func leaveGroup() async {
        ActivityLog.ui("Stop syncing this Mac")
        leavingOnPurpose = true
        defer { leavingOnPurpose = false }
        do {
            try await core.leaveGroup()
            toasts.show(String(localized: "This Mac stopped syncing. Its favorites stay here."))
            await refresh()
        } catch { toasts.show(error: error) }
    }

    // `shown`: what the sheet/alert showed. Its button runs this in a Task, and closing the
    // sheet/alert clears the model's copy first, so the button passes it in.
    func confirmRemovePerson(_ shown: PersonGroup? = nil) async {
        ActivityLog.ui("Confirmed Remove person")
        guard let p = shown ?? personToRemove else { return }
        personToRemove = nil
        do {
            try await core.removePerson(personId: p.id)
            toasts.show(String(localized: "\(p.name ?? String(localized: "Teammate")) removed from the group"))
            await refresh()
        } catch { toasts.show(error: error) }
    }

    // MARK: Teams

    /// Sets the name teammates see. Returns an error message, or nil on success.
    func setPersonName(_ name: String) async -> String? {
        ActivityLog.ui("Set person name")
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

    /// This Mac's own name (each device has its own; another device never changes it).
    var thisDeviceName: String {
        group.members.first(where: \.isThisDevice)?.name ?? core.deviceName
    }

    /// Renames this Mac only. Returns an error message, or nil on success.
    func renameThisDevice(_ name: String) async -> String? {
        ActivityLog.ui("Renamed this device")
        let n = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !n.isEmpty else { return String(localized: "Give this device a name.") }
        do {
            try await core.renameThisDevice(n)
            // The core cleans the name (64 characters, 128 bytes): say the name it kept.
            await refresh()
            toasts.show(String(localized: "This Mac is now “\(thisDeviceName)”"), style: .success)
            return nil
        } catch {
            return (error as? LocalizedError)?.errorDescription ?? String(localized: "Something went wrong. Try again.")
        }
    }

    /// Remembers a member's address when Bonjour can't find it (kept across restarts).
    func connect(address: String) async -> String? {
        ActivityLog.ui("Connect by address")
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
