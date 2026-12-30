import Foundation
import Network
import LocalPocketKit
import LocalPocketRustCore
import LocalPocketInbox

/// The Share Extension's sender: the kit the app keeps in the Keychain, a short Bonjour browse,
/// and the core's kit sender. No database, no node (docs/protocol-send.md §4). Extension only:
/// the unit tests compile `ShareViewController.swift` without this file.
/// Starts the activity log for the Share Extension: the app's folder (`<App Group>/logs`), process
/// "share", so an export from the app holds both in time order.
@MainActor
func startShareActivityLog() {
    guard !ActivityLog.isActive, AppGroup.isProvisioned else { return }
    let version = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "?"
    let header = ActivityLog.makeHeader(edition: ActivityLog.appleEdition() + " (Share Extension)", osName: "iOS",
                                        model: "iPhone", deviceName: "iPhone")
    RustActivityLog.start(dir: AppGroup.shared().root.appendingPathComponent("logs", isDirectory: true), process: "share", header: header)
    ActivityLog.debug("start", "Share Extension \(version)")
}

@MainActor
func makeShareSender() -> ShareSending? {
    guard let kit = KeychainSendKitStore().read(), let sender = try? KitSender(kit: kit) else { return nil }
    return KitShareSender(sender: sender)
}

@MainActor
final class KitShareSender: ShareSending {
    private let sender: KitSender
    /// Addresses found by the browse, by Bonjour instance name.
    private var found: [String: [String]] = [:]

    init(sender: KitSender) { self.sender = sender }

    func targets() -> [SendTarget] { sender.targets() }

    func browse(for target: SendTarget?) async -> (instances: Set<String>, endpoints: [String]) {
        if let instance = target?.instance {
            found = await BonjourBrowse.run(seconds: 4, until: instance, resolveTimeout: 2)
        } else {
            found = await BonjourBrowse.run(seconds: 1.5)
        }
        return (Set(found.keys), found.values.flatMap { $0 })
    }

    func send(to target: SendTarget, items: [SendItem], progress: @escaping SendProgressHandler) async throws -> SendOutcome {
        // The target's own instance first, then everything else the browse found (the core checks
        // the device's key, so a wrong answer is simply skipped).
        var endpoints = target.instance.flatMap { found[$0] } ?? []
        for (name, addrs) in found where name != target.instance { endpoints += addrs }
        let sender = self.sender
        return try await sender.send(to: target.id, extraEndpoints: endpoints, items: items, progress: progress)
    }
}

/// Browses `_localpocket._tcp` for a moment and resolves each instance to numeric "host:port"
/// strings (IPv4 first) without connecting to it. With `until`, stops looking as soon as that
/// instance is seen.
enum BonjourBrowse {
    @MainActor
    static func run(seconds: Double, until wanted: String? = nil, resolveTimeout: TimeInterval = 1) async -> [String: [String]] {
        let browser = NWBrowser(for: .bonjour(type: "_localpocket._tcp", domain: nil), using: .tcp)
        var names: Set<String> = []
        browser.browseResultsChangedHandler = { results, _ in
            for r in results {
                if case .service(let name, _, _, _) = r.endpoint { names.insert(name) }
            }
        }
        browser.start(queue: .main)
        let end = ContinuousClock.now + .seconds(seconds)
        while ContinuousClock.now < end {
            if let wanted, names.contains(wanted) { break }
            try? await Task.sleep(for: wanted == nil ? end - ContinuousClock.now : .milliseconds(100))
            if Task.isCancelled { break }
        }
        browser.cancel()
        var out: [String: [String]] = [:]
        await withTaskGroup(of: (String, [String]).self) { group in
            for n in names {
                group.addTask { @MainActor in (n, await Resolver.resolve(name: n, timeout: resolveTimeout)) }
            }
            for await (n, addrs) in group where !addrs.isEmpty { out[n] = addrs }
        }
        return out
    }
}

/// `NetService` resolves an instance's addresses and port without opening a connection.
@MainActor
final class Resolver: NSObject, NetServiceDelegate {
    private var continuation: CheckedContinuation<[String], Never>?
    private let service: NetService

    private init(name: String) {
        service = NetService(domain: "local.", type: "_localpocket._tcp.", name: name)
    }

    static func resolve(name: String, timeout: TimeInterval) async -> [String] {
        let r = Resolver(name: name)
        return await withCheckedContinuation { c in
            r.continuation = c
            r.service.delegate = r
            r.service.resolve(withTimeout: timeout)
            Task { @MainActor in
                try? await Task.sleep(for: .seconds(timeout + 0.2))
                r.finish()
            }
        }
    }

    private func finish() {
        guard let c = continuation else { return }
        continuation = nil
        service.stop()
        let port = service.port
        var v4: [String] = [], v6: [String] = []
        for data in service.addresses ?? [] where port > 0 {
            data.withUnsafeBytes { raw in
                guard let sa = raw.baseAddress?.assumingMemoryBound(to: sockaddr.self) else { return }
                var host = [CChar](repeating: 0, count: Int(NI_MAXHOST))
                guard getnameinfo(sa, socklen_t(data.count), &host, socklen_t(host.count), nil, 0, NI_NUMERICHOST) == 0 else { return }
                let h = String(cString: host)
                if sa.pointee.sa_family == sa_family_t(AF_INET) { v4.append("\(h):\(port)") }
                else if !h.contains("%") { v6.append("[\(h)]:\(port)") }   // skip link-local with a zone
            }
        }
        c.resume(returning: v4 + v6)
    }

    nonisolated func netServiceDidResolveAddress(_ sender: NetService) {
        MainActor.assumeIsolated { finish() }
    }

    nonisolated func netService(_ sender: NetService, didNotResolve errorDict: [String: NSNumber]) {
        MainActor.assumeIsolated { finish() }
    }
}
