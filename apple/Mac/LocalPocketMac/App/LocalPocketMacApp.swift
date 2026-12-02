import SwiftUI
import LocalPocketKit
import LocalPocketUI
import LocalPocketRustCore

@main
struct LocalPocketMacApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var appDelegate
    @State private var env = AppEnvironment.shared

    var body: some Scene {
        Window("FaveShare", id: WindowID.main) {
            MainWindow()
                .modifier(PaywallPresenter())
                .environment(env)
                .frame(minWidth: 900, minHeight: 560)
        }
        .defaultSize(width: 1180, height: 740)
        .windowToolbarStyle(.unified(showsTitle: false))
        .commands { AppCommands(env: env) }

        Settings {
            SettingsView()
                .environment(env)
                .frame(width: 600, height: 680)
        }

        MenuBarExtra {
            MenuBarContent().environment(env)
        } label: {
            MenuBarLabel(status: env.status)
        }
        .menuBarExtraStyle(.menu)
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationDidFinishLaunching(_ notification: Notification) {
        MainActor.assumeIsolated {
            AppEnvironment.shared.start()
            #if DEBUG
            if let kind = LaunchOptions.mockIncomingInvite, let mock = AppEnvironment.shared.core as? MockCore {
                // UI tests: a nearby device invites this Mac once the window is up.
                Task { @MainActor in
                    try? await Task.sleep(for: .seconds(1))
                    mock.simulateIncomingInvite(from: "Wen's iPhone", person: "Wen", mine: kind == "mine")
                }
            }
            if LaunchOptions.mockIncomingJoin, let mock = AppEnvironment.shared.core as? MockCore {
                // UI tests: someone nearby asks to join this Mac's shared group.
                Task { @MainActor in
                    try? await Task.sleep(for: .seconds(1))
                    mock.simulateIncomingJoinRequest(from: "Anna", kind: .iphone)
                }
            }
            if let dir = AppRuntime.snapshotDirectory {
                SnapshotRunner.run(into: dir, env: AppEnvironment.shared)
            } else if let dir = AppRuntime.selfTestDirectory {
                SelfTestRunner.run(into: dir, env: AppEnvironment.shared)
            } else if let file = AppRuntime.notesProbePath {
                NotesProbeRunner.run(into: file, env: AppEnvironment.shared)
            } else if let file = AppRuntime.remindersProbePath {
                RemindersProbeRunner.run(into: file, env: AppEnvironment.shared)
            } else if let file = AppRuntime.notesStorageProbePath {
                NotesStorageProbe.run(into: file)
            }
            #endif
        }
    }

    /// Gives the core up to 2 s to close its sessions cleanly (peers see a goodbye, not a
    /// timeout). Runs off the main actor and blocks only the terminating main thread, so it can't
    /// deadlock with main-actor work (a `.terminateLater` reply from a main-actor task can).
    func applicationWillTerminate(_ notification: Notification) {
        guard !AppRuntime.isTesting else { return }
        let env = MainActor.assumeIsolated { AppEnvironment.shared }
        MainActor.assumeIsolated { env.stopDiscovery() }
        if let rust = env.core as? RustCore {
            let done = DispatchSemaphore(value: 0)
            Task.detached {
                await rust.shutdown()
                done.signal()
            }
            _ = done.wait(timeout: .now() + 2)
        }
        // Started only after the core closed its library and sessions, so the new instance never
        // opens the data folder while this one still has it.
        if Self.relaunchRequested { Self.launchNewInstance() }
    }

    /// Set by `relaunch()`; read on the way out.
    nonisolated(unsafe) private static var relaunchRequested = false

    /// Quits through the normal path (discovery stopped, core shut down cleanly) and starts a new
    /// instance of this same app bundle, e.g. after a language change.
    @MainActor static func relaunch() {
        relaunchRequested = true
        NSApp.terminate(nil)
    }

    private static func launchNewInstance() {
        let config = NSWorkspace.OpenConfiguration()
        config.createsNewApplicationInstance = true
        config.activates = true
        // Keep launch options such as -LPDataDir, but not a language override (the new choice
        // must win) nor one-shot debug runs.
        var args: [String] = []
        var it = CommandLine.arguments.dropFirst().makeIterator()
        while let a = it.next() {
            if ["-AppleLanguages", "-AppleLocale", "-LPSnapshotDir", "-LPSelfTest", "-LPNotesProbe", "-LPRemindersProbe", "-LPNotesStorageProbe"].contains(a) { _ = it.next(); continue }
            args.append(a)
        }
        config.arguments = args
        let done = DispatchSemaphore(value: 0)
        NSWorkspace.shared.openApplication(at: Bundle.main.bundleURL, configuration: config) { _, _ in done.signal() }
        _ = done.wait(timeout: .now() + 5)
    }

    /// Closing the window keeps FaveShare running in the menu bar (sync and History keep working).
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        if !flag { MainActor.assumeIsolated { AppEnvironment.shared.openMainWindow() } }
        return true
    }
}

