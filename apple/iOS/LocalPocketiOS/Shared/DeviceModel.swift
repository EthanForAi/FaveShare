import Foundation
import UIKit

/// This iPhone's model ("iPhone 15"), so other devices can tell iPhones apart even though iOS
/// gives apps only the generic name "iPhone" (the name set in Settings needs a special
/// entitlement from Apple).
enum DeviceModel {
    /// "iPhone 15", or nil for a model not in the list.
    static var marketingName: String? {
        guard let id = identifier else { return nil }
        return names[id]
    }

    /// "iPhone15,4" (the simulator reports the model it simulates).
    static var identifier: String? {
        if let sim = ProcessInfo.processInfo.environment["SIMULATOR_MODEL_IDENTIFIER"] { return sim }
        var info = utsname()
        uname(&info)
        let id = withUnsafeBytes(of: &info.machine) { raw in
            String(decoding: raw.prefix(while: { $0 != 0 }), as: UTF8.self)
        }
        return id.isEmpty ? nil : id
    }

    /// A default name for this iPhone: "Wen's iPhone 15", or "iPhone 15" without a person name.
    static func defaultName(person: String?) -> String? {
        guard let model = marketingName else { return nil }
        guard let p = person?.trimmingCharacters(in: .whitespacesAndNewlines), !p.isEmpty else { return model }
        return String(localized: "\(p)'s \(model)", comment: "Default device name: person's name, then the iPhone model")
    }

    /// The name iOS gives apps without the user-assigned-device-name entitlement.
    static func isGeneric(_ name: String) -> Bool {
        ["iphone", "ipad", "ipod touch", ""].contains(name.trimmingCharacters(in: .whitespaces).lowercased())
    }

    private static let names: [String: String] = [
        "iPhone12,1": "iPhone 11", "iPhone12,3": "iPhone 11 Pro", "iPhone12,5": "iPhone 11 Pro Max",
        "iPhone12,8": "iPhone SE",
        "iPhone13,1": "iPhone 12 mini", "iPhone13,2": "iPhone 12", "iPhone13,3": "iPhone 12 Pro", "iPhone13,4": "iPhone 12 Pro Max",
        "iPhone14,4": "iPhone 13 mini", "iPhone14,5": "iPhone 13", "iPhone14,2": "iPhone 13 Pro", "iPhone14,3": "iPhone 13 Pro Max",
        "iPhone14,6": "iPhone SE",
        "iPhone14,7": "iPhone 14", "iPhone14,8": "iPhone 14 Plus", "iPhone15,2": "iPhone 14 Pro", "iPhone15,3": "iPhone 14 Pro Max",
        "iPhone15,4": "iPhone 15", "iPhone15,5": "iPhone 15 Plus", "iPhone16,1": "iPhone 15 Pro", "iPhone16,2": "iPhone 15 Pro Max",
        "iPhone17,3": "iPhone 16", "iPhone17,4": "iPhone 16 Plus", "iPhone17,1": "iPhone 16 Pro", "iPhone17,2": "iPhone 16 Pro Max",
        "iPhone17,5": "iPhone 16e",
        "iPhone18,3": "iPhone 17", "iPhone18,1": "iPhone 17 Pro", "iPhone18,2": "iPhone 17 Pro Max",
    ]
}
