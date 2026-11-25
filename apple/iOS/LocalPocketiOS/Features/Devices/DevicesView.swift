import SwiftUI
import LocalPocketKit
import LocalPocketUI
import LocalPocketPlatform

/// Devices tab: network/group status, Sync now, members, add a device, password nudge.
struct DevicesView: View {
    @Environment(AppModel.self) private var model
    @State private var showAdd = false
    @State private var showChangePassword = false
    @State private var removing: DeviceInfo?
    @State private var syncing = false
    @State private var showAddress = false

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    ScreenHeader(title: "Devices")
                    if model.groupState?.passwordChangeRecommended == true {
                        NoteBanner(icon: "exclamationmark.shield.fill", text: Text("A device was removed. Change the password so it cannot rejoin."), tint: LP.tang) {
                            Button("Change it") { showChangePassword = true }.buttonStyle(PillButtonStyle(prominent: true))
                        }
                    }
                    statusCard
                    if model.coordinator.browserState == .permissionDenied {
                        NoteBanner(icon: "wifi.slash", text: Text("Local Network is off for LocalPocket, so it can't see your Mac. Turn it on in Settings."), tint: LP.coral) {
                            Button("Settings") { openAppSettings() }.buttonStyle(PillButtonStyle())
                        }
                    }

                    Text("In your sync group").font(.lpDisplay(.headline, weight: .bold)).padding(.top, 6)
                    ForEach(model.groupState?.members ?? []) { m in memberCard(m) }

                    #if LP_DEMO
                    if model.isMock && model.demoMac == nil { demoCard }
                    #endif

                    Button { showAdd = true } label: { Label("Add a device", systemImage: "plus.circle.fill") }
                        .buttonStyle(BigButtonStyle(kind: .ghost))
                        .accessibilityIdentifier("devices.add")
                    if model.groupState?.hasGroup == true {
                        Button("Not connecting? Enter the Mac's address") { showAddress = true }
                            .font(.subheadline.weight(.semibold))
                            .frame(maxWidth: .infinity, minHeight: 44)
                            .accessibilityIdentifier("devices.address")
                    }

