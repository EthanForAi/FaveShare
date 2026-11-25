import Foundation

/// The in-app language choice (Settings › Language).
///
/// Stored the way the system stores the per-app language: `AppleLanguages` in the app's own
/// defaults domain (iOS Settings › LocalPocket › Language and macOS System Settings › General ›
/// Language & Region › Applications write the same key). Removing the key follows the system.
/// Bundles pick their localization at launch, so a change takes effect after a restart.
public enum AppLanguage: String, CaseIterable, Identifiable, Sendable {
    case system
    case english = "en"
    case simplifiedChinese = "zh-Hans"
    case traditionalChinese = "zh-Hant"

    public var id: String { rawValue }

    static let key = "AppleLanguages"

    /// The language's own name ("English", "简体中文", "繁體中文"); "Follow system" is localized.
    public var nativeName: String {
        switch self {
        case .system: return CoreText.l("Follow system")
        case .english: return "English"
        case .simplifiedChinese: return "简体中文"
        case .traditionalChinese: return "繁體中文"
        }
    }

    /// The saved choice. Only the app's own domain counts (not the global system list, nor a
    /// `-AppleLanguages` launch argument).
    public static func current(_ defaults: UserDefaults = .standard, domain: String? = Bundle.main.bundleIdentifier) -> AppLanguage {
        guard let domain, let list = defaults.persistentDomain(forName: domain)?[key] as? [String], let first = list.first else {
            return .system
        }
        return match(first)
    }

    /// Maps a language identifier such as "zh-Hans-CN", "zh-TW" or "en-GB" to a choice.
    public static func match(_ identifier: String) -> AppLanguage {
        let id = identifier.lowercased()
        if id.hasPrefix("en") { return .english }
        if id.hasPrefix("zh") {
            if id.contains("hant") || id.hasPrefix("zh-tw") || id.hasPrefix("zh-hk") || id.hasPrefix("zh-mo") { return .traditionalChinese }
            return .simplifiedChinese
        }
        return .system
    }

    /// Saves the choice; it applies at the next launch.
    public func apply(_ defaults: UserDefaults = .standard) {
        if defaults === UserDefaults.standard { _ = Self.atLaunch }   // capture before changing it
        if self == .system {
            defaults.removeObject(forKey: Self.key)
        } else {
            defaults.set([rawValue], forKey: Self.key)
        }
    }

    /// The choice that was saved when this process started (what the UI is showing now). Read
    /// once at startup (and before the first `apply`), so it never sees a later change.
    public static let atLaunch: AppLanguage = current()
}
