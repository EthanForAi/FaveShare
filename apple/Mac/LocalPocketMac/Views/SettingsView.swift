import SwiftUI
import UniformTypeIdentifiers
import LocalPocketKit
import LocalPocketUI

/// Settings: History, shortcut, start at login, sync, storage report and cleanup.
///
/// Built from the app's own cards and controls (not a system `Form`), so it reads as the same
/// app as Devices next to it.
struct SettingsView: View {
    @Environment(AppEnvironment.self) private var env
    var embedded = false

    var body: some View {
        let m = env.settings
        VStack(alignment: .leading, spacing: 0) {
            if embedded { ScreenHeader(title: String(localized: "Settings"), count: nil) { EmptyView() } }
            ScrollView {
                VStack(alignment: .leading, spacing: 20) {
                    SubscriptionSection()
                    historyGroup
                    SettingsGroup("Quick panel") {
                        HotKeyRow()
                    }
                    SettingsGroup("Sync") {
                        SettingsRow(title: Text("Pause sync"), detail: Text("Changes wait on this Mac until you resume.")) {
                            SettingsToggle(Text("Pause sync"), isOn: Binding(get: { m.settings.syncPaused }, set: { v in Task { await m.update { $0.syncPaused = v }; await env.status.refresh() } }))
                        }
                        SettingsDivider()
                        SettingsRow(title: Text("Network")) { SettingsValue(Text("Wi-Fi or Ethernet only")) }
                    }
                    SettingsGroup("General") {
                        SettingsRow(title: Text("Open FaveShare at login"), detail: Text("Keeps History and sync running in the background.")) {
                            SettingsToggle(Text("Open FaveShare at login"), isOn: Binding(get: { m.loginItem == .on || m.loginItem == .needsApproval }, set: { m.setLoginItem($0) }))
                        }
                        if m.loginItem == .needsApproval {
                            SettingsDivider()
                            SettingsRow(title: Text("macOS needs your OK in Login Items."), titleColor: LP.tang) {
                                Button("Open Login Items") { ActivityLog.ui("Tapped Open Login Items"); LoginItem.openSystemSettings() }.buttonStyle(.ghostPill)
                            }
                        }
                        SettingsDivider()
                        LanguageRows()
                        SettingsDivider()
                        SettingsRow(title: Text("Version")) { SettingsValue(Text("\(appVersion) · \(BuildFlavor.displayName)")) }
                    }
                    StorageSection()
                    ActivityLogSection()
                    TrustFootnote().padding(.horizontal, 4)
                }
                .padding(.horizontal, 20)
                .padding(.top, embedded ? 4 : 20)
                .padding(.bottom, 20)
                .frame(maxWidth: 720, alignment: .leading)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .background(embedded ? LP.surface : LP.bg)
        .tint(LP.primary)
        .task { await m.refresh() }
        .onAppear { ActivityLog.screen("Settings") }
    }

    private var appVersion: String {
        Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.1"
    }

    @ViewBuilder private var historyGroup: some View {
        let m = env.settings
        SettingsGroup("Clipboard History") {
            SettingsRow(title: Text("Record clipboard History"), detail: Text("History is never shared with others in your group.")) {
                SettingsToggle(Text("Record clipboard History"), isOn: Binding(get: { m.settings.historyEnabled }, set: { v in Task { await m.update { $0.historyEnabled = v } } }))
            }
            SettingsDivider()
            SettingsRow(title: Text("Share the clipboard with my devices"),
                        detail: Text("What you copy shows up in History on your other devices. Images and files up to 200 MB download by themselves; click Download for bigger ones.")) {
                SettingsToggle(Text("Share the clipboard with my devices"), isOn: Binding(get: { m.settings.clipboardSync }, set: { v in Task { await m.update { $0.clipboardSync = v } } }))
            }
            .disabled(!m.settings.historyEnabled)
            SettingsDivider()
            SettingsRow(title: Text("Put items sent from your other devices on the clipboard")) {
                SettingsToggle(Text("Put items sent from your other devices on the clipboard"), isOn: Binding(get: { m.settings.sentToClipboard }, set: { v in Task { await m.update { $0.sentToClipboard = v } } }))
            }
            .disabled(!m.settings.historyEnabled)
            .accessibilityIdentifier("settings.sentToClipboard")
            SettingsDivider()
            SettingsRow(title: Text("Put what I copy on my phone on this Mac's clipboard"),
                        detail: Text("Text and links arrive when you open FaveShare on the phone.")) {
                SettingsToggle(Text("Put what I copy on my phone on this Mac's clipboard"), isOn: Binding(get: { m.settings.desktopClipToClipboard }, set: { v in Task { await m.update { $0.desktopClipToClipboard = v } } }))
            }
            .disabled(!m.settings.clipboardSync || !m.settings.historyEnabled)
            .accessibilityIdentifier("settings.phoneClipToClipboard")
            SettingsDivider()
            SettingsRow(title: Text("Keep downloaded clipboard files for")) {
                SettingsPicker(Text("Keep downloaded clipboard files for"), selection: Binding(get: { m.settings.clipFileMinutes }, set: { v in Task { await m.update { $0.clipFileMinutes = v } } })) {
                    ForEach([10, 30, 60], id: \.self) { n in Text("\(n) minutes").tag(n) }
                }
            }
            .disabled(!m.settings.clipboardSync || !m.settings.historyEnabled)
            SettingsDivider()
            SettingsRow(title: Text("Keep History for")) {
                SettingsPicker(Text("Keep History for"), selection: Binding(get: { m.settings.historyRetentionDays }, set: { v in Task { await m.update { $0.historyRetentionDays = v } } })) {
                    ForEach(SettingsModel.retentionChoices, id: \.self) { d in Text(SettingsModel.retentionLabel(d)).tag(d) }
                }
            }
            SettingsDivider()
            SettingsRow(title: Text("Temporary image cache")) {
                SettingsPicker(Text("Temporary image cache"), selection: Binding(get: { m.settings.historyCacheLimitMB }, set: { v in Task { await m.update { $0.historyCacheLimitMB = v } } })) {
                    ForEach(SettingsModel.cacheChoices, id: \.self) { mb in Text(SettingsModel.cacheLabel(mb)).tag(mb) }
                }
            }
            SettingsDivider()
            SettingsRow(title: Text("Skip passwords and private copies"),
                        detail: Text("Password managers mark what they copy as private, and FaveShare skips it. It can't catch everything, so pause History when you need to.")) {
                SettingsToggle(Text("Skip passwords and private copies"), isOn: Binding(get: { m.settings.skipConcealed }, set: { v in Task { await m.update { $0.skipConcealed = v } } }))
            }
            SettingsDivider()
            ExcludedAppsRow()
            SettingsDivider()
            SettingsRow(title: Text("Clipboard access"),
                        detail: Text("If macOS asks whether FaveShare may paste from other apps, choose Always Allow so History keeps up.")) {
                SettingsValue(Text(ClipboardMonitor.systemAccessDescription()))
                Button("Privacy Settings…") { ActivityLog.ui("Tapped Privacy Settings…"); SettingsModel.openPrivacySettings() }.buttonStyle(.ghostPill)
            }
        }
    }
}

// MARK: Building blocks

/// A titled card of settings rows.
struct SettingsGroup<Content: View>: View {
    let title: LocalizedStringKey
    var footer: LocalizedStringKey?
    @ViewBuilder var content: Content

    init(_ title: LocalizedStringKey, footer: LocalizedStringKey? = nil, @ViewBuilder content: () -> Content) {
        self.title = title
        self.footer = footer
        self.content = content()
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(title)
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(LP.muted)
                .padding(.horizontal, 4)
                .accessibilityAddTraits(.isHeader)
            VStack(alignment: .leading, spacing: 0) { content }
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(LP.surface, in: RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line, lineWidth: LP.hairline))
            if let footer {
                Text(footer)
                    .font(.system(size: 12))
                    .foregroundStyle(LP.muted)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, 4)
            }
        }
    }
}

