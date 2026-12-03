import SwiftUI
import LocalPocketKit
import LocalPocketUI
import LocalPocketInbox

/// Settings: language, clipboard on open, auto-download threshold, storage, Recently Deleted, developer tools.
struct SettingsView: View {
    @Environment(AppModel.self) private var model
    @State private var report: StorageReport?
    @State private var cleaning = false

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    ScreenHeader(title: "Settings")
                        .listRowBackground(Color.clear)
                        .listRowInsets(EdgeInsets(top: 0, leading: 0, bottom: 0, trailing: 0))
                }
                LanguageSection()
                SubscriptionSection()
                Section {
                    Toggle(isOn: Binding(get: { model.settings.checkClipboardOnOpen }, set: { v in model.updateSettings { $0.checkClipboardOnOpen = v } })) {
                        Label("Check clipboard when opening", systemImage: "doc.on.clipboard")
                    }
                    .tint(LP.primary)
                    .accessibilityIdentifier("settings.clipboard")
                    Picker(selection: Binding(get: { model.settings.historyRetentionDays }, set: { v in model.updateSettings { $0.historyRetentionDays = v } })) {
                        ForEach(HistoryRetention.choices(current: model.settings.historyRetentionDays), id: \.self) { d in
                            Text(HistoryRetention.label(d)).tag(d)
                        }
                    } label: {
                        Label("Keep History for", systemImage: "clock.arrow.circlepath")
                    }
                    .accessibilityIdentifier("settings.retention")
                } header: { Text("History") } footer: {
                    Text("FaveShare reads your latest copy once each time you open it, so iPhone may ask to allow paste. The Paste button in History never asks.")
                }

                Section {
                    Toggle(isOn: Binding(get: { model.settings.clipboardSync }, set: { v in model.updateSettings { $0.clipboardSync = v } })) {
                        Label("Share with my devices", systemImage: "laptopcomputer.and.iphone")
                    }
                    .tint(LP.primary)
                    .accessibilityIdentifier("settings.clipboardSync")
                    Toggle(isOn: Binding(get: { model.settings.sentToClipboard }, set: { v in model.updateSettings { $0.sentToClipboard = v } })) {
                        Label("Put items sent from your other devices on the clipboard", systemImage: "arrow.down.doc")
                    }
                    .tint(LP.primary)
                    .accessibilityIdentifier("settings.sentToClipboard")
                    Toggle(isOn: Binding(get: { model.settings.desktopClipToClipboard }, set: { v in model.updateSettings { $0.desktopClipToClipboard = v } })) {
                        Label("Put what I copy on my computer on this phone's clipboard", systemImage: "desktopcomputer.and.arrow.down")
                    }
                    .tint(LP.primary)
                    .disabled(!model.settings.clipboardSync)
                    .accessibilityIdentifier("settings.desktopClipToClipboard")
                    Picker(selection: Binding(get: { model.settings.clipFileMinutes }, set: { v in model.updateSettings { $0.clipFileMinutes = v } })) {
                        ForEach([10, 30, 60], id: \.self) { n in Text("\(n) minutes").tag(n) }
                    } label: {
                        Label("Keep downloaded files", systemImage: "timer")
                    }
                    .disabled(!model.settings.clipboardSync)
                } header: { Text("Clipboard") } footer: {
                    Text("What you copy shows up in History on your other devices, never on anyone else's. Images and files up to 200 MB download by themselves while FaveShare is open, and the downloaded copy is deleted after the time you pick.")
                }

                Section {
                    Picker(selection: Binding(get: { model.settings.phoneAutoDownloadMB }, set: { v in model.updateSettings { $0.phoneAutoDownloadMB = v } })) {
                        Text("Up to 5 MB").tag(5)
                        Text("Up to 20 MB").tag(20)
                        Text("Up to 100 MB").tag(100)
                        Text("Always").tag(-1)
                    } label: {
                        Label("Download automatically", systemImage: "arrow.down.circle")
                    }
                } header: { Text("Files on this iPhone") } footer: {
                    Text("Also applies to images and files you copy on your other devices. Bigger files arrive as a preview and download when you open them or turn on Keep offline. Downloads use Wi-Fi only.")
                }

                Section("Storage") {
                    if let r = report {
                        StorageRow(label: "Favorites on this iPhone", bytes: r.favoritesBytes)
                        StorageRow(label: "History cache", bytes: r.historyCacheBytes)
                        StorageRow(label: "Recently Deleted", bytes: r.trashBytes)
                        StorageRow(label: "Unfinished downloads", bytes: r.partialBytes)
                        StorageRow(label: "Database", bytes: r.databaseBytes)
                    } else {
                        ProgressView()
                    }
                    Button {
                        Task {
                            cleaning = true
                            do {
                                try await model.core.runMaintenance()
                                model.show(String(localized: "Cleaned up"), icon: "sparkles")
                            } catch { model.showError(error) }
                            report = try? await model.core.storageReport()
                            cleaning = false
                        }
                    } label: { Label(cleaning ? "Cleaning up…" : "Clean up now", systemImage: "sparkles") }
                    .disabled(cleaning)
                    NavigationLink { TrashView().logScreen("Recently Deleted") } label: { Label("Recently Deleted", systemImage: "trash") }
                }

                ActivityLogSection()

                Section {
                    LabeledContent("Version", value: Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "–")
                    Label {
                        Text("No account, no cloud. Your favorites travel only between your own devices, encrypted, on your Wi-Fi.")
                            .font(.footnote).foregroundStyle(LP.muted)
                    } icon: {
                        Image(systemName: "lock.shield").foregroundStyle(LP.primary)
                    }
                } header: { Text("About") } footer: {
                    TrustFootnote().padding(.top, 6)
                }

                #if LP_DEMO
                DeveloperSection()
                #endif
            }
            .scrollContentBackground(.hidden)
            .background(LP.bg)
            .navigationTitle("Settings")
            .keyboardDismissal()
            .toolbar(.hidden, for: .navigationBar)
            .task(id: model.libraryVersion) { report = try? await model.core.storageReport() }
            .onAppear { ActivityLog.screen("Settings") }
        }
    }
}

