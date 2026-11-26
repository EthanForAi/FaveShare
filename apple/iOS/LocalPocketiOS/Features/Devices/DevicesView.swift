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
                    if !model.subscription.allowsPaidFeatures {
                        NoteBanner(icon: "pause.circle.fill", text: Text("Sync is paused. Subscribe to keep your Mac and iPhone in sync."), tint: LP.tang) {
                            Button("Subscribe") { model.showPaywall = true }.buttonStyle(PillButtonStyle(prominent: true))
                        }
                        .accessibilityIdentifier("devices.subscribe")
                    } else {
                        statusCard   // would read "Not on Wi-Fi" while sync is paused for the subscription
                    }
                    if model.coordinator.browserState == .permissionDenied {
                        NoteBanner(icon: "wifi.slash", text: Text("Local Network is off for FaveShare, so it can't see your Mac. Turn it on in Settings."), tint: LP.coral) {
                            Button("Settings") { openAppSettings() }.buttonStyle(PillButtonStyle())
                        }
                    }

                    Text("In your sync group").font(.lpDisplay(.headline, weight: .bold)).padding(.top, 6)
                    if let g = model.groupState, g.isTeam {
                        ForEach(g.people) { person in
                            personHeader(person)
                            ForEach(person.devices) { m in memberCard(m) }
                        }
                    } else {
                        ForEach(model.groupState?.members ?? []) { m in memberCard(m) }
                    }
                    if model.groupState?.hasGroup == true { YourNameRow() }

                    #if LP_DEMO
                    if model.isMock && model.demoMac == nil { demoCard }
                    #endif

                    Button { if model.requirePaid() { showAdd = true } } label: { Label("Add a device", systemImage: "plus.circle.fill") }
                        .buttonStyle(BigButtonStyle(kind: .ghost))
                        .accessibilityIdentifier("devices.add")
                    if model.groupState?.hasGroup == true {
                        Button("Not connecting? Enter the Mac's address") { if model.requirePaid() { showAddress = true } }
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
        return String(localized: "\(other.name) is away. Open FaveShare on it to catch up.")
    }

    private func personHeader(_ p: PersonGroup) -> some View {
        let title: String = p.isMe
            ? (p.name.map { String(localized: "You (\($0))") } ?? String(localized: "You"))
            : (p.name ?? String(localized: "Teammate"))
        return Label(title, systemImage: p.isMe ? "person.fill" : "person")
            .font(.subheadline.weight(.semibold))
            .foregroundStyle(p.isMe ? LP.primary : LP.ink)
            .padding(.top, 4)
            .accessibilityAddTraits(.isHeader)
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

/// The name teammates see for this person.
struct YourNameRow: View {
    @Environment(AppModel.self) private var model
    @State private var editing = false
    @State private var name = ""

    var body: some View {
        let current = model.groupState?.myPersonName
        Card(padding: 14) {
            Text("Your name in the team").font(.headline)
            Text("Teammates see it next to your devices and on favorites you add to Team collections.")
                .font(.footnote).foregroundStyle(LP.muted)
            if editing || current == nil {
                HStack {
                    TextField("Your name", text: $name)
                        .textFieldStyle(.roundedBorder)
                        .submitLabel(.done)
                        .onSubmit(save)
                        .accessibilityIdentifier("devices.personName")
                    Button("Save", action: save)
                        .buttonStyle(PillButtonStyle(prominent: true))
                        .disabled(name.trimmingCharacters(in: .whitespaces).isEmpty)
                }
            } else if let current {
                HStack {
                    Text(current).font(.body.weight(.semibold))
                    Spacer()
                    Button("Change") { name = current; editing = true }.buttonStyle(PillButtonStyle())
                }
            }
        }
    }

    private func save() {
        let n = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !n.isEmpty else { return }
        Task {
            do {
                try await model.core.setPersonName(n)
                editing = false
                await model.reloadGroup()
                model.show(String(localized: "Teammates now see you as \(n)"), icon: "person.fill")
            } catch { model.showError(error) }
        }
    }
}

/// "Add a device": steps, the group password (revealed on demand) and the "Add my device" code.
struct AddDeviceSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var password: String?
    @State private var revealed = false
    @State private var loaded = false
    @State private var code: String?
    @State private var codeUntil: Date?

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Add a device").font(.lpDisplay(.title2, weight: .heavy))
            step(1, "Install FaveShare on the other device.")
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
            step(4, "Your own device: choose **Another of my devices** and type this code. A teammate: they choose **I'm new to this team**.")
            deviceCode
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

    @ViewBuilder private var deviceCode: some View {
        if let code, let until = codeUntil {
            TimelineView(.periodic(from: .now, by: 1)) { ctx in
                if until > ctx.date {
                    let left = Int(until.timeIntervalSince(ctx.date))
                    HStack {
                        Text(code).font(.title3.monospaced().weight(.bold)).tracking(2)
                            .textSelection(.enabled)
                            .accessibilityLabel(Text("Device code \(code)"))
                            .accessibilityIdentifier("devices.deviceCode")
                        Spacer()
                        Text("Valid for \(left / 60):\(String(format: "%02d", left % 60))").font(.footnote.monospacedDigit()).foregroundStyle(LP.muted)
                    }
                    .padding(14)
                    .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(LP.mint.opacity(0.15)))
                } else {
                    Button("Show a new code") { Task { await makeCode() } }.buttonStyle(PillButtonStyle())
                }
            }
        } else {
            Button { Task { await makeCode() } } label: { Label("Add my device: show code", systemImage: "key.fill") }
                .buttonStyle(PillButtonStyle(prominent: true))
                .accessibilityIdentifier("devices.showDeviceCode")
        }
        Text("Only for your own devices: a device that joins with this code gets your Only me favorites too.")
            .font(.footnote).foregroundStyle(LP.muted)
    }

    private func makeCode() async {
        do {
            code = try await model.core.newDeviceCode()
            codeUntil = Date().addingTimeInterval(10 * 60)
        } catch { model.showError(error) }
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
