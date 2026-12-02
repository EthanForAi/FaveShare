import Foundation
import dnssd
import LocalPocketKit

/// Something that can publish (or withdraw) this device's Bonjour service.
@MainActor
public protocol ServiceAdvertising: AnyObject {
    /// Publish `info`, update it in place, or stop advertising when nil.
    func update(_ info: DiscoveryInfo?)
}

/// Advertises `_localpocket._tcp` with `DNSServiceRegister` (architecture §8.5).
///
/// The core owns the listening socket; this only announces its port. When only the TXT record
/// changes (e.g. the daily group tag rotates) the record is updated in place; a new name, type or
/// port re-registers.
@MainActor
public final class BonjourAdvertiser: ServiceAdvertising {
    public private(set) var current: DiscoveryInfo?
    /// Last DNS-SD error code (e.g. `kDNSServiceErr_PolicyDenied` when local network access is off).
    public private(set) var lastError: Int32?
    /// Called on the main actor when registration fails.
    public var onError: ((Int32) -> Void)?
    nonisolated(unsafe) private var ref: DNSServiceRef?

    public init() {}

    public func update(_ info: DiscoveryInfo?) {
        guard info != current else { return }
        guard let info else { stop(); return }
        if let ref, let cur = current, cur.instanceName == info.instanceName, cur.serviceType == info.serviceType, cur.port == info.port {
            let txt = DiscoveryTXT.encode(info.txt)
            let err = txt.withUnsafeBytes { DNSServiceUpdateRecord(ref, nil, 0, UInt16(txt.count), $0.baseAddress, 0) }
            if err == kDNSServiceErr_NoError { current = info; return }
        }
        stop()
        register(info)
    }

    public func stop() {
        if let ref { DNSServiceRefDeallocate(ref) }
        ref = nil
        current = nil
    }

    private func register(_ info: DiscoveryInfo) {
        let txt = DiscoveryTXT.encode(info.txt)
        var newRef: DNSServiceRef?
        let ctx = Unmanaged.passUnretained(self).toOpaque()
        let err: DNSServiceErrorType = txt.withUnsafeBytes { buf in
            DNSServiceRegister(&newRef, 0, 0, info.instanceName, info.serviceType, nil, nil, info.port.bigEndian,
                               UInt16(buf.count), buf.baseAddress, { _, _, code, _, _, _, context in
                guard code != kDNSServiceErr_NoError, let context else { return }
                let me = Unmanaged<BonjourAdvertiser>.fromOpaque(context).takeUnretainedValue()
                MainActor.assumeIsolated { me.failed(code) }
            }, ctx)
        }
        guard err == kDNSServiceErr_NoError, let newRef else { failed(err); return }
        DNSServiceSetDispatchQueue(newRef, .main)
        ref = newRef
        current = info
        lastError = nil
        ActivityLog.info("bonjour", "Advertiser: registered")
    }

    private func failed(_ code: Int32) {
        lastError = code
        ActivityLog.log(code == kDNSServiceErr_PolicyDenied ? .warn : .error, "bonjour",
                        code == kDNSServiceErr_PolicyDenied ? "Advertiser: permission denied (\(code))" : "Advertiser: failed (\(code))")
        onError?(code)
    }

    deinit {
        if let ref { DNSServiceRefDeallocate(ref) }
    }
}
