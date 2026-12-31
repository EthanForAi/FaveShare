import Foundation
import UIKit
import LocalPocketKit
import LocalPocketRustCore
import LocalPocketInbox

/// The one place that decides which core the app runs on.
///
/// - Normal runs: `RustCore` (the Rust core through UniFFI), phone profile, Keychain secrets, data in
///   `<App Group>/LocalPocket` next to the Share Extension's `inbox/`.
/// - `MockCore` (in-memory, seeded) under unit tests and with `-LPMock YES` (UI tests, screenshots,
///   the "Simulate a Mac" developer tools).
enum CoreProvider {
    /// Where the library lives and why (shown in Settings > Developer).
    struct Location: Equatable {
        var url: URL
        /// True when it is inside the shared App Group container.
        var inAppGroup: Bool
    }

    /// Starts the activity log (before the core, so start-up errors are logged): `<App Group>/logs`,
    /// process "app". Mock and unit-test runs log into a temporary folder.
    static func startActivityLog(launch: LaunchOptions = .current) {
        guard !ActivityLog.isActive else { return }
        let dir: URL
        if launch.useMock || launch.freshData || !AppGroup.isProvisioned {
            dir = launch.useMock || launch.freshData
                ? FileManager.default.temporaryDirectory.appendingPathComponent("FaveShare-logs", isDirectory: true)
                : URL.applicationSupportDirectory.appendingPathComponent("logs", isDirectory: true)
        } else {
            dir = AppGroup.shared().root.appendingPathComponent("logs", isDirectory: true)
        }
        RustActivityLog.start(dir: dir, process: "app", header: header())
        ActivityLog.info("start", "Core: \(launch.useMock ? "mock" : "rust")\(AppGroup.isProvisioned ? "" : ", no App Group")")
        // Development builds: a copy a Mac can read without exporting (scripts/device-logs.sh).
        DeviceLogMirror.shared.start(source: dir)
    }

    static func header() -> [String] {
        var edition = ActivityLog.appleEdition()
        #if LP_UNLOCKED
        edition += " (personal install)"
        #endif
        return ActivityLog.makeHeader(edition: edition, osName: UIDevice.current.systemName,
                                      model: DeviceModel.marketingName ?? UIDevice.current.model, deviceName: deviceName)
    }

    static func makeCore(launch: LaunchOptions = .current) throws -> any LocalPocketCore {
        startActivityLog(launch: launch)
        if launch.useMock {
            let mock = MockCore(deviceName: "iPhone", kind: .iphone)
            if let o = launch.joinOutcome { mock.demoJoinOutcome = o }
            if launch.mockTeam { mock.demoTeammates = true }
            if launch.mockNoNearby { mock.demoNearby = [] }
            if launch.mockHistory { mock.seedReceivedSamples() }
            return mock
        }
        let location = dataLocation(launch: launch)
        #if LP_DEMO
        if launch.freshData {
            // UI tests of the real core: an empty library and in-memory secrets for this launch only.
            try? FileManager.default.removeItem(at: location.url)
            return try RustCore.make(dataDirectory: location.url, deviceName: deviceName, kind: .iphone, profile: .phone,
                                     secrets: InMemorySecretStore(), options: .init(modelName: DeviceModel.marketingName))
        }
        #endif
        // Nearby devices see the model ("iPhone 17") before this iPhone joins, not just "iPhone".
        return try RustCore.make(dataDirectory: location.url, deviceName: deviceName, kind: .iphone, profile: .phone,
                                 options: .init(modelName: DeviceModel.marketingName))
    }

    /// `<App Group>/LocalPocket`. Without a provisioned App Group (an unsigned build where the
    /// entitlement is not honoured) it falls back to `Application Support/LocalPocket`; the Share
    /// Extension then cannot hand items over (its inbox is in a different container).
    static func dataLocation(launch: LaunchOptions = .current, fileManager: FileManager = .default) -> Location {
        #if LP_DEMO
        if launch.freshData {
            return Location(url: fileManager.temporaryDirectory.appendingPathComponent("LocalPocket-fresh", isDirectory: true), inAppGroup: false)
        }
        #endif
        if AppGroup.isProvisioned {
            return Location(url: AppGroup.shared(fileManager: fileManager).root.appendingPathComponent("LocalPocket", isDirectory: true), inAppGroup: true)
        }
        return Location(url: RustCore.defaultDataDirectory(), inAppGroup: false)
    }