/// One setting: what it is (and a line about it) on the left, its control on the right.
struct SettingsRow<Control: View>: View {
    let title: Text
    var detail: Text?
    var titleColor: Color = LP.ink
    @ViewBuilder var control: Control
    @Environment(\.isEnabled) private var isEnabled

    var body: some View {
        HStack(alignment: .center, spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                title.font(.system(size: 13)).foregroundStyle(titleColor)
                if let detail {
                    detail.font(.system(size: 12)).foregroundStyle(LP.muted).fixedSize(horizontal: false, vertical: true)
                }
            }
            .opacity(isEnabled ? 1 : 0.5)
            Spacer(minLength: 12)
            control
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .frame(minHeight: 42)
    }
}

/// Hairline between rows of a group.
struct SettingsDivider: View {
    var body: some View {
        Rectangle().fill(LP.line).frame(height: LP.hairline).padding(.leading, 14)
    }
}

/// Read-only value at the end of a row.
struct SettingsValue: View {
    let text: Text
    init(_ text: Text) { self.text = text }
    var body: some View { text.font(.system(size: 13)).foregroundStyle(LP.muted).lineLimit(1) }
}

/// Switch with a hidden label (the row's title says what it is; VoiceOver still reads it).
struct SettingsToggle: View {
    let label: Text
    @Binding var isOn: Bool
    init(_ label: Text, isOn: Binding<Bool>) { self.label = label; _isOn = isOn }
    var body: some View {
        Toggle(isOn: $isOn) { label }
            .labelsHidden()
            .toggleStyle(.switch)
            .controlSize(.small)
            .tint(LP.primary)
    }
}