                    NoteBanner(icon: "arrow.down.circle", text: Text(thresholdNote), tint: LP.sky)
                    NoteBanner(icon: "wifi", text: Text("Sync runs only on your own network. This iPhone syncs on Wi-Fi, never on mobile data."), tint: LP.mint)
                }
                .padding(16)
            }
            .background(LP.bg)
            .navigationTitle("Devices")
            .toolbar(.hidden, for: .navigationBar)
            .refreshable { await model.syncNow() }
            .sheet(isPresented: $showAdd) { AddDeviceSheet() }
            .sheet(isPresented: $showChangePassword) { ChangePasswordSheet() }
            .sheet(isPresented: $showAddress) {
                ManualAddressSheet { e in Task { await model.connect(to: e) } }
            }
            .confirmationDialog(Text("Remove \(removing?.name ?? "")?"), isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }),
                                titleVisibility: .visible, presenting: removing) { d in
                Button("Remove", role: .destructive) {
                    Task {
                        do { try await model.core.removeMember(deviceId: d.id) } catch { model.showError(error) }
                        model.show(String(localized: "\(d.name) removed from your sync group"), icon: "person.crop.circle.badge.minus", tint: LP.coral)
                    }
                }
            } message: { _ in
                Text("Sync stops right away. Favorites already on that device stay there and cannot be erased from here. Change the group password next so it cannot rejoin.")
            }
        }
    }

    private var thresholdNote: String {
        let mb = model.settings.phoneAutoDownloadMB
        if mb < 0 { return String(localized: "Every file downloads automatically on Wi-Fi.") }
        return String(localized: "Files over \(mb) MB download when you open them, so your phone stays light.")
    }

    private var statusCard: some View {
        let allowed = model.coordinator.networkAllowed
        let other = model.groupState?.members.first { !$0.isThisDevice }
        return Card(padding: 16) {
            HStack(spacing: 12) {
                Radar(icon: allowed ? "wifi" : "antenna.radiowaves.left.and.right.slash", tint: allowed ? LP.mint : LP.tang, animating: allowed && syncing)
                    .scaleEffect(0.75).frame(width: 48, height: 48)
                VStack(alignment: .leading, spacing: 2) {
                    Text(allowed ? "Connected on Wi-Fi" : "Not on Wi-Fi").font(.lpDisplay(.headline, weight: .bold))
                    Text(statusLine(allowed: allowed, other: other)).font(.subheadline).foregroundStyle(LP.muted)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            HStack(spacing: 8) {
                Button {
                    Task {
                        syncing = true
                        await model.syncNow()
                        try? await Task.sleep(for: .milliseconds(900))
                        syncing = false
                    }
                } label: {
                    Label(syncing ? "Syncing…" : "Sync now", systemImage: "arrow.triangle.2.circlepath")
                        .symbolEffect(.pulse, isActive: syncing)
                }
                .buttonStyle(PillButtonStyle(prominent: true))
                .disabled(!allowed)
                .accessibilityIdentifier("devices.syncNow")
                #if LP_DEMO
                Button {
                    model.coordinator.networkOverride = allowed ? false : nil
                    model.show(allowed ? String(localized: "On mobile data. Sync is waiting.") : String(localized: "Back on Wi-Fi"),
                               icon: allowed ? "antenna.radiowaves.left.and.right" : "wifi", tint: allowed ? LP.tang : LP.mint)
                } label: {
                    Label(allowed ? "Leave Wi-Fi (demo)" : "Reconnect Wi-Fi", systemImage: allowed ? "wifi.slash" : "wifi")
                }
                .buttonStyle(PillButtonStyle())
                .accessibilityIdentifier("devices.demoWifi")
                #endif
            }
        }
    }

    private func statusLine(allowed: Bool, other: DeviceInfo?) -> String {
        guard allowed else { return String(localized: "Sync is waiting for Wi-Fi. Everything you saved still works offline.") }
        guard let other else { return String(localized: "No other device yet. Add your Mac to start syncing.") }
        if other.online { return String(localized: "Your \(other.name) is nearby. Changes sync in a moment, encrypted.") }
        let pending = model.syncStatus.pendingChanges
        if pending > 0 { return String(localized: "\(other.name) is away. \(pending) changes wait until it's back.") }
        return String(localized: "\(other.name) is away. Open LocalPocket on it to catch up.")
    }

    private func memberCard(_ m: DeviceInfo) -> some View {
        let tint: Color = m.isThisDevice ? LP.primary : (m.online ? LP.mint : LP.muted)
        return HStack(spacing: 12) {
            DeviceTile(kind: m.kind, tint: tint)
            VStack(alignment: .leading, spacing: 2) {
                Text(m.name).font(.headline)
                Text(m.isThisDevice ? thisDeviceLine(m) : Fmt.memberLine(m)).font(.subheadline).foregroundStyle(LP.muted)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if !m.isThisDevice {
                Menu {
                    Button(role: .destructive) { removing = m } label: { Label("Remove from group", systemImage: "person.crop.circle.badge.minus") }
                } label: {
                    Image(systemName: "ellipsis").font(.headline).foregroundStyle(LP.muted).frame(width: 44, height: 44)
                }
                .accessibilityLabel(Text("Options for \(m.name)"))
            }
        }
        .padding(14)
        .background(RoundedRectangle(cornerRadius: 18, style: .continuous).fill(LP.surface))
        .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).strokeBorder(LP.line))
        .accessibilityElement(children: .combine)
    }

    private func thisDeviceLine(_ m: DeviceInfo) -> String {
        if let n = m.favoriteCount { return String(localized: "This iPhone · \(n) favorites") }
        return String(localized: "This iPhone")
    }

    #if LP_DEMO
    private var demoCard: some View {
        Card {
            Label("Demo mode", systemImage: "wand.and.stars").font(.headline).foregroundStyle(LP.grape)
            Text("No Mac is linked. Simulate one to try sync, downloads and conflicts on this iPhone.")
                .font(.subheadline).foregroundStyle(LP.muted)
            Button("Simulate a Mac") { model.enableDemoMac(true) }.buttonStyle(PillButtonStyle(prominent: true))
        }
    }
    #endif
}