    /// The name other devices see. Since iOS 16 this is the generic model name ("iPhone") unless the
    /// app has the user-assigned-device-name entitlement.
    static var deviceName: String {
        let name = UIDevice.current.name.trimmingCharacters(in: .whitespacesAndNewlines)
        if !DeviceModel.isGeneric(name) { return name }
        return DeviceModel.marketingName ?? "iPhone"
    }
}

/// Launch arguments used by UI tests, screenshots and demos (`-LPMock YES`, `-LPOnboarding YES`, …).
struct LaunchOptions {
    /// Run on the in-memory `MockCore` instead of the real core (`-LPMock YES`; always under unit tests).
    var useMock = false
    /// Debug builds: start the real core on an empty temporary library with in-memory secrets (`-LPFreshData YES`).
    var freshData = false
    /// Show onboarding even though the core already has a group.
    var forceOnboarding = false
    /// Skip reading the clipboard on open (avoids the paste prompt in UI tests).
    var noClipboardCheck = false
    /// Link a simulated Mac at launch (demo builds with MockCore only; default on).
    var simulateMac = true
    /// Open on a given screen: favorites, history, devices, settings, add, detail:<id>, compose-note.
    var screen: String?
    /// Simulate being off Wi-Fi.
    var offWiFi = false
    /// Fixed subscription state for tests and screenshots: active, trial or inactive; `store`
    /// checks StoreKit even on demo data.
    /// Without it, mock/demo runs are unlocked and real runs ask StoreKit.
    var subscription: String?
    /// MockCore: how "Ask to join" ends (`-LPJoinOutcome joined|declined|busy|…`).
    var joinOutcome: InviteOutcome?
    /// MockCore: Anna and her two devices are in the shared group (`-LPMockTeam YES`).
    var mockTeam = false
    /// MockCore: no device nearby (`-LPMockNoNearby YES`).
    var mockNoNearby = false
    /// MockCore: History also has two photos from "iPhone 17", one not downloaded (`-LPMockHistory YES`).
    var mockHistory = false
    /// How long a toast stays, for UI tests on slow machines (`-LPToastSeconds 20`); nil = as designed.
    var toastSeconds: Double?

    /// Launch arguments land in the UserDefaults argument domain.
    static let current = LaunchOptions(defaults: .standard)

    static var isUnitTesting: Bool { ProcessInfo.processInfo.environment["XCTestConfigurationFilePath"] != nil }

    init(defaults d: UserDefaults) {
        useMock = d.bool(forKey: "LPMock") || Self.isUnitTesting
        freshData = d.bool(forKey: "LPFreshData")
        forceOnboarding = d.bool(forKey: "LPOnboarding")
        // Reading the pasteboard blocks on the system paste prompt; never do it under XCTest.
        noClipboardCheck = d.bool(forKey: "LPNoClipboardCheck") || Self.isUnitTesting
        if d.object(forKey: "LPSimulateMac") != nil { simulateMac = d.bool(forKey: "LPSimulateMac") }
        screen = d.string(forKey: "LPScreen")
        offWiFi = d.bool(forKey: "LPOffWiFi")
        subscription = d.string(forKey: "LPSubscription")
        joinOutcome = d.string(forKey: "LPJoinOutcome").flatMap(InviteOutcome.init(rawValue:))
        mockTeam = d.bool(forKey: "LPMockTeam")
        mockNoNearby = d.bool(forKey: "LPMockNoNearby")
        mockHistory = d.bool(forKey: "LPMockHistory")
        toastSeconds = d.object(forKey: "LPToastSeconds") == nil ? nil : d.double(forKey: "LPToastSeconds")
    }
}