/// Settings › History › "Keep History for": the Mac's choices (1 / 7 / 30 / 90 days / Forever, 0 = forever).
/// The setting is per device: it decides how long this iPhone keeps its own History. Favorites never expire.
enum HistoryRetention {
    static let standard = [1, 7, 30, 90, 0]

    /// The standard choices, plus a stored value that isn't one of them (so the picker never shows blank).
    static func choices(current: Int) -> [Int] {
        standard.contains(current) ? standard : (standard.filter { $0 != 0 } + [current]).sorted() + [0]
    }

    static func label(_ days: Int) -> String {
        switch days {
        case 0: String(localized: "Forever")
        case 1: String(localized: "1 day")
        default: String(localized: "\(days) days")
        }
    }
}

/// Settings › Activity log: share the log file (share sheet) or clear it (docs/activity-log.md).
struct ActivityLogSection: View {
    @Environment(AppModel.self) private var model
    @State private var bytes: UInt64 = ActivityLog.totalBytes
    @State private var confirmClear = false
    /// My computers (Send activity log to …); empty hides the row.
    @State private var computers: [SendTarget] = []
    /// The computer the log is going to right now.
    @State private var sendingTo: String?

    var body: some View {
        Section {
            sendRow
            Button {
                ActivityLog.ui("Tapped Share activity log")
                do {
                    let url = try ActivityLog.exportToTemporaryFile(deviceName: CoreProvider.deviceName)
                    ShareService.present([url])
                } catch { model.showError(error) }
                bytes = ActivityLog.totalBytes
            } label: {
                LabeledContent {
                    Text(Fmt.bytes(Int64(bytes))).monospacedDigit()
                } label: {
                    Label("Share activity log", systemImage: "doc.text.magnifyingglass")
                }
            }
            .accessibilityIdentifier("settings.shareLog")
            Button(role: .destructive) {
                ActivityLog.ui("Tapped Clear activity log")
                confirmClear = true
            } label: {
                Label("Clear activity log", systemImage: "trash")
            }
            .accessibilityIdentifier("settings.clearLog")
        } header: { Text("Activity log") } footer: {
            Text("Records what you do in FaveShare and what it does, to help fix problems. Stays on this device until you share it. Never includes the content of your favorites.")
        }
        .onAppear { bytes = ActivityLog.totalBytes }
        .task(id: model.groupState?.members.count) { computers = await model.activityLogTargets() }
        .confirmationDialog(Text("Clear the activity log?"), isPresented: $confirmClear, titleVisibility: .visible) {
            Button("Clear activity log", role: .destructive) { ActivityLog.ui("Tapped Clear activity log");
                ActivityLog.clear()
                ActivityLog.ui("Cleared activity log")
                bytes = ActivityLog.totalBytes
            }
            Button("Cancel", role: .cancel) { ActivityLog.ui("Cancelled Clear activity log") }
        }
    }
}

