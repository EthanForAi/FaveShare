import Foundation
import SystemConfiguration

/// This Mac's addresses for the manual "enter the Mac's address" fallback (architecture §8.5).
enum LocalAddress {
    /// Bonjour host name, e.g. "Wens-MacBook-Pro.local".
    static func hostName() -> String? {
        guard let name = SCDynamicStoreCopyLocalHostName(nil) as String?, !name.isEmpty else { return nil }
        return name + ".local"
    }

    /// Best-effort LAN IPv4 address (Wi-Fi/Ethernet `en*` interfaces, `en0` preferred).
    static func ipv4() -> String? {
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

    /// Parses "host:port", "[v6]:port" or "host port". Returns nil for anything else.
    static func parse(_ text: String) -> (host: String, port: UInt16)? {
        let s = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !s.isEmpty else { return nil }
        var host: Substring
        var portText: Substring
        if s.hasPrefix("[") {
            guard let close = s.firstIndex(of: "]") else { return nil }
            host = s[s.index(after: s.startIndex)..<close]
            let rest = s[s.index(after: close)...]
            guard rest.hasPrefix(":") else { return nil }
            portText = rest.dropFirst()
        } else if let sep = s.lastIndex(where: { $0 == ":" || $0 == " " }) {
            host = s[..<sep]
            portText = s[s.index(after: sep)...]
            if host.contains(":") { return nil }   // bare IPv6 needs brackets
        } else {
            return nil
        }
        host = host.trimmingCharacters(in: .whitespaces)[...]
        guard !host.isEmpty, let port = UInt16(portText.trimmingCharacters(in: .whitespaces)), port > 0 else { return nil }
        return (String(host), port)
    }
}
