import AppKit
import LocalPocketKit
import LocalPocketRustCore
import LocalPocketCoreFFI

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
/// - Normal launch: `RustCore` in `~/Library/Application Support/LocalPocket` (the App Store
///   build's sandbox container maps this into `~/Library/Containers/com.localpocket.ios/…`, the App Store build sharing the iPhone app's ID),
///   secrets in the Keychain.
/// - `-LPMock YES`, unit tests: the in-memory `MockCore` (seeded sample library).
/// - `-LPDataDir <path>`: `RustCore` in that folder with secrets in a file inside it, so test runs
///   never touch the real library or the Keychain. Snapshot and self-test runs without
///   `-LPDataDir` get a fresh temporary folder.
enum CoreProvider {
    /// Starts the activity log before the core (start-up errors are logged too): `<data dir>/logs`,
    /// process "app", for both editions. `-LPMock` runs outside tests/snapshots log into a temporary
    /// folder so demo data never mixes with the real log.
    static func startActivityLog() {
        guard !ActivityLog.isActive else { return }
        let base = LaunchOptions.useMock && !LaunchOptions.isolatedDataDirectory
            ? FileManager.default.temporaryDirectory.appendingPathComponent("FaveShare-mock", isDirectory: true)
            : LaunchOptions.dataDirectory
        RustActivityLog.start(dir: base.appendingPathComponent("logs", isDirectory: true), process: "app", header: header())
        ActivityLog.info("start", "Core: \(LaunchOptions.useMock ? "mock" : "rust"), edition \(BuildFlavor.fullFileAccess ? "Direct" : "App Store")")
    }

    static func header() -> [String] {
        #if FULL_FILE_ACCESS
        let edition = "Direct download" + (ActivityLog.appleEdition() == "Debug" ? " (Debug)" : "")
        #else
        let edition = "Mac App Store, " + ActivityLog.appleEdition()
        #endif
        return ActivityLog.makeHeader(edition: edition, osName: "macOS", model: MacModel.marketingName ?? "Mac",
                                      deviceName: LaunchOptions.deviceName)
    }

    static func makeCore() -> any LocalPocketCore {
        startActivityLog()
        if LaunchOptions.useMock {
            let mock = MockCore(deviceName: LaunchOptions.deviceName, kind: .mac, hasGroup: !LaunchOptions.mockNoGroup)
            #if DEBUG
            // UI tests: how a nearby invitation this Mac sends ends.
            if let o = LaunchOptions.mockInviteOutcome { mock.demoInviteOutcome = o; mock.demoInviteDelay = .milliseconds(2500) }   // long enough to see the waiting sheet
            if LaunchOptions.mockTeam { mock.demoTeammates = true }
            // Screen snapshots show History's photos from the iPhone too (not downloaded / downloaded).
            if AppRuntime.snapshotDirectory != nil { mock.seedReceivedSamples() }
            if let o = LaunchOptions.mockJoinOutcome { mock.demoJoinOutcome = o; mock.demoJoinDelay = .milliseconds(2500) }
            // `-LPAnswerDelayMs <n>`: a slower simulated answer, for tests that must act before it arrives.
            if let ms = LaunchOptions.mockAnswerDelayMs {
                mock.demoInviteDelay = .milliseconds(ms)
                mock.demoJoinDelay = .milliseconds(ms)
            }
            #endif
            return mock
        }
        let dir = LaunchOptions.dataDirectory
        do {
            let secrets: any FfiSecretStore = LaunchOptions.isolatedDataDirectory
                ? FileSecretStore(directory: dir.appendingPathComponent("test-secrets", isDirectory: true))
                : KeychainSecretStore()
            // Nearby devices see the model ("MacBook Pro") before this Mac joins, not just "Mac".
            return try RustCore.make(dataDirectory: dir, deviceName: LaunchOptions.deviceName, kind: .mac,
                                     profile: .desktop, secrets: secrets, options: .init(modelName: MacModel.marketingName))
        } catch {
            ActivityLog.error("error", "Library could not be opened: \((error as? LocalizedError)?.errorDescription ?? error.localizedDescription)")
            let alert = NSAlert()
            alert.alertStyle = .critical
            alert.messageText = String(localized: "FaveShare can't open its library")
            alert.informativeText = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
            alert.addButton(withTitle: String(localized: "Quit"))
            alert.runModal()
            exit(1)
        }
    }

