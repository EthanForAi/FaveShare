import SwiftUI
import Observation
import LocalPocketKit
import LocalPocketUI
import LocalPocketPlatform

/// Sync state for the toolbar pill, the menu bar and the wording of save/delete messages.
@MainActor
@Observable
final class SyncStatusModel {
    @ObservationIgnored let core: any LocalPocketCore

    private(set) var status = SyncStatus(phase: .noGroup, onlinePeers: 0, totalPeers: 0, pendingChanges: 0)
    private(set) var group = GroupState(hasGroup: false, members: [], passwordChangeRecommended: false, removedFromGroup: false)
    private(set) var settingsPaused = false
    /// The running sync coordinator (nil in tests and previews): tells "no subscription" and
    /// "off the network" apart, which the core's phase does not (both are `.offline` on a Mac,
    /// as is "every other device is away").
    var sync: SyncCoordinator?

    init(core: any LocalPocketCore) { self.core = core }

    /// Sync is off because no subscription covers it (the network may be fine).
    var needsSubscription: Bool { sync.map { !$0.syncEntitled } ?? false }

    /// This Mac is off Wi-Fi and Ethernet. Without a coordinator, `.offline` is taken to mean that.
    var offNetwork: Bool {
        guard let sync else { return status.phase == .offline || status.phase == .waitingForWiFi }
        return sync.isStarted && !(sync.networkOverride ?? sync.monitorAllowed)
    }

    func refresh() async {
        let s = await core.syncStatus()
        let g = try? await core.groupState()
        let settings = await core.settings()
        status = s
        if let g { group = g }
        settingsPaused = settings.syncPaused
    }

    /// Applies new values directly (used by tests and previews).
    func apply(status: SyncStatus, group: GroupState) {
        self.status = status
        self.group = group
    }

    var otherDevices: [DeviceInfo] { group.members.filter { !$0.isThisDevice } }
    /// This person's other devices. A teammate's devices are never "your" devices: an Only me
    /// favorite never goes to them, so "your iPhone" / "on all your devices" must not count them.
    /// (A member without a person id is one of mine: MockCore and older cores.)
    var myOtherDevices: [DeviceInfo] {
        otherDevices.filter { $0.personId == nil || $0.personId == group.myPersonId }
    }
    var isPaused: Bool { status.phase == .paused || settingsPaused }

    /// "iPhone", "Mac"… of my own other devices, for the save and delete wording.
    var myKindName: String? {
        let mine = myOtherDevices
        guard !mine.isEmpty else { return nil }
        if mine.count > 1 { return String(localized: "other devices") }
        return mine[0].kind.displayName
    }

    /// True when one of my own other devices can receive changes right now.
    var myDeviceReachable: Bool {
        guard group.hasGroup, !isPaused else { return false }
        switch status.phase {
        case .idle, .syncing: return myOtherDevices.contains(where: \.online)
        default: return false
        }
    }

    /// "iPhone", "Mac"… for phrases like "your iPhone".
    var peerKindName: String? {
        let others = otherDevices
        guard !others.isEmpty else { return nil }
        if others.count > 1 { return String(localized: "other devices") }
        return others[0].kind.displayName
    }

    /// True when at least one other member can receive changes right now.
    var peerReachable: Bool {
        guard group.hasGroup, !isPaused else { return false }
        switch status.phase {
        case .idle, .syncing: return status.onlinePeers > 0 || otherDevices.contains(where: \.online)
        default: return false
        }
    }

    enum Tone { case good, busy, warn, quiet }

