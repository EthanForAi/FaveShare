import Foundation
import Network
import LocalPocketKit

/// Tells the core whether sync may run: on the Mac, Wi-Fi or wired Ethernet (architecture §7.4).
final class NetworkMonitor: @unchecked Sendable {
    private let monitor = NWPathMonitor()
    private let queue = DispatchQueue(label: "com.localpocket.mac.network")
    private let onChange: @MainActor (Bool) -> Void
    private var last: Bool?

    init(onChange: @escaping @MainActor (Bool) -> Void) { self.onChange = onChange }

    /// LAN sync never routes through a VPN tunnel or cellular, so look for a Wi-Fi or Ethernet interface.
    static func syncAllowed(_ path: NWPath) -> Bool {
        guard path.status == .satisfied else { return false }
        return path.availableInterfaces.contains { $0.type == .wifi || $0.type == .wiredEthernet }
    }

    func start() {
        monitor.pathUpdateHandler = { [weak self] path in
            guard let self else { return }
            let allowed = Self.syncAllowed(path)
            guard allowed != self.last else { return }
            self.last = allowed
            Task { @MainActor in self.onChange(allowed) }
        }
        monitor.start(queue: queue)
    }

    func stop() { monitor.cancel() }
}

/// INTEGRATION HOOK (mac-app): Bonjour advertising and browsing.
///
/// The mock core needs no discovery. At integration with the Rust core:
/// 1. When `core.discoveryInfo()` returns a value, advertise it with an `NWListener` service
///    (`serviceType`, `instanceName`, `txt`) on the core's port; stop when it returns nil.
/// 2. Browse `_localpocket._tcp` with `NWBrowser`, resolve results to `PeerEndpoint`s
///    (host, port, TXT `groupTag`, `shortCode`) and pass them to `core.peersChanged(_:)`.
/// 3. Re-run both on every `setNetworkAllowed` change and on `.membersChanged`.
/// The Info.plist already declares `NSBonjourServices` and `NSLocalNetworkUsageDescription`.
@MainActor
final class DiscoveryService {
    private let core: any LocalPocketCore
    init(core: any LocalPocketCore) { self.core = core }

    /// Called after every network change.
    func networkChanged(allowed: Bool) async {
        // TODO(mac-app): advertise/browse with Network.framework once the Rust core owns a real listener.
        _ = await core.discoveryInfo()
    }

    /// Best-effort LAN address of this Mac for the manual "enter the Mac address" fallback (architecture §8.5).
    static func localIPv4Address() -> String? {
        var ifaddr: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&ifaddr) == 0, let first = ifaddr else { return nil }
        defer { freeifaddrs(ifaddr) }
        var best: String?
        for ptr in sequence(first: first, next: { $0.pointee.ifa_next }) {
            let ifa = ptr.pointee
            guard let addr = ifa.ifa_addr, addr.pointee.sa_family == UInt8(AF_INET) else { continue }
            let flags = Int32(ifa.ifa_flags)
            guard flags & IFF_UP != 0, flags & IFF_LOOPBACK == 0 else { continue }
            let name = String(cString: ifa.ifa_name)
            guard name.hasPrefix("en") else { continue }
            var host = [CChar](repeating: 0, count: Int(NI_MAXHOST))
            if getnameinfo(addr, socklen_t(addr.pointee.sa_len), &host, socklen_t(host.count), nil, 0, NI_NUMERICHOST) == 0 {
                let ip = String(cString: host)
                if name == "en0" { return ip }
                best = best ?? ip
            }
        }
        return best
    }
}