    /// The Mac's user-visible name ("Wen's MacBook Pro").
    static var thisMacName: String {
        Host.current().localizedName ?? String(localized: "Mac")
    }
}

/// Launch arguments (read from the `NSArgumentDomain`, e.g. `-LPDataDir /tmp/lp1`).
///
/// | Argument | Effect |
/// |---|---|
/// | `-LPMock YES` | Use `MockCore` (sample data, "Simulate iPhone" debug menu) |
/// | `-LPDataDir <path>` | Real core in this folder; secrets in a file there (no Keychain) |
/// | `-LPDeviceName <name>` | Device name instead of the computer name |
/// | `-LPSnapshotDir <path>` | Debug: render the screens to PNGs and quit |
/// | `-LPSelfTest <path>` | Debug: scripted end-to-end run on the real core, report + PNGs, quit |
/// | `-LPNotesProbe <file>` | Debug: import real Apple Notes into a temporary library, counts to JSON, quit |
enum LaunchOptions {
    private static var defaults: UserDefaults { .standard }

    static let useMock: Bool = AppRuntime.isTesting || defaults.bool(forKey: "LPMock")

    /// `-LPMockNoGroup YES` (Debug, with `-LPMock`): the demo Mac starts without a sync group.
    static let mockNoGroup: Bool = {
        #if DEBUG
        return defaults.bool(forKey: "LPMockNoGroup")
        #else
        return false
        #endif
    }()

    /// `-LPInviteOutcome joined|declined|busy|alreadyMember|noAnswer|failed` (Debug, with `-LPMock`).
    static let mockInviteOutcome: InviteOutcome? = defaults.string(forKey: "LPInviteOutcome").flatMap(InviteOutcome.init(rawValue:))

    /// `-LPJoinOutcome joined|declined|busy|…` (Debug, with `-LPMock`): how "Ask to join" ends.
    static let mockJoinOutcome: InviteOutcome? = defaults.string(forKey: "LPJoinOutcome").flatMap(InviteOutcome.init(rawValue:))

    /// `-LPMockTeam YES` (Debug, with `-LPMock`): Anna and her two devices are in the shared group.
    static let mockTeam: Bool = defaults.bool(forKey: "LPMockTeam")

    /// `-LPAnswerDelayMs <n>` (Debug, with `-LPMock`): simulated invitation / join answers arrive after n ms.
    static let mockAnswerDelayMs: Int? = {
        let n = defaults.integer(forKey: "LPAnswerDelayMs")
        return n > 0 ? n : nil
    }()

    /// `-LPIncomingJoin YES` (Debug, with `-LPMock`): someone asks to join right after launch.
    static let mockIncomingJoin: Bool = defaults.bool(forKey: "LPIncomingJoin")

    /// `-LPIncomingInvite mine|team` (Debug, with `-LPMock`): an invitation arrives right after launch.
    static let mockIncomingInvite: String? = defaults.string(forKey: "LPIncomingInvite")

    /// `-LPSubscription active|trial|inactive`: fixed subscription state for tests and screenshots;
    /// `store` checks StoreKit even on demo data.
    static let subscription: String? = defaults.string(forKey: "LPSubscription")

    static let deviceName: String = {
        if let n = defaults.string(forKey: "LPDeviceName")?.trimmingCharacters(in: .whitespaces), !n.isEmpty { return n }
        return CoreProvider.thisMacName
    }()

    /// The pasteboard the app watches and writes. Debug `-LPPrivatePasteboard YES` (implied by the
    /// cross-platform agent role `-LPSelfTestRole xp`) uses a private named pasteboard, so a test
    /// instance never reads or changes the user's clipboard.
    static let pasteboard: NSPasteboard = {
        #if DEBUG
        if defaults.bool(forKey: "LPPrivatePasteboard") || defaults.string(forKey: "LPSelfTestRole") == "xp" {
            return NSPasteboard(name: NSPasteboard.Name("com.localpocket.test.\(ProcessInfo.processInfo.processIdentifier)"))
        }
        #endif
        return .general
    }()

