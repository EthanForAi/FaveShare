import Foundation

/// User-visible wording produced by the cores (RustCore's adapter and MockCore).
///
/// Every string is looked up with `NSLocalizedString(key, bundle: .main, …)`, so it is translated
/// by the **app's** String Catalog (each app carries these keys with zh-Hans and zh-Hant). Without
/// a catalog (unit tests, `swift test`) the English key is returned unchanged, so the English
/// output is byte-identical to the literal wording.
public enum CoreText {
    /// The localized form of `key` from the app's catalog (English key when not found).
    public static func l(_ key: String, comment: String = "") -> String {
        NSLocalizedString(key, tableName: nil, bundle: .main, value: key, comment: comment)
    }

    /// `String(format:)` over the localized form of a format key such as "Text · %lld bytes".
    public static func f(_ key: String, _ args: CVarArg...) -> String {
        String(format: l(key), arguments: args)
    }

    // MARK: Where it lives

    /// Wording of one "Where it lives" line. `percent` is used by `.downloading`.
    public static func delivery(_ code: DeliveryCode, percent: Int? = nil) -> String {
        switch code {
        case .savedHere: return l("Saved here")
        case .upToDate: return l("Up to date")
        case .sending: return l("Sending…")
        case .waitingForWiFi: return l("Waiting for Wi-Fi")
        case .offline: return l("Offline · catches up when it is back")
        case .downloadsWhenOpened: return l("Downloads when opened")
        case .downloading:
            if let percent { return f("Downloading… %lld%%", Int64(percent)) }
            return l("Downloading…")
        case .differentVersion: return l("Has a different version")
        case .notPaired: return l("Not paired")
        case .paused: return l("Sync paused")
        case .updateRequired: return l("Needs a LocalPocket update")
        case .other: return ""
        }
    }

    // MARK: Devices

    /// Wording of a member line on the Devices screen.
    public static func member(_ code: MemberStatusCode, online: Bool, pendingChanges: Int = 0) -> String {
        switch code {
        case .thisDevice: return thisDevice
        case .upToDate: return online ? l("Nearby · up to date") : l("Up to date")
        case .sending: return pendingChanges > 0 ? f("Nearby · sending %lld changes", Int64(pendingChanges)) : l("Nearby · sending…")
        case .waitingForNetwork: return l("Off Wi-Fi · catches up when it is back")
        case .paused: return l("Sync paused")
        case .offline: return l("Not nearby · catches up when it is back")
        case .updateRequired: return l("Needs a LocalPocket update")
        case .receiving: return l("Receiving…")
        case .connected: return online ? l("Nearby") : l("Not nearby")
        }
    }

    public static var thisDevice: String { l("This device") }

    // MARK: Library

    /// Name of the place for favorites without a collection.
    public static var unsorted: String { l("Unsorted") }

    /// Type word at the start of a list subtitle ("Image · 3.1 MB").
    public static func kindWord(_ kind: FavoriteKind) -> String {
        switch kind {
        case .text: return l("Text")
        case .link: return l("Link")
        case .image: return l("Image")
        case .video: return l("Video")
        case .file: return l("File")
        case .code: return l("Code")
        }
    }

    // MARK: History "stored as"

    public static func storedTextCharacters(_ n: Int) -> String { f("Text · %lld characters", Int64(n)) }
    public static func storedTextBytes(_ n: Int64) -> String { f("Text · %lld bytes", n) }
    public static var storedReference: String { l("Reference only · 0 bytes copied") }
    public static var storedReferenceMissing: String { l("Reference — source missing") }
    public static var storedNameOnly: String { l("File name only · drag it in to save") }
    /// "Temporary copy · 1.2 MB · cleared after 7 days"; `size` is already formatted.
    public static func storedCachedCopy(_ size: String) -> String { f("Temporary copy · %@ · cleared after 7 days", size) }
    public static var storedExpired: String { l("Temporary copy expired") }
}