extension ActivityLogSection {
    /// "Send activity log to <Mac>" (one computer) or a menu of my computers; while sending,
    /// "Sending to <Mac>…" with a spinner.
    @ViewBuilder private var sendRow: some View {
        if let name = sendingTo {
            Label {
                HStack {
                    Text(SendText.sending(to: name))
                    Spacer()
                    ProgressView()
                }
            } icon: { Image(systemName: "paperplane") }
            .foregroundStyle(LP.muted)
        } else if computers.count == 1, let target = computers.first {
            Button { send(to: target) } label: {
                Label("Send activity log to \(target.name)", systemImage: "paperplane")
            }
            .accessibilityIdentifier("settings.sendLog")
        } else if computers.count > 1 {
            Menu {
                ForEach(computers) { target in
                    Button { send(to: target) } label: { Text(verbatim: target.name) }
                }
            } label: {
                Label("Send activity log to…", systemImage: "paperplane")
            }
            .accessibilityIdentifier("settings.sendLog")
        }
    }

    private func send(to target: SendTarget) {
        sendingTo = target.name
        Task {
            await model.sendActivityLog(to: target)
            sendingTo = nil
            bytes = ActivityLog.totalBytes
        }
    }
}

/// Language: follow the iPhone, or pick one of the 21 shipped languages (each shown in its own name) for FaveShare only. Saved
/// as the app's `AppleLanguages` (the key iOS Settings › FaveShare › Language writes). iOS
/// apps can't relaunch themselves, so the change applies the next time FaveShare opens.
struct LanguageSection: View {
    @State private var choice = AppLanguage.current()

    var body: some View {
        Section {
            Picker(selection: $choice) {
                ForEach(AppLanguage.allCases) { lang in Text(verbatim: lang.nativeName).tag(lang) }
            } label: {
                Label("Language", systemImage: "globe")
            }
            .pickerStyle(.navigationLink)   // 22 choices: a pushed list, not a long menu
            .onChange(of: choice) { _, new in new.apply() }
            .accessibilityIdentifier("settings.language")
        } header: { Text("Language") } footer: {
            if choice != AppLanguage.atLaunch {
                Text("Close and reopen FaveShare to switch language").foregroundStyle(LP.tang)
            }
        }
    }
}

struct StorageRow: View {
    let label: LocalizedStringKey
    let bytes: Int64
    var body: some View {
        LabeledContent { Text(Fmt.bytes(bytes)).monospacedDigit() } label: { Text(label) }
    }
}

/// Recently Deleted (30 days, synced).
struct TrashView: View {
    @Environment(AppModel.self) private var model
    @State private var items: [TrashItem] = []
    @State private var purging: TrashItem?