/// Pop-up menu with a hidden label.
struct SettingsPicker<Value: Hashable, Options: View>: View {
    let label: Text
    @Binding var selection: Value
    @ViewBuilder var options: Options
    init(_ label: Text, selection: Binding<Value>, @ViewBuilder options: () -> Options) {
        self.label = label; _selection = selection; self.options = options()
    }
    var body: some View {
        Picker(selection: $selection) { options } label: { label }
            .labelsHidden()
            .pickerStyle(.menu)
            .fixedSize()
    }
}

// MARK: Rows

/// Language: follow macOS, or pick one of the 21 shipped languages (each shown in its own name) for FaveShare only. Saved as
/// the app's `AppleLanguages` (the same key System Settings' per-app language writes); macOS
/// loads it at launch, so the change needs a restart.
private struct LanguageRows: View {
    @State private var choice = AppLanguage.current()

    var body: some View {
        SettingsRow(title: Text("Language")) {
            SettingsPicker(Text("Language"), selection: $choice) {
                ForEach(AppLanguage.allCases) { lang in Text(verbatim: lang.nativeName).tag(lang) }
            }
            .onChange(of: choice) { _, new in new.apply() }
        }
        if choice != AppLanguage.atLaunch {
            SettingsDivider()
            SettingsRow(title: Text("Restart FaveShare to switch language"), titleColor: LP.tang) {
                Button("Restart now") { ActivityLog.ui("Tapped Restart now"); AppDelegate.relaunch() }.buttonStyle(.primaryPill)
            }
        }
    }
}

private struct ExcludedAppsRow: View {
    @Environment(AppEnvironment.self) private var env

    var body: some View {
        let m = env.settings
        SettingsRow(title: Text("Don't record copies from"), detail: Text("For example your password manager or banking app.")) {
            Button("Add App…") { ActivityLog.ui("Tapped Add App…"); Task { await m.addExcludedApp() } }.buttonStyle(.ghostPill)
        }
        ForEach(m.settings.excludedApps, id: \.self) { id in
            let info = SettingsModel.appInfo(id)
            HStack(spacing: 8) {
                if let icon = info.icon { Image(nsImage: icon).resizable().frame(width: 18, height: 18) }
                Text(info.name).font(.system(size: 13)).foregroundStyle(LP.ink)
                Spacer()
                Button { Task { await m.removeExcludedApp(id) } } label: { Image(systemName: "minus.circle.fill") }
                    .buttonStyle(.plain)
                    .foregroundStyle(LP.coral)
                    .accessibilityLabel(Text("Stop excluding \(info.name)"))
            }
            .padding(.leading, 26)
            .padding(.trailing, 14)
            .padding(.bottom, 9)
        }
    }
}

/// Records a new global shortcut for the quick panel.
private struct HotKeyRow: View {
    @Environment(AppEnvironment.self) private var env
    @State private var monitor: Any?

    var body: some View {
        let m = env.settings
        SettingsRow(title: Text("Shortcut"), detail: Text("Opens the quick panel from any app.")) {
            Button(m.isRecordingHotKey ? String(localized: "Type a shortcut…") : m.hotKey.display) {
                m.isRecordingHotKey ? stopRecording() : startRecording()
            }
            .buttonStyle(PillButtonStyle(kind: m.isRecordingHotKey ? .primary : .ghost))
            .monospaced()
            .accessibilityLabel(Text("Quick panel shortcut, \(m.hotKey.display). Press to change."))
            if m.hotKey != .quickPanelDefault {
                Button("Reset") { ActivityLog.ui("Tapped Reset"); m.resetHotKey() }.buttonStyle(.textPill)
            }
        }
        .onDisappear(perform: stopRecording)
        if let err = m.hotKeyError {
            Text(err).font(.system(size: 12)).foregroundStyle(LP.danger)
                .padding(.horizontal, 14).padding(.bottom, 10)
        }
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
        SettingsGroup("Storage on this Mac") {
            VStack(alignment: .leading, spacing: 12) {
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
                    ProgressView().controlSize(.small).frame(maxWidth: .infinity)
                }
            }
            .padding(14)
            SettingsDivider()
            SettingsRow(title: Text("Cleanup removes old History, expired cache and leftover temporary files. Favorites are never touched.")) {
                Button(m.cleaning ? String(localized: "Cleaning…") : String(localized: "Clean up now")) { Task { await m.runCleanup() } }
                    .buttonStyle(.ghostPill)
                    .disabled(m.cleaning)
            }
        }
    }
}