/// "Add a device": steps and the group password (revealed on demand).
struct AddDeviceSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var password: String?
    @State private var revealed = false
    @State private var loaded = false

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Add a device").font(.lpDisplay(.title2, weight: .heavy))
            step(1, "Install LocalPocket on the other device.")
            step(2, "Open it on the same Wi-Fi and choose to join.")
            step(3, "Enter your group password there:")
            Group {
                if let password {
                    HStack {
                        Text(revealed ? password : String(repeating: "•", count: max(10, password.count)))
                            .font(.title3.monospaced().weight(.semibold))
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .accessibilityLabel(revealed ? Text(password) : Text("Password hidden"))
                            .accessibilityIdentifier("password.value")
                        Button(revealed ? "Hide" : "Show") { withAnimation(LP.spring) { revealed.toggle() } }
                            .buttonStyle(PillButtonStyle())
                            .accessibilityIdentifier("password.reveal")
                    }
                    .padding(14)
                    .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(LP.surface2))
                } else if loaded {
                    NoteBanner(icon: "key.slash", text: Text("The password isn't stored on this iPhone. Look it up on the device where you created the group."), tint: LP.tang)
                }
            }
            Text("The password is used only to join. It never leaves your devices.").font(.footnote).foregroundStyle(LP.muted)
            Spacer(minLength: 0)
            Button("Done") { dismiss() }.buttonStyle(BigButtonStyle())
        }
        .padding(22)
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        .presentationCornerRadius(28)
        .presentationBackground(LP.surface)
        .task {
            password = try? await model.core.revealPassword()
            loaded = true
        }
    }

    private func step(_ n: Int, _ text: LocalizedStringKey) -> some View {
        HStack(alignment: .top, spacing: 12) {
            Text("\(n)").font(.lpDisplay(.subheadline, weight: .heavy)).foregroundStyle(LP.onPrimary)
                .frame(width: 28, height: 28).background(Circle().fill(LP.primary))
                .accessibilityHidden(true)
            Text(text).font(.body).frame(maxWidth: .infinity, alignment: .leading).padding(.top, 3)
        }
    }
}

/// New group password with a strength meter.
struct ChangePasswordSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var password = ""
    @State private var error: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("New group password").font(.lpDisplay(.title2, weight: .heavy))
            Text("Your other devices learn it automatically. A removed device can't use the old one to rejoin.")
                .font(.subheadline).foregroundStyle(LP.muted)
            PasswordField(text: $password)
            StrengthMeter(password: password)
            if let error { Text(error).font(.subheadline.weight(.semibold)).foregroundStyle(LP.danger) }
            Spacer(minLength: 0)
            Button("Change password") {
                Task {
                    do {
                        try await model.core.changePassword(password)
                        dismiss()
                        model.show(String(localized: "Password changed on all your devices"), icon: "key.fill")
                    } catch { self.error = (error as? LocalizedError)?.errorDescription }
                }
            }
            .buttonStyle(BigButtonStyle())
            .disabled(PasswordStrength.evaluate(password) == .tooShort)
        }
        .padding(22)
        .presentationDetents([.medium, .large])
        .presentationCornerRadius(28)
        .presentationBackground(LP.surface)
    }
}

/// Text field with show/hide for passwords (autocorrect and capitalization off).
struct PasswordField: View {
    @Binding var text: String
    var label: LocalizedStringKey = "Group password"
    var onSubmit: () -> Void = {}
    @State private var visible = true

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(label).font(.subheadline.weight(.semibold))
            HStack {
                Group {
                    if visible { TextField("", text: $text) } else { SecureField("", text: $text) }
                }
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .textContentType(.password)
                .font(.body.monospaced())
                .submitLabel(.go)
                .onSubmit(onSubmit)
                .accessibilityLabel(Text(label))
                .accessibilityIdentifier("password.field")
                Button { visible.toggle() } label: {
                    Image(systemName: visible ? "eye.slash" : "eye").foregroundStyle(LP.muted).frame(width: 44, height: 44)
                }
                .accessibilityLabel(visible ? "Hide password" : "Show password")
            }
            .padding(.leading, 12)
            .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(LP.surface2))
            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(LP.line, lineWidth: 1.5))
        }
    }
}

struct StrengthMeter: View {
    let password: String
    var body: some View {
        let s = PasswordStrength.evaluate(password)
        VStack(alignment: .leading, spacing: 6) {
            ProgressBar(value: password.isEmpty ? 0 : s.fraction, tint: s.tint)
            Text(s.label).font(.footnote.weight(.semibold)).foregroundStyle(password.isEmpty ? LP.muted : s.tint)
        }
        .animation(LP.spring, value: s)
    }
}
