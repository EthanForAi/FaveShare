import Foundation
import IOKit

/// This Mac's model family ("MacBook Pro", "Mac mini", "iMac"), shown to nearby devices so
/// they can tell Macs apart before joining. Never the user's computer name.
enum MacModel {
    static let marketingName: String? = fromDeviceTree() ?? fromIdentifier()

    /// Apple silicon: "MacBook Pro (14-inch, Nov 2024)" from the device tree, without the details.
    private static func fromDeviceTree() -> String? {
        let entry = IORegistryEntryFromPath(kIOMainPortDefault, "IODeviceTree:/product")
        guard entry != MACH_PORT_NULL else { return nil }
        defer { IOObjectRelease(entry) }
        guard let data = IORegistryEntryCreateCFProperty(entry, "product-name" as CFString, kCFAllocatorDefault, 0)?
            .takeRetainedValue() as? Data else { return nil }
        let full = String(decoding: data.prefix(while: { $0 != 0 }), as: UTF8.self)
        return family(full.components(separatedBy: " (").first ?? full)
    }

    /// Intel Macs: "MacBookPro16,1" → "MacBook Pro".
    private static func fromIdentifier() -> String? {
        var size = 0
        sysctlbyname("hw.model", nil, &size, nil, 0)
        guard size > 0 else { return nil }
        var buf = [CChar](repeating: 0, count: size)
        sysctlbyname("hw.model", &buf, &size, nil, 0)
        let id = String(cString: buf)
        let prefixes: [(String, String)] = [("MacBookPro", "MacBook Pro"), ("MacBookAir", "MacBook Air"), ("MacBook", "MacBook"),
                                            ("Macmini", "Mac mini"), ("MacPro", "Mac Pro"), ("iMacPro", "iMac Pro"), ("iMac", "iMac")]
        return prefixes.first { id.hasPrefix($0.0) }.map(\.1)
    }

    /// Keeps a known family name only (plain letters, spaces and digits).
    private static func family(_ s: String) -> String? {
        let t = s.trimmingCharacters(in: .whitespaces)
        guard (t.hasPrefix("Mac") || t.hasPrefix("iMac")), t.count <= 40,
              t.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == " ") }) else { return nil }
        return t
    }
}