    /// `-LPDataDir`, or nil.
    static let explicitDataDirectory: URL? = defaults.string(forKey: "LPDataDir").map {
        URL(fileURLWithPath: ($0 as NSString).expandingTildeInPath, isDirectory: true)
    }

    /// True when the library is not the user's real one (no Keychain, no shared state).
    static var isolatedDataDirectory: Bool { dataDirectory != RustCore.defaultDataDirectory() }

    static let dataDirectory: URL = {
        if let d = explicitDataDirectory { return d }
        if AppRuntime.isTesting || AppRuntime.snapshotDirectory != nil || AppRuntime.selfTestDirectory != nil || AppRuntime.notesProbePath != nil || AppRuntime.remindersProbePath != nil || AppRuntime.notesStorageProbePath != nil {
            // Unit-test hosts and debug runs never touch the real library or the Keychain:
            // a test host on the real library once replaced the user's device key.
            return FileManager.default.temporaryDirectory.appendingPathComponent("LocalPocket-run-\(UUID().uuidString)", isDirectory: true)
        }
        return RustCore.defaultDataDirectory()
    }()
}

/// Process-level facts used to keep side effects out of unit tests and snapshot runs.
enum AppRuntime {
    /// True when the app is the host of an XCTest bundle.
    static let isTesting: Bool = ProcessInfo.processInfo.environment["XCTestConfigurationFilePath"] != nil
        || NSClassFromString("XCTestCase") != nil

    /// Debug snapshot mode: `-LPSnapshotDir <path>` renders the windows to PNGs and quits.
    static let snapshotDirectory: String? = UserDefaults.standard.string(forKey: "LPSnapshotDir")

    /// Debug self-test mode: `-LPSelfTest <path>` runs `SelfTestRunner` and quits.
    static let selfTestDirectory: String? = UserDefaults.standard.string(forKey: "LPSelfTest")

    /// Debug: `-LPNotesProbe <file.json>` runs `NotesProbeRunner` on a temporary library and quits.
    static let notesProbePath: String? = UserDefaults.standard.string(forKey: "LPNotesProbe")

    /// Debug: `-LPRemindersProbe <file.json>` runs `RemindersProbeRunner` on a temporary library and quits.
    static let remindersProbePath: String? = UserDefaults.standard.string(forKey: "LPRemindersProbe")

    /// Debug: `-LPNotesStorageProbe <file.json>` describes Apple Notes' storage layout and quits.
    static let notesStorageProbePath: String? = UserDefaults.standard.string(forKey: "LPNotesStorageProbe")
}

/// The core's secrets in files (one per key, mode 0600) — only for isolated test data folders,
/// so two test instances on one Mac never share or overwrite Keychain items.
final class FileSecretStore: FfiSecretStore, @unchecked Sendable {
    private let directory: URL
    private let lock = NSLock()

    init(directory: URL) { self.directory = directory }

    private func url(_ key: String) -> URL {
        let safe = key.map { $0.isLetter || $0.isNumber || $0 == "-" || $0 == "_" || $0 == "." ? String($0) : "_" }.joined()
        return directory.appendingPathComponent(safe)
    }

    func get(key: String) throws -> Data? {
        lock.lock(); defer { lock.unlock() }
        let u = url(key)
        guard FileManager.default.fileExists(atPath: u.path) else { return nil }
        do { return try Data(contentsOf: u) } catch { throw FfiError.Io(detail: "secret read failed") }
    }

    func set(key: String, value: Data) throws {
        lock.lock(); defer { lock.unlock() }
        do {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
            try value.write(to: url(key), options: .atomic)
            try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url(key).path)
        } catch { throw FfiError.Io(detail: "secret write failed") }
    }

    func delete(key: String) throws {
        lock.lock(); defer { lock.unlock() }
        try? FileManager.default.removeItem(at: url(key))
    }
}

/// The core's settings type (`Settings` alone clashes with SwiftUI's `Settings` scene).
typealias CoreSettings = LocalPocketKit.Settings
