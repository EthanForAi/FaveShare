import Foundation
import Network
import dnssd
import LocalPocketKit

/// State of local-network discovery, for the UI.
public enum BrowserState: Equatable, Sendable {
    case idle
    case browsing
    /// The user turned off Local Network access for LocalPocket (Settings > Privacy > Local Network).
    case permissionDenied
    /// Waiting for a usable network, or another DNS-SD error.
    case waiting(String)
    case failed(String)
}

/// A resolved Bonjour service.
public struct DiscoveredService: Equatable, Sendable {
    /// The Bonjour instance name (random per install, see §8.5). Used to skip our own advertisement.
    public var instanceName: String
    public var endpoint: PeerEndpoint
    public init(instanceName: String, endpoint: PeerEndpoint) { self.instanceName = instanceName; self.endpoint = endpoint }
}

/// Something that browses for LocalPocket services.
@MainActor
public protocol ServiceBrowsing: AnyObject {
    var onResults: (([DiscoveredService]) -> Void)? { get set }
    var onStateChange: ((BrowserState) -> Void)? { get set }
    func start(serviceType: String)
    func stop()
}

/// `NWBrowser` for `_localpocket._tcp` with TXT records; each result is resolved to host + port with
/// `DNSServiceResolve` (no connection is opened to the peer just to learn its address).
@MainActor
public final class BonjourBrowser: ServiceBrowsing {
    public var onResults: (([DiscoveredService]) -> Void)?
    public var onStateChange: ((BrowserState) -> Void)?
    public private(set) var state: BrowserState = .idle { didSet { if state != oldValue { onStateChange?(state) } } }

    private var browser: NWBrowser?
    private var resolvers: [String: ServiceResolver] = [:]
    private var resolved: [String: DiscoveredService] = [:]
    private var txtByKey: [String: [String: String]] = [:]

    public init() {}

    public func start(serviceType: String = DiscoveryTXT.serviceType) {
        guard browser == nil else { return }
        let params = NWParameters()
        params.includePeerToPeer = false
        let b = NWBrowser(for: .bonjourWithTXTRecord(type: serviceType, domain: "local."), using: params)
        b.stateUpdateHandler = { [weak self] st in MainActor.assumeIsolated { self?.handle(st) } }
        b.browseResultsChangedHandler = { [weak self] results, _ in MainActor.assumeIsolated { self?.handle(results) } }
        browser = b
        state = .browsing
        b.start(queue: .main)
    }

    public func stop() {
        browser?.cancel()
        browser = nil
        resolvers.values.forEach { $0.cancel() }
        resolvers = [:]
        resolved = [:]
        txtByKey = [:]
        state = .idle
        onResults?([])
    }

    private func handle(_ st: NWBrowser.State) {
        switch st {
        case .ready: state = .browsing
        case .waiting(let e): state = Self.isPolicyDenied(e) ? .permissionDenied : .waiting(e.debugDescription)
        case .failed(let e): state = Self.isPolicyDenied(e) ? .permissionDenied : .failed(e.debugDescription)
        case .cancelled, .setup: break
        @unknown default: break
        }
    }

    /// `kDNSServiceErr_PolicyDenied` is what NWBrowser reports when Local Network access is off.
    public static func isPolicyDenied(_ e: NWError) -> Bool {
        if case .dns(let code) = e { return code == DNSServiceErrorType(kDNSServiceErr_PolicyDenied) }
        return false
    }

    private func handle(_ results: Set<NWBrowser.Result>) {
        var live = Set<String>()
        for r in results {
            guard case let .service(name, type, domain, interface) = r.endpoint else { continue }
            let key = "\(name)|\(type)|\(domain)"
            guard !live.contains(key) else { continue }   // same service seen on several interfaces
            live.insert(key)
            var txt: [String: String] = [:]
            if case let .bonjour(record) = r.metadata { txt = record.dictionary }
            let txtChanged = txtByKey[key] != txt
            txtByKey[key] = txt
            if resolved[key] != nil && !txtChanged { continue }
            if let existing = resolved[key], txtChanged {
                // Address is unchanged; refresh TXT-derived fields without re-resolving.
                let e = existing.endpoint
                resolved[key] = DiscoveredService(instanceName: name, endpoint: DiscoveryTXT.endpoint(host: e.host, port: e.port, txt: txt, instanceName: name))
                continue
            }
            guard resolvers[key] == nil else { continue }
            let resolver = ServiceResolver(name: name, type: type, domain: domain, interfaceIndex: UInt32(interface?.index ?? 0)) { [weak self] host, port in
                guard let self else { return }
                self.resolvers[key]?.cancel()
                self.resolvers[key] = nil
                guard self.txtByKey[key] != nil else { return }   // vanished meanwhile
                self.resolved[key] = DiscoveredService(instanceName: name, endpoint: DiscoveryTXT.endpoint(host: host, port: port, txt: self.txtByKey[key] ?? [:], instanceName: name))
                self.publish()
            }
            resolvers[key] = resolver
            resolver.start()
        }
        for key in Set(txtByKey.keys).subtracting(live) {
            txtByKey[key] = nil
            resolved[key] = nil
            resolvers[key]?.cancel()
            resolvers[key] = nil
        }
        publish()
    }

    private func publish() {
        onResults?(resolved.values.sorted { $0.endpoint.name < $1.endpoint.name })
    }
}

/// One `DNSServiceResolve` call, delivering the first answer on the main queue.
@MainActor
final class ServiceResolver {
    private let name: String, type: String, domain: String, interfaceIndex: UInt32
    private let completion: (String, UInt16) -> Void
    nonisolated(unsafe) private var ref: DNSServiceRef?

    init(name: String, type: String, domain: String, interfaceIndex: UInt32, completion: @escaping (String, UInt16) -> Void) {
        self.name = name; self.type = type; self.domain = domain; self.interfaceIndex = interfaceIndex; self.completion = completion
    }

    func start() {
        let ctx = Unmanaged.passUnretained(self).toOpaque()
        var newRef: DNSServiceRef?
        let err = DNSServiceResolve(&newRef, 0, interfaceIndex, name, type, domain, { _, _, _, code, _, hostTarget, port, _, _, context in
            guard code == kDNSServiceErr_NoError, let context, let hostTarget else { return }
            let me = Unmanaged<ServiceResolver>.fromOpaque(context).takeUnretainedValue()
            let host = String(cString: hostTarget)
            let p = UInt16(bigEndian: port)
            MainActor.assumeIsolated { me.completion(host, p) }
        }, ctx)
        guard err == kDNSServiceErr_NoError, let newRef else { return }
        DNSServiceSetDispatchQueue(newRef, .main)
        ref = newRef
    }

    func cancel() {
        if let ref { DNSServiceRefDeallocate(ref) }
        ref = nil
    }

    deinit {
        if let ref { DNSServiceRefDeallocate(ref) }
    }
}
