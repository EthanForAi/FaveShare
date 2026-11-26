import SwiftUI
import LocalPocketKit
import LocalPocketUI

/// Settings: History, shortcut, start at login, sync, storage report and cleanup.
struct SettingsView: View {
    @Environment(AppEnvironment.self) private var env
    var embedded = false

    var body: some View {
        let m = env.settings
        VStack(alignment: .leading, spacing: 0) {
            if embedded { ScreenHeader(title: String(localized: "Settings"), count: nil) { EmptyView() } }
            Form {
                LanguageSection()
                SubscriptionSection()
                historySection
                Section("Quick panel") {
                    HotKeyRow()
                }
                Section("General") {
                    Toggle(isOn: Binding(get: { m.loginItem == .on || m.loginItem == .needsApproval }, set: { m.setLoginItem($0) })) {
                        Text("Open FaveShare at login")
                        Text("Keeps History and sync running in the background.")
                    }
                    if m.loginItem == .needsApproval {
                        HStack {
                            Text("macOS needs your OK in Login Items.").foregroundStyle(LP.tang)
                            Spacer()
                            Button("Open Login Items") { LoginItem.openSystemSettings() }
                        }
                    }
                    LabeledContent("Version") { Text("\(appVersion) · \(BuildFlavor.displayName)") }
                }
                Section("Sync") {
                    Toggle(isOn: Binding(get: { m.settings.syncPaused }, set: { v in Task { await m.update { $0.syncPaused = v }; await env.status.refresh() } })) {
                        Text("Pause sync")
                        Text("Changes wait on this Mac until you resume.")
                    }
                    LabeledContent("Network") { Text("Wi-Fi or Ethernet only") }
                }
                StorageSection()
            }
            .formStyle(.grouped)
            .scrollContentBackground(.hidden)
        }
        .background(embedded ? LP.surface : LP.bg)
        .tint(LP.primary)
        .task { await m.refresh() }
    }

    private var appVersion: String {
        Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.1"
    }

    @ViewBuilder private var historySection: some View {
        let m = env.settings
        Section {
            Toggle(isOn: Binding(get: { m.settings.historyEnabled }, set: { v in Task { await m.update { $0.historyEnabled = v } } })) {
                Text("Record clipboard History")
                Text("History is never shared with others in your group.")
            }
            Toggle(isOn: Binding(get: { m.settings.clipboardSync }, set: { v in Task { await m.update { $0.clipboardSync = v } } })) {
                Text("Share the clipboard with my devices")
                Text("What you copy shows up in History on your other devices. Images and files download only when you click Download there.")
            }
            .disabled(!m.settings.historyEnabled)
            Picker("Keep downloaded clipboard files for", selection: Binding(get: { m.settings.clipFileMinutes }, set: { v in Task { await m.update { $0.clipFileMinutes = v } } })) {
                ForEach([10, 30, 60], id: \.self) { n in Text("\(n) minutes").tag(n) }
            }
            .disabled(!m.settings.clipboardSync || !m.settings.historyEnabled)
            Picker("Keep History for", selection: Binding(get: { m.settings.historyRetentionDays }, set: { v in Task { await m.update { $0.historyRetentionDays = v } } })) {
                ForEach(SettingsModel.retentionChoices, id: \.self) { d in Text(SettingsModel.retentionLabel(d)).tag(d) }
            }
            Picker("Temporary image cache", selection: Binding(get: { m.settings.historyCacheLimitMB }, set: { v in Task { await m.update { $0.historyCacheLimitMB = v } } })) {
                ForEach(SettingsModel.cacheChoices, id: \.self) { mb in Text(SettingsModel.cacheLabel(mb)).tag(mb) }
            }
            Toggle(isOn: Binding(get: { m.settings.skipConcealed }, set: { v in Task { await m.update { $0.skipConcealed = v } } })) {
                Text("Skip passwords and private copies")
                Text("Password managers mark what they copy as private, and FaveShare skips it. It can't catch everything, so pause History when you need to.")
            }
            ExcludedAppsRow()
            LabeledContent {
                HStack {
                    Text(ClipboardMonitor.systemAccessDescription()).foregroundStyle(LP.muted)
                    Button("Privacy Settings…") { SettingsModel.openPrivacySettings() }
                }
            } label: {
                Text("Clipboard access")
                Text("If macOS asks whether FaveShare may paste from other apps, choose Always Allow so History keeps up.")
            }
        } header: {
            Text("Clipboard History")
        }
    }
}

/// Language: follow macOS, or pick one of the 21 shipped languages (each shown in its own name) for FaveShare only. Saved as
/// the app's `AppleLanguages` (the same key System Settings' per-app language writes); macOS
/// loads it at launch, so the change needs a restart.
private struct LanguageSection: View {
    @State private var choice = AppLanguage.current()

    var body: some View {
        Section("Language") {
            Picker("Language", selection: $choice) {
                ForEach(AppLanguage.allCases) { lang in Text(verbatim: lang.nativeName).tag(lang) }
            }
            .onChange(of: choice) { _, new in new.apply() }
            if choice != AppLanguage.atLaunch {
                HStack {
                    Text("Restart FaveShare to switch language").foregroundStyle(LP.tang)
                    Spacer()
                    Button("Restart now") { AppDelegate.relaunch() }
                        .buttonStyle(.borderedProminent)
                }
            }
        }
    }
}

