import AppKit
import Observation
import LocalPocketKit

/// Settings window and the Settings sidebar screen.
@MainActor
@Observable
final class SettingsModel {
    @ObservationIgnored let core: any LocalPocketCore
    @ObservationIgnored let toasts: ToastCenter
    /// Called after settings change (the monitor and status re-read them).
    @ObservationIgnored var onChange: (() -> Void)?
    /// Called when the hotkey changes; returns false if the system refused it.
    @ObservationIgnored var applyHotKey: ((HotKeyShortcut) -> Bool)?

    private(set) var settings = Settings()
    private(set) var storage: StorageReport?
    private(set) var loginItem: LoginItem.State = .off
    private(set) var hotKey = HotKeyShortcut.load()
    private(set) var hotKeyError: String?
    var isRecordingHotKey = false
    private(set) var cleaning = false

    static let retentionChoices = [1, 7, 30, 90, 0]
    static let cacheChoices = [200, 500, 1024, 2048]

    init(core: any LocalPocketCore, toasts: ToastCenter) {
        self.core = core
        self.toasts = toasts
    }

    func refresh() async {
        settings = await core.settings()
        storage = try? await core.storageReport()
        loginItem = AppRuntime.isTesting ? .off : LoginItem.state
    }

    /// Applies one change and saves it.
    func update(_ change: (inout Settings) -> Void) async {
        var s = settings
        change(&s)
        guard s != settings else { return }
        ActivityLog.ui("Changed settings: \(Settings.logDiff(settings, s))")
        settings = s
        do { try await core.updateSettings(s) } catch { toasts.show(error: error) }
        onChange?()
    }

    func setLoginItem(_ on: Bool) {
        ActivityLog.ui("Open at login \(on ? "on" : "off")")
        do {
            try LoginItem.set(on)
        } catch {
            toasts.show(String(localized: "macOS didn't allow that. Check Login Items in System Settings."), style: .warning)
        }
        loginItem = LoginItem.state
    }

    func setHotKey(_ s: HotKeyShortcut) {
        ActivityLog.ui("Changed Quick Panel shortcut")
        isRecordingHotKey = false
        if applyHotKey?(s) ?? true {
            hotKey = s
            hotKeyError = nil
            s.save()
        } else {
            hotKeyError = String(localized: "\(s.display) is used by another app. Try a different shortcut.")
            _ = applyHotKey?(hotKey)
        }
    }

    func resetHotKey() { setHotKey(.quickPanelDefault) }

    func addExcludedApp() async {
        ActivityLog.ui("Tapped Add excluded app")
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [.application]
        panel.directoryURL = URL(fileURLWithPath: "/Applications")
        panel.allowsMultipleSelection = true
        panel.prompt = String(localized: "Exclude")
        panel.message = String(localized: "Copies made in these apps are not added to History.")
        guard panel.runModal() == .OK else { return }
        let ids = panel.urls.compactMap { Bundle(url: $0)?.bundleIdentifier }
        await update { s in
            for id in ids where !s.excludedApps.contains(id) { s.excludedApps.append(id) }
        }
    }

    func removeExcludedApp(_ id: String) async {
        ActivityLog.ui("Removed an excluded app")
        await update { $0.excludedApps.removeAll { $0 == id } }
    }

    /// Display name and icon for an excluded bundle id.
    static func appInfo(_ bundleId: String) -> (name: String, icon: NSImage?) {
        guard let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleId) else { return (bundleId, nil) }
        let name = FileManager.default.displayName(atPath: url.path).replacingOccurrences(of: ".app", with: "")
        return (name, NSWorkspace.shared.icon(forFile: url.path))
    }

    func runCleanup() async {
        ActivityLog.ui("Tapped Clean up now")
        cleaning = true
        defer { cleaning = false }
        do {
            try await core.runMaintenance()
            storage = try? await core.storageReport()
            toasts.show(String(localized: "Cleaned up. Favorites were not touched."), style: .success)
        } catch { toasts.show(error: error) }
    }

    static func retentionLabel(_ days: Int) -> String {
        switch days {
        case 0: String(localized: "Forever")
        case 1: String(localized: "1 day")
        default: String(localized: "\(days) days")
        }
    }

    static func cacheLabel(_ mb: Int) -> String {
        Fmt.bytes(Int64(mb) * 1_048_576)
    }

    static func openPrivacySettings() {
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy") {
            NSWorkspace.shared.open(url)
        }
    }
}
