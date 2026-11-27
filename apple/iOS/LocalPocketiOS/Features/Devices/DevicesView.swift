import SwiftUI
import LocalPocketKit
import LocalPocketUI
import LocalPocketPlatform

/// Devices tab: network/group status, Sync now, members, add a device, password nudge.
struct DevicesView: View {
    /// "Name this iPhone" prompt.
    @State private var naming = false
    @State private var deviceName = ""
    @Environment(AppModel.self) private var model
    @State private var showAdd = false
    @State private var showChangePassword = false
    @State private var removing: DeviceInfo?
    @State private var syncing = false
    @State private var showAddress = false
    @State private var removingPerson: PersonGroup?
    @State private var leaving = false
    @State private var showAddMine = false
    @State private var leavingShared = false

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    ScreenHeader(title: "Devices")
                    if model.groupState?.hasGroup == true, model.groupState?.passwordChangeRecommended == true {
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
                    if let me = model.groupState?.members.first(where: \.isThisDevice), Self.isGenericName(me.name) {
                        NoteBanner(icon: "iphone", text: Text("Give this iPhone a name so your other devices can tell it apart."), tint: LP.primary) {
                            Button("Name it") { startNaming(me.name) }.buttonStyle(PillButtonStyle(prominent: true))
                        }
                    }
                    if model.coordinator.browserState == .permissionDenied {
                        NoteBanner(icon: "wifi.slash", text: Text("Local Network is off for FaveShare, so it can't see your Mac. Turn it on in Settings."), tint: LP.coral) {
                            Button("Settings") { openAppSettings() }.buttonStyle(PillButtonStyle())
                        }
                    }

                    if let g = model.groupState, g.hasGroup {
                        let others = g.people.filter { !$0.isMe }
                        sectionHeader("person.crop.circle.fill", tint: LP.primary, "My devices",
                                      "Yours. They get all your favorites, including Only me.")
                        ForEach(g.people.first(where: \.isMe)?.devices ?? []) { m in memberCard(m) }
                        Button { if model.requirePaid() { showAddMine = true } } label: { Label("Add my device", systemImage: "iphone.and.arrow.forward") }
                            .buttonStyle(PillButtonStyle())
                            .accessibilityIdentifier("devices.addMine")
                        sectionHeader("person.2.fill", tint: LP.mint, "Shared group",
                                      "Other people. They see only Team collections, never your Only me favorites.")
                        if others.isEmpty {
                            Text("No one else yet. Invite someone below under Invite to shared group.")
                                .font(.subheadline).foregroundStyle(LP.muted)
                        }
                        ForEach(others) { person in
                            personHeader(person)
                            ForEach(person.devices) { m in memberCard(m, shared: true) }
                        }
                        if g.inShared {
                            Button(role: .destructive) { leavingShared = true } label: {
                                Label("Leave shared group", systemImage: "rectangle.portrait.and.arrow.right")
                            }
                            .buttonStyle(PillButtonStyle())
                            .accessibilityIdentifier("devices.leaveShared")
                        }
                    }
                    if model.subscription.allowsPaidFeatures {
                        // Not in a group yet: both ways to start, like the home screen.
                        if model.groupState?.hasGroup != true { NearbySection(mine: true) }
                        NearbySection()
                    }
                    if model.groupState?.hasGroup == true { YourNameRow() }

                    #if LP_DEMO
                    if model.isMock && model.demoMac == nil { demoCard }
                    #endif

                    if model.groupState?.hasGroup == false {
                        // Not in a group: join one (scan or type a code) or create one.
                        Button { if model.requirePaid() { model.onboarding = .welcome } } label: { Label("Join or create a group", systemImage: "qrcode.viewfinder") }
                            .buttonStyle(BigButtonStyle())
                            .accessibilityIdentifier("devices.joinOrCreate")
                    } else {
                        Button { if model.requirePaid() { showAdd = true } } label: { Label("Add a device", systemImage: "plus.circle.fill") }
                            .buttonStyle(BigButtonStyle(kind: .ghost))
                            .accessibilityIdentifier("devices.add")
                    }
                    if model.groupState?.hasGroup == true {
                        Button("Not connecting? Enter the Mac's address") { if model.requirePaid() { showAddress = true } }
                            .font(.subheadline.weight(.semibold))
                            .frame(maxWidth: .infinity, minHeight: 44)
                            .accessibilityIdentifier("devices.address")
                    }

                    if model.groupState?.hasGroup == true {
                        Button(role: .destructive) { leaving = true } label: { Label("Stop syncing this iPhone", systemImage: "rectangle.portrait.and.arrow.right") }
                            .font(.subheadline.weight(.semibold))
                            .frame(maxWidth: .infinity, minHeight: 44)
                            .accessibilityIdentifier("devices.leave")
                    }

                    NoteBanner(icon: "arrow.down.circle", text: Text(thresholdNote), tint: LP.sky)
                    NoteBanner(icon: "wifi", text: Text("Sync runs only on your own network. This iPhone syncs on Wi-Fi, never on mobile data."), tint: LP.mint)
                    TrustFootnote()
                        .frame(maxWidth: .infinity)
                        .padding(.top, 4)
                }
                .padding(16)
            }
            .background(LP.bg)
            .navigationTitle("Devices")
            .keyboardDismissal()
            .toolbar(.hidden, for: .navigationBar)
            .refreshable { await model.syncNow() }
            .sheet(isPresented: $showAdd) { AddDeviceSheet() }
            .sheet(isPresented: $showAddMine) { AddMineSheet(showCode: { showAddMine = false; showAdd = true }) }
            .alert("Name this iPhone", isPresented: $naming) {
                TextField("Name", text: $deviceName)
                    .accessibilityIdentifier("devices.deviceName")
                Button("Cancel", role: .cancel) {}
                Button("Save") {
                    let name = deviceName
                    Task { await model.renameThisDevice(name) }
                }
            } message: {
                Text("Your other devices and your team see this name.")
            }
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
            .confirmationDialog(Text("Remove \(removingPerson?.name ?? String(localized: "this person")) and all their devices?"),
                                isPresented: Binding(get: { removingPerson != nil }, set: { if !$0 { removingPerson = nil } }),
                                titleVisibility: .visible, presenting: removingPerson) { p in
                Button("Remove", role: .destructive) {
                    Task {
                        do { try await model.core.removePerson(personId: p.id); await model.reloadGroup() } catch { model.showError(error) }
                    }
                }
            } message: { _ in
                Text("All of their devices stop syncing with the group. What they already have stays on their devices. Change the group password next so they cannot rejoin with it.")
            }
            .confirmationDialog(Text("Leave the shared group?"), isPresented: $leavingShared, titleVisibility: .visible) {
                Button("Leave shared group", role: .destructive) {
                    Task {
                        do {
                            try await model.core.leaveSharedGroup()
                            await model.reloadGroup()
                            model.show(String(localized: "You left the shared group. Your devices are still linked."), icon: "rectangle.portrait.and.arrow.right")
                        } catch { model.showError(error) }
                    }
                }
            } message: {
                Text("All your devices leave together and stay linked to each other. The others keep what they already have.")
            }
            .confirmationDialog(Text("Stop syncing this iPhone?"), isPresented: $leaving, titleVisibility: .visible) {
                Button("Stop syncing", role: .destructive) {
                    Task {
                        do {
                            try await model.core.leaveGroup()
                            await model.reloadGroup()
                            model.show(String(localized: "This iPhone stopped syncing. Its favorites stay here."), icon: "rectangle.portrait.and.arrow.right")
                        } catch { model.showError(error) }
                    }
                }
            } message: {
                Text("This iPhone stops syncing with your other devices, like your Mac, and with your team. Favorites already on it stay. To sync again, scan a code from your Mac or accept an invitation.")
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
                    Text(allowed ? "Connected on Wi-Fi" : "Not on Wi-Fi").font(.headline)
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
        return HStack {
            Label(title, systemImage: p.isMe ? "person.fill" : "person")
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(LP.ink)
                .accessibilityAddTraits(.isHeader)
            Spacer()
            if !p.isMe {
                Menu {
                    Button(role: .destructive) { removingPerson = p } label: {
                        Label("Remove \(title) and their devices", systemImage: "person.crop.circle.badge.minus")
                    }
                } label: {
                    Image(systemName: "ellipsis").font(.subheadline).foregroundStyle(LP.muted).frame(width: 44, height: 32)
                }
                .accessibilityLabel(Text("Options for \(title)"))
            }
        }
        .padding(.top, 4)
    }

    private func sectionHeader(_ symbol: String, tint: Color, _ title: LocalizedStringKey, _ subtitle: LocalizedStringKey) -> some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: symbol)
                .font(.subheadline.weight(.medium))
                .foregroundStyle(tint)
                .frame(width: 28, height: 28)
                .background(RoundedRectangle(cornerRadius: 7, style: .continuous).fill(tint.opacity(0.10)))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text(title).font(.headline)
                Text(subtitle).font(.footnote).foregroundStyle(LP.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(.top, 8)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }

    private func memberCard(_ m: DeviceInfo, shared: Bool = false) -> some View {
        let tint: Color = m.isThisDevice ? LP.primary : (m.online ? LP.ink : LP.muted)
        return HStack(spacing: 12) {
            DeviceTile(kind: m.kind, tint: tint)
            VStack(alignment: .leading, spacing: 2) {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text(m.name).font(.body.weight(.semibold)).lineLimit(2).fixedSize(horizontal: false, vertical: true)
                    Text(shared ? String(localized: "Team") : String(localized: "My device"))
                        .font(.caption2.weight(.semibold))
                        .padding(.horizontal, 6).padding(.vertical, 2)
                        .foregroundStyle(LP.muted)
                        .background(RoundedRectangle(cornerRadius: 4, style: .continuous).fill(LP.surface2))
                        .overlay(RoundedRectangle(cornerRadius: 4, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
                        .fixedSize()
                }
                HStack(spacing: 5) {
                    if !m.isThisDevice {
                        Circle().fill(m.online ? LP.mint : LP.muted.opacity(0.6)).frame(width: 6, height: 6)
                            .accessibilityHidden(true)
                    }
                    Text(m.isThisDevice ? thisDeviceLine(m) : Fmt.memberLine(m)).font(.subheadline).foregroundStyle(LP.muted)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if m.isThisDevice {
                Button { startNaming(m.name) } label: {
                    Image(systemName: "pencil").font(.headline).foregroundStyle(LP.muted).frame(width: 44, height: 44)
                }
                .accessibilityLabel(Text("Rename this iPhone"))
                .accessibilityIdentifier("devices.rename")
            } else {
                Menu {
                    Button(role: .destructive) { removing = m } label: { Label("Remove from group", systemImage: "person.crop.circle.badge.minus") }
                } label: {
                    Image(systemName: "ellipsis").font(.headline).foregroundStyle(LP.muted).frame(width: 44, height: 44)
                }
                .accessibilityLabel(Text("Options for \(m.name)"))
            }
        }
        .padding(.vertical, 12).padding(.leading, 12).padding(.trailing, 4)
        .background(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).fill(LP.surface))
        .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
        .accessibilityElement(children: .combine)
    }

    private func startNaming(_ current: String) {
        deviceName = Self.isGenericName(current) ? "" : current
        naming = true
    }

    /// The name iOS gives apps without the user-assigned-device-name entitlement.
    static func isGenericName(_ name: String) -> Bool { DeviceModel.isGeneric(name) }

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
                        .padding(.horizontal, 12)
                        .frame(minHeight: 44)
                        .background(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).fill(LP.surface2))
                        .overlay(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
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
    @State private var invite: Invite?

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Add a device").font(.lpDisplay(.title3, weight: .semibold))
            if model.groupState?.autoPassword == true {
                step(1, "Install FaveShare on your other device and open it on the same Wi-Fi.")
                step(2, "Show a code here and scan it there. It becomes one of your devices.")
                deviceCode
                NoteBanner(icon: "person.badge.plus", text: Text("To add someone else, close this and tap Invite next to their device under Invite to shared group."), tint: LP.sky)
            } else {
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
                    .background(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).fill(LP.surface2))
                    .overlay(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
                } else if loaded {
                    NoteBanner(icon: "key.slash", text: Text("The password isn't stored on this iPhone. Look it up on the device where you created the group."), tint: LP.tang)
                }
            }
            Text("The password is used only to join. It never leaves your devices.").font(.footnote).foregroundStyle(LP.muted)
            step(4, "Or skip the password: show a code here and scan it on the new device.")
            deviceCode
            }
            Spacer(minLength: 0)
            Button("Done") { dismiss() }.buttonStyle(BigButtonStyle())
        }
        .padding(22)
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        .onChange(of: model.groupState?.members.map(\.id) ?? []) { old, new in
            // A device joined while a code was showing: the code is used up.
            if invite != nil, !old.isEmpty, new.contains(where: { !old.contains($0) }) {
                withAnimation(LP.spring) { invite = nil }
            }
        }
        .presentationCornerRadius(28)
        .presentationBackground(LP.surface)
        .task {
            password = try? await model.core.revealPassword()
            loaded = true
        }
    }

    @ViewBuilder private var deviceCode: some View {
        HStack(spacing: 8) {
            Button { Task { await makeInvite(true) } } label: { Label("Add my device", systemImage: "iphone.and.arrow.forward") }
                .buttonStyle(PillButtonStyle(prominent: invite?.myDevice != false))
                .accessibilityIdentifier("devices.inviteMine")
            Button { Task { await makeInvite(false) } } label: { Label("Invite family", systemImage: "person.badge.plus") }
                .buttonStyle(PillButtonStyle(prominent: invite?.myDevice == false))
                .accessibilityIdentifier("devices.inviteFamily")
        }
        if let inv = invite {
            TimelineView(.periodic(from: .now, by: 1)) { ctx in
                if inv.expiresAt > ctx.date {
                    let left = Int(inv.expiresAt.timeIntervalSince(ctx.date))
                    VStack(spacing: 10) {
                        if let host = LANAddress.ipv4(), let url = inv.url(host: host),
                           let img = QRCode.image(for: url.absoluteString, size: 180) {
                            Image(uiImage: img).interpolation(.none).resizable().frame(width: 180, height: 180)
                                .padding(8).background(Color.white, in: RoundedRectangle(cornerRadius: 14))
                                .accessibilityLabel(Text("QR code"))
                        }
                        Text(inv.code).font(.title2.monospaced().weight(.semibold)).tracking(3)
                            .textSelection(.enabled)
                            .accessibilityLabel(Text("Device code \(inv.code)"))
                            .accessibilityIdentifier("devices.deviceCode")
                        Text("Valid for \(left / 60):\(String(format: "%02d", left % 60))").font(.footnote.monospacedDigit()).foregroundStyle(LP.muted)
                        Text(inv.myDevice
                             ? "Scan it with your new device, or pick this iPhone there and type the code. It gets all your favorites, including Only me ones."
                             : "Scan it with their iPhone, or they pick this iPhone and type the code. They join as a new person and see only Team collections.")
                            .font(.footnote).foregroundStyle(LP.muted).multilineTextAlignment(.center)
                        Text("Keep FaveShare open here until they have joined.").font(.footnote.weight(.semibold)).foregroundStyle(LP.tang)
                    }
                    .frame(maxWidth: .infinity)
                    .padding(14)
                    .background(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).fill(LP.surface2))
                    .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
                } else {
                    Text("The code expired. Show a new one when you're ready.").font(.footnote).foregroundStyle(LP.muted)
                }
            }
        }
    }

    private func makeInvite(_ mine: Bool) async {
        do { invite = try await model.core.newInvite(myDevice: mine) } catch { model.showError(error) }
    }

    private func step(_ n: Int, _ text: LocalizedStringKey) -> some View {
        HStack(alignment: .top, spacing: 12) {
            Text("\(n)").font(.subheadline.weight(.semibold).monospacedDigit()).foregroundStyle(LP.primary)
                .frame(width: 26, height: 26).background(Circle().fill(LP.primarySoft))
                .overlay(Circle().strokeBorder(LP.primary.opacity(0.3), lineWidth: 1))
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
            Text("New group password").font(.lpDisplay(.title3, weight: .semibold))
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
            .background(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).fill(LP.surface2))
            .overlay(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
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
