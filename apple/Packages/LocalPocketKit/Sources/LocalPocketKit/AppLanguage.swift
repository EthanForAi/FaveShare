import Foundation

/// The in-app language choice (Settings › Language).
///
/// Stored the way the system stores the per-app language: `AppleLanguages` in the app's own
/// defaults domain (iOS Settings › FaveShare › Language and macOS System Settings › General ›
/// Language & Region › Applications write the same key). Removing the key follows the system.
/// Bundles pick their localization at launch, so a change takes effect after a restart. Every
/// case except `system` must also be listed in the apps' `CFBundleLocalizations`.
public enum AppLanguage: String, CaseIterable, Identifiable, Sendable {
    case system
    case english = "en"
    case simplifiedChinese = "zh-Hans"
    case traditionalChinese = "zh-Hant"
    case japanese = "ja"
    case korean = "ko"
    case german = "de"
    case spanish = "es"
    case french = "fr"
    case italian = "it"
    case dutch = "nl"
    case polish = "pl"
    case portugueseBrazil = "pt-BR"
    case russian = "ru"
    case ukrainian = "uk"
    case turkish = "tr"
    case arabic = "ar"
    case hindi = "hi"
    case indonesian = "id"
    case malay = "ms"
    case thai = "th"
    case vietnamese = "vi"

    public var id: String { rawValue }

    static let key = "AppleLanguages"

    /// The language's own name ("English", "日本語", "العربية"); "Follow system" is localized.
    public var nativeName: String {
        switch self {
        case .system: return CoreText.l("Follow system")
        case .english: return "English"
        case .simplifiedChinese: return "简体中文"
        case .traditionalChinese: return "繁體中文"
        case .japanese: return "日本語"
        case .korean: return "한국어"
        case .german: return "Deutsch"
        case .spanish: return "Español"
        case .french: return "Français"
        case .italian: return "Italiano"
        case .dutch: return "Nederlands"
        case .polish: return "Polski"
        case .portugueseBrazil: return "Português (Brasil)"
        case .russian: return "Русский"
        case .ukrainian: return "Українська"
        case .turkish: return "Türkçe"
        case .arabic: return "العربية"
        case .hindi: return "हिन्दी"
        case .indonesian: return "Bahasa Indonesia"
        case .malay: return "Bahasa Melayu"
        case .thai: return "ไทย"
        case .vietnamese: return "Tiếng Việt"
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

    /// Maps a language identifier such as "zh-Hans-CN", "zh-TW", "pt-PT", "es-MX" or "en-GB" to
    /// a choice; a language FaveShare doesn't ship maps to `.system`.
    public static func match(_ identifier: String) -> AppLanguage {
        let id = identifier.lowercased().replacingOccurrences(of: "_", with: "-")
        let base = String(id.prefix { $0 != "-" })
        switch base {
        case "zh":
            if id.contains("hant") || id.hasPrefix("zh-tw") || id.hasPrefix("zh-hk") || id.hasPrefix("zh-mo") { return .traditionalChinese }
            return .simplifiedChinese
        case "pt": return .portugueseBrazil
        default:
            return allCases.first { $0 != .system && $0.rawValue.lowercased() == base } ?? .system
        }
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
