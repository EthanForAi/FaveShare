import Foundation
import LocalPocketKit

/// Which of the two Mac builds this is (architecture §9.3).
enum BuildFlavor {
    #if FULL_FILE_ACCESS
    /// Direct download: no sandbox, History keeps real file references (bookmarks).
    static let fullFileAccess = true
    static let displayName = String(localized: "Direct download")
    #else
    /// Mac App Store: sandboxed, History keeps only the names of files copied in Finder (TC44).
    static let fullFileAccess = false
    static let displayName = String(localized: "Mac App Store")
    #endif
}

/// Creates the core the app talks to.
///
/// Swapping in the Rust core at integration is the one-line change in `makeCore()`.
enum CoreProvider {
    static func makeCore() -> any LocalPocketCore {
        // INTEGRATION: return RustCore(dataDirectory: AppPaths.dataDirectory, deviceName: thisMacName, kind: .mac)
        MockCore(deviceName: thisMacName, kind: .mac)
    }

    /// The Mac's user-visible name ("Wen's MacBook Pro").
    static var thisMacName: String {
        Host.current().localizedName ?? String(localized: "Mac")
    }
}

/// Process-level facts used to keep side effects out of unit tests and snapshot runs.
enum AppRuntime {
    /// True when the app is the host of an XCTest bundle.
    static let isTesting: Bool = ProcessInfo.processInfo.environment["XCTestConfigurationFilePath"] != nil
        || NSClassFromString("XCTestCase") != nil

    /// Debug snapshot mode: `-LPSnapshotDir <path>` renders the windows to PNGs and quits.
    static let snapshotDirectory: String? = UserDefaults.standard.string(forKey: "LPSnapshotDir")
}

/// The core's settings type (`Settings` alone clashes with SwiftUI's `Settings` scene).
typealias CoreSettings = LocalPocketKit.Settings