    /// Text and tone of the status pill in the toolbar ("iPhone nearby").
    var pill: (text: String, tone: Tone) {
        if group.removedFromGroup { return (String(localized: "Removed from group"), .warn) }
        if !group.hasGroup { return (String(localized: "Sync not set up"), .quiet) }
        if isPaused || needsSubscription { return (String(localized: "Sync paused"), .quiet) }
        switch status.phase {
        // On the network with every other device away: named below ("iPhone away").
        case .offline where offNetwork: return (String(localized: "Offline"), .warn)
        case .waitingForWiFi: return (String(localized: "Waiting for Wi-Fi"), .warn)
        case .noGroup: return (String(localized: "Sync not set up"), .quiet)
        default: break
        }
        let others = otherDevices
        guard let first = others.first else { return (String(localized: "No other devices yet"), .quiet) }
        // Count only the devices that are actually here: "2 devices nearby" while one of them
        // showed "Away" in the list was wrong.
        let online = others.filter(\.online)
        if peerReachable {
            let here = online.isEmpty ? others : online
            let name = here.count == 1 ? here[0].name : String(localized: "\(here.count) devices")
            if status.phase == .syncing { return (String(localized: "Syncing with \(name)"), .busy) }
            return (String(localized: "\(name) nearby"), .good)
        }
        let name = others.count == 1 ? first.name : String(localized: "\(others.count) devices")
        return (String(localized: "\(name) away"), .warn)
    }

    var pillColor: Color {
        switch pill.tone {
        case .good: return LP.mint
        case .busy: return LP.primary
        case .warn: return LP.tang
        case .quiet: return LP.muted
        }
    }

    /// First line of the menu bar menu.
    var menuTitle: String {
        if group.removedFromGroup { return String(localized: "This Mac was removed from its sync group") }
        if !group.hasGroup { return String(localized: "Sync is not set up") }
        if isPaused || needsSubscription { return String(localized: "Sync is paused") }
        switch status.phase {
        case .offline where offNetwork, .waitingForWiFi:
            return String(localized: "Waiting for Wi-Fi or Ethernet")
        default: break
        }
        guard let kind = myKindName else {
            // Only teammates' devices: never "your …"; name them as the pill does.
            guard let first = otherDevices.first else { return String(localized: "No other devices yet") }
            let name = otherDevices.count == 1 ? first.name : String(localized: "\(otherDevices.count) devices")
            if !peerReachable { return String(localized: "\(name) away") }
            if status.phase == .syncing { return String(localized: "Syncing with \(name)") }
            return String(localized: "Up to date")
        }
        if !myDeviceReachable {
            return status.pendingChanges > 0
                ? String(localized: "\(status.pendingChanges) changes waiting for your \(kind)")
                : String(localized: "Your \(kind) is away")
        }
        if status.phase == .syncing { return String(localized: "Syncing with your \(kind)…") }
        return String(localized: "Up to date with your \(kind)")
    }

    /// Toast after saving a favorite (prototype wording).
    var savedMessage: String {
        guard group.hasGroup, let kind = myKindName else { return String(localized: "Saved to Favorites") }
        if myDeviceReachable { return String(localized: "Saved. On its way to your \(kind).") }
        return String(localized: "Saved. It will reach your \(kind) on Wi-Fi.")
    }

    /// Body text of the delete confirmation.
    var deleteExplanation: String {
        if group.hasGroup, let kind = myKindName {
            return String(localized: "It leaves your Mac and your \(kind). You can restore it from Recently deleted for 30 days.")
        }
        return String(localized: "It moves to Recently deleted. You can restore it for 30 days.")
    }

    var deletedToast: String {
        group.hasGroup && myKindName != nil ? String(localized: "Deleted on all your devices") : String(localized: "Moved to Recently deleted")
    }

    var restoredToast: String {
        group.hasGroup && myKindName != nil ? String(localized: "Restored on all your devices") : String(localized: "Restored")
    }

    var deleteButtonTitle: String {
        group.hasGroup && myKindName != nil ? String(localized: "Delete on all devices") : String(localized: "Delete")
    }
}

extension DeviceKind {
    var displayName: String {
        switch self {
        case .mac: return String(localized: "Mac")
        case .iphone: return String(localized: "iPhone")
        case .ipad: return String(localized: "iPad")
        case .windows: return String(localized: "PC")
        case .android: return String(localized: "Android phone")
        case .other: return String(localized: "device")
        }
    }

    var symbol: String {
        switch self {
        case .mac: return "laptopcomputer"
        case .iphone: return "iphone"
        case .ipad: return "ipad"
        case .windows: return "pc"
        case .android: return "smartphone"
        case .other: return "desktopcomputer"
        }
    }
}
