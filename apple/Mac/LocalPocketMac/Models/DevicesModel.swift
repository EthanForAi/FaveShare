import Foundation
import Observation
import LocalPocketKit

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

    private(set) var group = GroupState(hasGroup: false, members: [], passwordChangeRecommended: false, removedFromGroup: false)
    private(set) var revealedPassword: String?
    private(set) var discovery: DiscoveryInfo?
    /// A peer runs an incompatible protocol version.
    var versionMismatchDevice: String?
    var memberToRemove: DeviceInfo?
    var showChangePassword = false
    var startingNewGroup = false

    init(core: any LocalPocketCore, toasts: ToastCenter) {
        self.core = core
        self.toasts = toasts
    }

    var thisDevice: DeviceInfo? { group.members.first(where: \.isThisDevice) }
    var others: [DeviceInfo] { group.members.filter { !$0.isThisDevice } }

    func refresh() async {
        if let g = try? await core.groupState() {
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
    func createGroup(password: String) async -> String? {
        guard PasswordStrength.evaluate(password) != .tooShort else { return PasswordStrength.tooShort.label }
        do {
            try await core.createGroup(password: password)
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

    /// Address for the manual "enter the Mac address" fallback.
    var manualAddress: String? {
        guard let ip = DiscoveryService.localIPv4Address() else { return nil }
        if let port = discovery?.port { return "\(ip):\(port)" }
        return ip
    }
}