/// Settings › Activity log: export the log through a Save dialog, or clear it (docs/activity-log.md).
private struct ActivityLogSection: View {
    @Environment(AppEnvironment.self) private var env
    @State private var bytes: UInt64 = ActivityLog.totalBytes
    @State private var confirmClear = false
    @State private var hasReceived = false

    var body: some View {
        SettingsGroup("Activity log", footer: "Records what you do in FaveShare and what it does, to help fix problems. Stays on this device until you share it. Never includes the content of your favorites.") {
            SettingsRow(title: Text("Export activity log…"), detail: Text(Fmt.bytes(Int64(bytes)))) {
                Button(String(localized: "Export…")) { export() }
                    .buttonStyle(.ghostPill)
                    .accessibilityIdentifier("settings.exportLog")
            }
            SettingsDivider()
            SettingsRow(title: Text("Clear activity log")) {
                Button(String(localized: "Clear…")) {
                    ActivityLog.ui("Tapped Clear activity log")
                    confirmClear = true
                }
                .buttonStyle(.ghostPill)
                .accessibilityIdentifier("settings.clearLog")
            }
            if hasReceived {
                // Logs my other devices sent here (docs/activity-log.md "Logs sent to the Mac").
                SettingsDivider()
                SettingsRow(title: Text("Logs from my devices")) {
                    Button(String(localized: "Show in Finder")) {
                        ActivityLog.ui("Tapped Show logs from my devices")
                        NSWorkspace.shared.activateFileViewerSelecting([env.receivedLogs.root])
                    }
                    .buttonStyle(.ghostPill)
                    .accessibilityIdentifier("settings.receivedLogs")
                }
            }
        }
        .onAppear {
            bytes = ActivityLog.totalBytes
            hasReceived = env.receivedLogs.hasLogs
        }
        .confirmationDialog(Text("Clear the activity log?"), isPresented: $confirmClear) {
            Button(String(localized: "Clear activity log"), role: .destructive) {
                ActivityLog.clear()
                ActivityLog.ui("Cleared activity log")
                bytes = ActivityLog.totalBytes
            }
            Button(String(localized: "Cancel"), role: .cancel) { ActivityLog.ui("Cancelled Clear activity log") }
        }
    }

    private func export() {
        ActivityLog.ui("Tapped Export activity log")
        let panel = NSSavePanel()
        panel.nameFieldStringValue = ActivityLog.exportFileName(deviceName: env.devices.thisDeviceName)
        panel.allowedContentTypes = [.plainText]
        panel.canCreateDirectories = true
        guard panel.runModal() == .OK, let dest = panel.url else {
            ActivityLog.ui("Cancelled Export activity log")
            return
        }
        do {
            let tmp = try ActivityLog.exportToTemporaryFile(deviceName: env.devices.thisDeviceName)
            if FileManager.default.fileExists(atPath: dest.path) { try FileManager.default.removeItem(at: dest) }
            try FileManager.default.moveItem(at: tmp, to: dest)
            ActivityLog.info("ui", "Exported activity log (\(Fmt.bytes(Int64((try? dest.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? 0))))")
            env.toasts.show(String(localized: "Activity log saved"), style: .success)
        } catch {
            env.toasts.show(error: error)
        }
        bytes = ActivityLog.totalBytes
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
                Text(title).font(.system(size: 13)).foregroundStyle(LP.ink)
                Spacer()
                Text(Fmt.bytes(bytes)).font(.system(size: 13)).monospacedDigit().foregroundStyle(LP.muted)
            }
            GeometryReader { g in
                ZStack(alignment: .leading) {
                    Capsule().fill(LP.line)
                    Capsule().fill(tint).frame(width: max(bytes > 0 ? 6 : 0, g.size.width * min(1, Double(bytes) / Double(max(of, 1)))))
                }
            }
            .frame(height: 6)
            if let note { Text(note).font(.system(size: 11.5)).foregroundStyle(LP.muted) }
        }
        .accessibilityElement(children: .combine)
    }
}
