import Foundation
import LocalPocketKit

/// TXT record conventions for `_localpocket._tcp` (architecture §8.5).
///
/// | key | meaning |
/// |-----|---------|
/// | `v` | protocol version |
/// | `k` | device kind: `mac`, `iphone`, `ipad`, … |
/// | `n` | display name shown to devices that are not yet in a group (generic, e.g. "Mac") |
/// | `c` | short code shown on both devices so the user can pick the right one |
/// | `g` | rotating group tag (hex), only when the device is in a group |
/// | `i` | `1`: accepts nearby invites (1.1 and later) |
/// | `s` | rotating shared-group tag (hex), only when the device is in a shared group |
/// | `j` | `1`: in a group and takes "Ask to join" requests (1.2 and later) |
///
/// Long-form aliases (`kind`, `name`, `code`, `tag`) are accepted when parsing.
public enum DiscoveryTXT {
    public static let serviceType = "_localpocket._tcp"
    public static let versionKey = "v", kindKey = "k", nameKey = "n", codeKey = "c", groupTagKey = "g", invitesKey = "i", sharedTagKey = "s", joinRequestsKey = "j"

    // MARK: Wire format (RFC 6763 §6)

    /// Encodes a dictionary as DNS TXT rdata: length-prefixed `key=value` strings, keys sorted.
    /// Entries longer than 255 bytes are dropped. An empty dictionary encodes as one empty string.
    public static func encode(_ txt: [String: String]) -> Data {
        var out = Data()
        for key in txt.keys.sorted() where !key.isEmpty && !key.contains("=") {
            let entry = Array("\(key)=\(txt[key] ?? "")".utf8)
            guard entry.count <= 255 else { continue }
            out.append(UInt8(entry.count))
            out.append(contentsOf: entry)
        }
        if out.isEmpty { out.append(0) }
        return out
    }

    /// Decodes DNS TXT rdata. Keys are case-insensitive (lowercased); the first occurrence wins;
    /// a key without `=` maps to an empty value; malformed trailing bytes are ignored.
    public static func decode(_ data: Data) -> [String: String] {
        var result: [String: String] = [:]
        let bytes = [UInt8](data)
        var i = 0
        while i < bytes.count {
            let len = Int(bytes[i]); i += 1
            guard len > 0 else { continue }
            guard i + len <= bytes.count else { break }
            let entry = bytes[i..<(i + len)]; i += len
            let key: String, value: String
            if let eq = entry.firstIndex(of: UInt8(ascii: "=")) {
                key = String(decoding: entry[entry.startIndex..<eq], as: UTF8.self)
                value = String(decoding: entry[(eq + 1)...], as: UTF8.self)
            } else {
                key = String(decoding: entry, as: UTF8.self); value = ""
            }
            let k = key.lowercased()
            guard !k.isEmpty, result[k] == nil else { continue }
            result[k] = value
        }
        return result
    }

    // MARK: Mapping

    /// Builds a `PeerEndpoint` from a resolved service. Unknown kinds map to `.other`; a missing or
    /// unusable name falls back to the kind ("Mac", "iPhone"). `instanceName` is the Bonjour service
    /// name, passed on so the core can tell services apart across address changes.
    public static func endpoint(host: String, port: UInt16, txt: [String: String], instanceName: String? = nil) -> PeerEndpoint {
        let t = Dictionary(txt.map { ($0.key.lowercased(), $0.value) }, uniquingKeysWith: { a, _ in a })
        let kindRaw = (t[kindKey] ?? t["kind"] ?? "").lowercased()
        let kind = DeviceKind(rawValue: kindRaw) ?? .other
        let name = sanitize(t[nameKey] ?? t["name"], maxLength: 64) ?? defaultName(for: kind)
        let code = sanitize(t[codeKey] ?? t["code"], maxLength: 12)
        let tag = sanitize(t[groupTagKey] ?? t["tag"], maxLength: 64)
        return PeerEndpoint(host: normalizedHost(host), port: port, name: name, kind: kind, shortCode: code, groupTag: tag,
                            instanceName: instanceName, acceptsInvites: t[invitesKey] == "1",
                            sharedTag: sanitize(t[sharedTagKey], maxLength: 64),
                            acceptsJoinRequests: t[joinRequestsKey] == "1")
    }

    /// "MacBook.local." → "MacBook.local"
    public static func normalizedHost(_ host: String) -> String {
        var h = host.trimmingCharacters(in: .whitespaces)
        while h.hasSuffix(".") { h.removeLast() }
        return h
    }

    public static func defaultName(for kind: DeviceKind) -> String {
        switch kind {
        case .mac: return "Mac"
        case .iphone: return "iPhone"
        case .ipad: return "iPad"
        case .windows: return "Windows PC"
        case .android: return "Android"
        case .other: return "Device"
        }
    }

    /// Strips control characters and trims; nil when empty.
    static func sanitize(_ s: String?, maxLength: Int) -> String? {
        guard let s else { return nil }
        let cleaned = String(String.UnicodeScalarView(s.unicodeScalars.filter { !CharacterSet.controlCharacters.contains($0) }))
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleaned.isEmpty else { return nil }
        return String(cleaned.prefix(maxLength))
    }
}