    var body: some View {
        List {
            if items.isEmpty {
                Text("Nothing deleted in the last 30 days.").foregroundStyle(LP.muted)
            }
            ForEach(items) { t in
                HStack(spacing: 12) {
                    KindTile(t.kind, size: 36)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(t.title).font(.subheadline.weight(.semibold)).lineLimit(1)
                        Text("\(t.daysLeft) days left").font(.caption).foregroundStyle(LP.muted)
                    }
                    Spacer()
                    Button("Restore") { ActivityLog.ui("Tapped Restore");
                        Task {
                            try? await model.core.restore(ids: [t.id])
                            model.show(model.onMyDevices(String(localized: "Restored on all your devices"), alone: String(localized: "Restored")),
                                       icon: "arrow.uturn.backward")
                        }
                    }
                    .buttonStyle(PillButtonStyle())
                }
                .swipeActions {
                    Button(role: .destructive) { ActivityLog.ui("Tapped Delete now"); purging = t } label: { Label("Delete now", systemImage: "trash") }
                }
            }
        }
        .scrollContentBackground(.hidden)
        .background(LP.bg)
        .navigationTitle("Recently Deleted")
        .toolbar(.visible, for: .navigationBar)
        .task(id: model.libraryVersion) { items = (try? await model.core.trash()) ?? [] }
        .confirmationDialog(Text("Delete “\(purging?.title ?? "")” for good?"), isPresented: Binding(get: { purging != nil }, set: { if !$0 { purging = nil } }),
                            titleVisibility: .visible, presenting: purging) { t in
            Button("Delete on all devices", role: .destructive) { ActivityLog.ui("Tapped Delete on all devices"); Task { try? await model.core.purge(ids: [t.id]) } }
        } message: { _ in Text("This can't be undone.") }
    }
}

#if LP_DEMO
/// Debug-only tools to exercise sync UI with a simulated Mac.
struct DeveloperSection: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        Section {
            LabeledContent("Core", value: model.isMock ? "MockCore (in memory)" : "RustCore")
            if model.isMock {
                Toggle("Simulate a Mac", isOn: Binding(get: { model.demoMac != nil }, set: { model.enableDemoMac($0) }))
                    .accessibilityIdentifier("dev.simulateMac")
            } else {
                let loc = CoreProvider.dataLocation()
                LabeledContent("Library", value: loc.inAppGroup ? "App Group/LocalPocket" : loc.url.path)
                    .lineLimit(2).truncationMode(.middle)
                if let code = model.groupState?.shortCode { LabeledContent("This iPhone's code", value: code) }
            }
            if let mac = model.demoMac {
                Button("Add a note on the Mac") { ActivityLog.ui("Tapped Add a note on the Mac"); Task { await mac.addNote() } }
                    .accessibilityIdentifier("dev.macNote")
                Toggle("Mac on Wi-Fi", isOn: Binding(get: { mac.wifi }, set: { v in Task { await mac.setWiFi(v); await model.reloadGroup() } }))
                Button("Mac removes this iPhone", role: .destructive) { ActivityLog.ui("Tapped Mac removes this iPhone"); Task { await mac.removeIPhone(model.core.deviceId) } }
            }
            Toggle("This iPhone on Wi-Fi", isOn: Binding(get: { model.coordinator.networkOverride != false },
                                                         set: { model.coordinator.networkOverride = $0 ? nil : false }))
            Button("Show onboarding") { ActivityLog.ui("Tapped Show onboarding"); model.onboarding = .welcome }
            Button("Ingest Share inbox now") { ActivityLog.ui("Tapped Ingest Share inbox now"); Task { await model.ingestInbox() } }
            LabeledContent("App Group", value: AppGroup.isProvisioned ? "shared" : "local fallback")
            if let port = model.coordinator.advertised?.port { LabeledContent("Listening on port", value: String(port)) }
            LabeledContent("Bonjour", value: model.coordinator.advertised?.instanceName ?? "not advertising")
        } header: { Text("Developer") } footer: {
            Text("Debug builds only. The simulated Mac is a second in-memory core; launch with -LPMock YES to use it.")
        }
    }
}
#endif

extension AppModel {
    /// Link or unlink the simulated Mac (MockCore only).
    func enableDemoMac(_ on: Bool) {
        guard let phone = core as? MockCore else { return }
        if on, demoMac == nil {
            demoMac = DemoMac(phone: phone)
            show(String(localized: "Simulated MacBook linked"), icon: "laptopcomputer")
        } else if !on {
            demoMac = nil   // MockCore keeps a weak peer reference, so this unlinks
            show(String(localized: "Simulated Mac unlinked"), icon: "laptopcomputer.slash", tint: LP.muted)
        }
        Task { await reloadGroup(); libraryVersion += 1 }
    }
}