private struct ExcludedAppsRow: View {
    @Environment(AppEnvironment.self) private var env

    var body: some View {
        let m = env.settings
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Don't record copies from")
                    Text("For example your password manager or banking app.").font(.system(size: 11)).foregroundStyle(.secondary)
                }
                Spacer()
                Button("Add App…") { Task { await m.addExcludedApp() } }
            }
            ForEach(m.settings.excludedApps, id: \.self) { id in
                let info = SettingsModel.appInfo(id)
                HStack(spacing: 8) {
                    if let icon = info.icon { Image(nsImage: icon).resizable().frame(width: 18, height: 18) }
                    Text(info.name)
                    Spacer()
                    Button { Task { await m.removeExcludedApp(id) } } label: { Image(systemName: "minus.circle.fill") }
                        .buttonStyle(.plain)
                        .foregroundStyle(LP.coral)
                        .accessibilityLabel(Text("Stop excluding \(info.name)"))
                }
                .padding(.leading, 4)
            }
        }
    }
}

/// Records a new global shortcut for the quick panel.
private struct HotKeyRow: View {
    @Environment(AppEnvironment.self) private var env
    @State private var monitor: Any?

    var body: some View {
        let m = env.settings
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Shortcut")
                    Text("Opens the quick panel from any app.").font(.system(size: 11)).foregroundStyle(.secondary)
                }
                Spacer()
                Button(m.isRecordingHotKey ? String(localized: "Type a shortcut…") : m.hotKey.display) {
                    m.isRecordingHotKey ? stopRecording() : startRecording()
                }
                .font(.system(size: 13, weight: .medium, design: .monospaced))
                .accessibilityLabel(Text("Quick panel shortcut, \(m.hotKey.display). Press to change."))
                if m.hotKey != .quickPanelDefault {
                    Button("Reset") { m.resetHotKey() }
                }
            }
            if let err = m.hotKeyError { Text(err).font(.system(size: 12)).foregroundStyle(LP.danger) }
        }
        .onDisappear(perform: stopRecording)
    }

    private func startRecording() {
        let m = env.settings
        m.isRecordingHotKey = true
        monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { event in
            if event.keyCode == 53 { stopRecording(); return nil }   // Esc cancels
            if let s = HotKeyShortcut.from(event: event) {
                m.setHotKey(s)
                stopRecording()
                return nil
            }
            NSSound.beep()
            return nil
        }
    }

    private func stopRecording() {
        if let monitor { NSEvent.removeMonitor(monitor) }
        monitor = nil
        env.settings.isRecordingHotKey = false
    }
}

/// Storage report with bars, and "Clean up now".
private struct StorageSection: View {
    @Environment(AppEnvironment.self) private var env

    var body: some View {
        let m = env.settings
        Section {
            if let r = m.storage {
                let total = max(1, r.favoritesBytes + r.historyCacheBytes + r.trashBytes + r.partialBytes + r.databaseBytes)
                StorageBar(title: String(localized: "Favorites"), bytes: r.favoritesBytes, of: total, tint: LP.primary,
                           note: String(localized: "Kept until you delete them"))
                StorageBar(title: String(localized: "History cache"), bytes: r.historyCacheBytes, of: max(r.historyCacheLimitBytes, 1), tint: LP.sky,
                           note: String(localized: "\(Fmt.bytes(r.historyCacheBytes)) of \(Fmt.bytes(r.historyCacheLimitBytes)) · cleared after 7 days"))
                StorageBar(title: String(localized: "Recently deleted"), bytes: r.trashBytes, of: total, tint: LP.coral,
                           note: String(localized: "Freed after 30 days or when you empty it"))
                StorageBar(title: String(localized: "Transfers in progress"), bytes: r.partialBytes, of: total, tint: LP.tang, note: nil)
                StorageBar(title: String(localized: "Database"), bytes: r.databaseBytes, of: total, tint: LP.mint, note: nil)
            } else {
                ProgressView().frame(maxWidth: .infinity)
            }
            HStack {
                Text("Cleanup removes old History, expired cache and leftover temporary files. Favorites are never touched.")
                    .font(.system(size: 12)).foregroundStyle(.secondary)
                Spacer()
                Button(m.cleaning ? String(localized: "Cleaning…") : String(localized: "Clean up now")) { Task { await m.runCleanup() } }
                    .disabled(m.cleaning)
            }
        } header: {
            Text("Storage on this Mac")
        }
    }
}

private struct StorageBar: View {
    let title: String
    let bytes: Int64
    let of: Int64
    let tint: Color
    let note: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack {
                Text(title)
                Spacer()
                Text(Fmt.bytes(bytes)).monospacedDigit().foregroundStyle(.secondary)
            }
            GeometryReader { g in
                ZStack(alignment: .leading) {
                    Capsule().fill(LP.line)
                    Capsule().fill(tint).frame(width: max(bytes > 0 ? 6 : 0, g.size.width * min(1, Double(bytes) / Double(max(of, 1)))))
                }
            }
            .frame(height: 8)
            if let note { Text(note).font(.system(size: 11)).foregroundStyle(.secondary) }
        }
        .padding(.vertical, 2)
        .accessibilityElement(children: .combine)
    }
}
