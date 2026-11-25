import SwiftUI
import LocalPocketKit
import LocalPocketUI

/// The menu bar item's menu: status, pause/resume, quick panel, window, quit.
struct MenuBarContent: View {
    @Environment(AppEnvironment.self) private var env
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        Text(env.status.menuTitle)
        if env.status.status.pendingChanges > 0, env.status.peerReachable {
            Text("\(env.status.status.pendingChanges) changes sending")
        }
        Divider()
        Button(env.status.isPaused ? "Resume Sync" : "Pause Sync") {
            Task { await env.toggleSyncPaused() }
        }
        .disabled(!env.status.group.hasGroup)
        Button("Sync Now") { Task { await env.core.syncNow() } }
            .disabled(!env.status.group.hasGroup || env.status.isPaused)
        Divider()
        Button("Open Quick Panel  \(env.settings.hotKey.prototypeDisplay)") { env.quickPanel?.show() }
        Button("Open LocalPocket") {
            env.openWindowAction = openWindow
            env.openMainWindow()
        }
        Button("History") {
            env.openWindowAction = openWindow
            env.show(.history)
        }
        SettingsLink { Text("Settings…") }
        Divider()
        Button("Quit LocalPocket") { NSApp.terminate(nil) }
            .keyboardShortcut("q")
    }
}

/// Menu bar icon: the pocket mark, dimmed when sync is paused or away.
struct MenuBarLabel: View {
    let status: SyncStatusModel

    var body: some View {
        let quiet = status.isPaused || !status.group.hasGroup
        Image(nsImage: PocketIcon.template(paused: quiet))
            .accessibilityLabel(Text("LocalPocket, \(status.pill.text)"))
    }
}