/// Menu bar commands: New, Import, Go, and (debug builds) the iPhone simulator.
struct AppCommands: Commands {
    let env: AppEnvironment

    var body: some Commands {
        CommandGroup(replacing: .newItem) {
            Button("New Favorite…") { ActivityLog.ui("Tapped New Favorite…"); env.show(env.library.sidebar.showsFavorites ? env.library.sidebar : .all); env.library.showNewFavorite = true }
                .keyboardShortcut("n")
            Button("Save Files to Favorites…") { ActivityLog.ui("Tapped Save Files to Favorites…"); Task { await env.library.importWithPicker() } }
                .keyboardShortcut("o")
            Button("Save Clipboard to Favorites") { ActivityLog.ui("Tapped Save Clipboard to Favorites"); Task { await env.library.saveClipboard() } }
                .keyboardShortcut("s", modifiers: [.command, .shift])
            Button("Import from Apple Notes…") { ActivityLog.ui("Tapped Import from Apple Notes…"); env.show(.all); env.notesImport.begin() }
            Button("Import from Reminders…") { ActivityLog.ui("Tapped Import from Reminders…"); env.show(.all); env.remindersImport.begin() }
            Divider()
            Button("New Collection…") { ActivityLog.ui("Tapped New Collection…"); env.show(.all); env.library.beginCreateCollection() }
                .keyboardShortcut("n", modifiers: [.command, .shift])
        }
        CommandMenu("Go") {
            Button("All Favorites") { ActivityLog.ui("Tapped All Favorites"); env.show(.all) }.keyboardShortcut("1")
            Button("History") { ActivityLog.ui("Tapped History"); env.show(.history) }.keyboardShortcut("2")
            Button("Recently Deleted") { ActivityLog.ui("Tapped Recently Deleted"); env.show(.trash) }.keyboardShortcut("3")
            Button("Devices") { ActivityLog.ui("Tapped Devices"); env.show(.devices) }.keyboardShortcut("4")
            Divider()
            Button("Quick Panel") { ActivityLog.ui("Tapped Quick Panel"); env.quickPanel?.toggle() }
        }
        #if DEBUG
        CommandMenu("Debug") { DebugMenu(env: env) }
        #endif
    }
}

#if DEBUG
/// Debug tools. The simulated iPhone needs `MockCore` (`-LPMock YES`); with the real core the
/// menu offers pasteboard helpers for checking History by hand instead (two real instances are
/// tested with `-LPDataDir`, see docs/agents/mac-wiring.md).
struct DebugMenu: View {
    let env: AppEnvironment

    var body: some View {
        let sim = env.simulator
        if sim.isAvailable {
            Button(sim.isOn ? "Stop Simulating iPhone" : "Simulate iPhone") { sim.toggle() }
            Divider()
            Button("iPhone: Add a Note") { ActivityLog.ui("Tapped iPhone: Add a Note"); sim.phoneAddNote() }
                .disabled(!sim.isOn)
            Button(sim.phoneOnWiFi ? "iPhone: Leave Wi-Fi" : "iPhone: Rejoin Wi-Fi") { sim.phoneToggleWiFi() }
                .disabled(!sim.isOn)
        } else {
            Button("Copy a Test Text") { ActivityLog.ui("Tapped Copy a Test Text"); DebugPasteboard.putText("FaveShare test text \(Fmt.fileStamp(Date()))") }
            Button("Copy a Test File (as in Finder)") { ActivityLog.ui("Tapped Copy a Test File (as in Finder)"); DebugPasteboard.putTestFile() }
            Divider()
            Button("Reveal Data Folder") { ActivityLog.ui("Tapped Reveal Data Folder");
                NSWorkspace.shared.activateFileViewerSelecting([LaunchOptions.dataDirectory])
            }
        }
    }
}
#endif
