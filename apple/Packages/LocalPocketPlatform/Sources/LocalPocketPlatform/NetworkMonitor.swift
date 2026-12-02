import Foundation
import Network
import LocalPocketKit

/// Interface types that matter for the Wi-Fi-only rule.
public enum InterfaceKind: String, Sendable, Hashable {
    case wifi, wired, cellular, loopback, other

    init(_ t: NWInterface.InterfaceType) {
        switch t {
        case .wifi: self = .wifi
        case .wiredEthernet: self = .wired
        case .cellular: self = .cellular
        case .loopback: self = .loopback
        default: self = .other
        }
    }
}

/// The fixed sync-network rule (PRD §8.3, architecture §7.4). Not a user setting.
public enum NetworkPolicy: String, Sendable {
    /// iPhone/iPad: Wi-Fi only, never cellular. A hotspot the phone joins is Wi-Fi.
    case phone
    /// Mac: Wi-Fi or wired Ethernet.
    case desktop
    /// iOS Simulator: borrows the Mac's interfaces, which may report as Ethernet.
    case simulator

    /// The policy for the running platform.
    public static var current: NetworkPolicy {
        #if targetEnvironment(simulator)
        return .simulator
        #elseif os(iOS) || os(visionOS)
        return .phone
        #else
        return .desktop
        #endif
    }

    /// Whether sync may run given the interfaces that are currently up.
    /// Path "satisfied" is not required: a LAN without internet still syncs (TC19).
    public func allows(_ interfaces: Set<InterfaceKind>) -> Bool {
        switch self {
        case .phone: return interfaces.contains(.wifi)
        case .desktop, .simulator: return interfaces.contains(.wifi) || interfaces.contains(.wired)
        }
    }
}

/// Source of "sync allowed" changes. `NetworkMonitor` is the real one; tests use fakes.
@MainActor
public protocol NetworkPathProviding: AnyObject {
    var isAllowed: Bool { get }
    /// Starts monitoring; `onChange` is called on the main actor with the new value.
    func start(onChange: @escaping @MainActor (Bool) -> Void)
    func stop()
}

/// `NWPathMonitor` wrapper applying `NetworkPolicy`.
@MainActor
public final class NetworkMonitor: NetworkPathProviding {
    public let policy: NetworkPolicy
    public private(set) var isAllowed: Bool
    /// Interface kinds currently up (for diagnostics and the Devices screen).
    public private(set) var interfaces: Set<InterfaceKind> = []
    private var monitor: NWPathMonitor?
    private var onChange: (@MainActor (Bool) -> Void)?

    public init(policy: NetworkPolicy = .current) {
        self.policy = policy
        // Not allowed until the first path arrives (a few ms after start).
        self.isAllowed = false
    }

    public func start(onChange: @escaping @MainActor (Bool) -> Void) {
        self.onChange = onChange
        guard monitor == nil else { onChange(isAllowed); return }
        let m = NWPathMonitor()
        m.pathUpdateHandler = { [weak self] path in
            let kinds = Set(path.availableInterfaces.map { InterfaceKind($0.type) })
            Task { @MainActor in self?.apply(kinds) }
        }
        monitor = m
        m.start(queue: DispatchQueue(label: "com.localpocket.network-monitor"))
    }

    public func stop() {
        monitor?.cancel()
        monitor = nil
    }

    func apply(_ kinds: Set<InterfaceKind>) {
        interfaces = kinds
        ActivityLog.change("net", key: "interfaces", "Interfaces: \(kinds.isEmpty ? "none" : kinds.map(\.rawValue).sorted().joined(separator: ","))")
        // Reported even when the value is unchanged: a switch between two Wi-Fi networks keeps
        // "allowed" but the coordinator should re-advertise and re-browse on the new network.
        isAllowed = policy.allows(kinds)
        onChange?(isAllowed)
    }
}
