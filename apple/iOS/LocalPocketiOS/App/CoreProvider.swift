import Foundation
import LocalPocketKit

/// The one place that decides which core the app runs on.
/// At integration, replace the line below with `RustCore(...)`; nothing else changes.
enum CoreProvider {
    static func makeCore() -> any LocalPocketCore { MockCore(deviceName: "iPhone", kind: .iphone) }
}

/// Launch arguments used by UI tests, screenshots and demos (`-LPOnboarding YES`, …).
struct LaunchOptions {
    /// Show onboarding even though the core already has a group.
    var forceOnboarding = false
    /// Skip reading the clipboard on open (avoids the paste prompt in UI tests).
    var noClipboardCheck = false
    /// Link a simulated Mac at launch (demo builds; default on).
    var simulateMac = true
    /// Open on a given screen: favorites, history, devices, settings, add, detail:<id>, compose-note.
    var screen: String?
    /// Simulate being off Wi-Fi.
    var offWiFi = false

    /// Launch arguments land in the UserDefaults argument domain.
    static let current = LaunchOptions(defaults: .standard)

    init(defaults d: UserDefaults) {
        forceOnboarding = d.bool(forKey: "LPOnboarding")
        // Reading the pasteboard blocks on the system paste prompt; never do it under XCTest.
        noClipboardCheck = d.bool(forKey: "LPNoClipboardCheck") || ProcessInfo.processInfo.environment["XCTestConfigurationFilePath"] != nil
        if d.object(forKey: "LPSimulateMac") != nil { simulateMac = d.bool(forKey: "LPSimulateMac") }
        screen = d.string(forKey: "LPScreen")
        offWiFi = d.bool(forKey: "LPOffWiFi")
    }
}
