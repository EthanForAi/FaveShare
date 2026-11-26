import SwiftUI
import LocalPocketKit
import LocalPocketUI

/// Devices: create the group, members with status, remove, password, add a device.
struct DevicesScreen: View {
    @Environment(AppEnvironment.self) private var env

    var body: some View {
        @Bindable var dev = env.devices
        VStack(alignment: .leading, spacing: 0) {
            ScreenHeader(title: String(localized: "Devices"), count: nil) {
                if dev.group.hasGroup {
                    Button { Task { await env.core.syncNow() } } label: { Label("Sync now", systemImage: "arrow.triangle.2.circlepath") }
                        .buttonStyle(.ghostPill)
                        .disabled(env.status.isPaused)
                }
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    banners
                    if dev.group.removedFromGroup && !dev.startingNewGroup {
                        RemovedCard()
                    } else if !dev.group.hasGroup || dev.startingNewGroup {
                        CreateGroupCard()
                        JoinGroupCard()
                    } else {
                        if dev.group.isTeam {
                            ForEach(dev.group.people) { person in
                                PersonHeader(person: person)
                                ForEach(person.devices) { m in MemberCard(member: m) }
                            }
                        } else {
                            ForEach(dev.group.members) { m in MemberCard(member: m) }
                        }
                        YourNameCard()
                        PasswordCard()
                        AddDeviceCard()
                    }
                    NoteBanner(symbol: "wifi", tint: LP.sky,
                               text: Text("Sync runs only on your own network, encrypted device to device. Your iPhone syncs on Wi-Fi, never on mobile data."))
                }
                .padding(.horizontal, 18)
                .padding(.bottom, 18)
                .frame(maxWidth: 720, alignment: .leading)
            }
        }
        .alert(Text(removeTitle), isPresented: Binding(get: { dev.memberToRemove != nil }, set: { if !$0 { dev.memberToRemove = nil } })) {
            Button("Cancel", role: .cancel) { dev.memberToRemove = nil }
            Button("Remove", role: .destructive) { Task { await dev.confirmRemove() } }
        } message: {
            Text("Sync stops right away. Favorites already on the \(dev.memberToRemove?.kind.displayName ?? "") stay there and cannot be erased from here. Change the group password next so it cannot rejoin.")
        }
        .sheet(isPresented: $dev.showChangePassword) { ChangePasswordSheet() }
        .task { await dev.refresh() }
    }

    static func openLocalNetworkSettings() {
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_LocalNetwork") {
            NSWorkspace.shared.open(url)
        }
    }

    private var removeTitle: String {
        String(localized: "Remove the \(env.devices.memberToRemove?.name ?? "")?")
    }

    @ViewBuilder private var banners: some View {
        let dev = env.devices
        if !env.subscription.allowsPaidFeatures {
            NoteBanner(symbol: "pause.circle.fill", tint: LP.tang,
                       text: Text("**Sync is paused.** Subscribe to keep your Mac and iPhone in sync. Your favorites stay viewable and shareable.")) {
                Button("Subscribe") { env.showPaywall = true }.buttonStyle(.ghostPill)
            }
        }
        if dev.localNetworkDenied {
            NoteBanner(symbol: "network.slash", tint: LP.coral,
                       text: Text("**Local Network access is off for FaveShare.** Your devices can't find this Mac. Turn it on in System Settings › Privacy & Security › Local Network.")) {
                Button("Open Settings") { DevicesScreen.openLocalNetworkSettings() }.buttonStyle(.ghostPill)
            }
        } else if dev.networkUnavailable && env.subscription.allowsPaidFeatures {
            NoteBanner(symbol: "wifi.slash", tint: LP.tang,
                       text: Text("**Not on Wi-Fi or Ethernet.** Sync starts again when this Mac is back on your network."))
        }
        if let name = dev.versionMismatchDevice {
            NoteBanner(symbol: "arrow.down.app.fill", tint: LP.tang,
                       text: Text("**Update FaveShare on \(name).** Sync with it is paused until both run a compatible version. Nothing is lost.")) {
                Button("OK") { dev.versionMismatchDevice = nil }.buttonStyle(.ghostPill)
            }
        }
        if dev.group.passwordChangeRecommended && dev.group.hasGroup {
            NoteBanner(symbol: "exclamationmark.triangle.fill", tint: LP.tang,
                       text: Text("A device was removed. Change the password so it cannot rejoin.")) {
                Button("Change it") { dev.showChangePassword = true }.buttonStyle(.primaryPill)
            }
        }
    }
}

/// "You" or a teammate's name above their devices (teams).
private struct PersonHeader: View {
    let person: PersonGroup

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: person.isMe ? "person.fill" : "person")
                .font(.system(size: 12, weight: .semibold))
                .accessibilityHidden(true)
            Text(title).font(.system(size: 13, weight: .semibold))
            Text(String(localized: "· \(person.devices.count) devices")).font(.system(size: 12)).foregroundStyle(LP.muted)
        }
        .foregroundStyle(person.isMe ? LP.primary : LP.ink)
        .padding(.top, 6)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }

    private var title: String {
        if person.isMe {
            if let n = person.name { return String(localized: "You (\(n))") }
            return String(localized: "You")
        }
        return person.name ?? String(localized: "Teammate")
    }
}

/// The name teammates see for this person.
private struct YourNameCard: View {
    @Environment(AppEnvironment.self) private var env
    @State private var name = ""
    @State private var error: String?
    @State private var editing = false

    var body: some View {
        let current = env.devices.group.myPersonName
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text("Your name in the team").font(.system(size: 15, weight: .semibold))
                Text("Teammates see it next to your devices and on favorites you add to Team collections.")
                    .font(.system(size: 13)).foregroundStyle(LP.muted)
                    .fixedSize(horizontal: false, vertical: true)
                if let error { Text(error).font(.system(size: 12, weight: .semibold)).foregroundStyle(LP.danger) }
            }
            Spacer(minLength: 8)
            if editing || current == nil {
                TextField("Your name", text: $name)
                    .textFieldStyle(.roundedBorder)
                    .frame(width: 160)
                    .onSubmit(save)
                    .accessibilityIdentifier("devices.personName")
                Button("Save", action: save).buttonStyle(.ghostPill)
                    .disabled(name.trimmingCharacters(in: .whitespaces).isEmpty)
            } else if let current {
                Text(current).font(.system(size: 14, weight: .semibold))
                Button("Change…") { name = current; editing = true }.buttonStyle(.ghostPill)
            }
        }
        .padding(14)
        .background(LP.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
    }

    private func save() {
        let n = name
        Task {
            error = await env.devices.setPersonName(n)
            if error == nil { editing = false; name = "" }
        }
    }
}

private struct MemberCard: View {
    @Environment(AppEnvironment.self) private var env
    let member: DeviceInfo

    var body: some View {
        HStack(spacing: 12) {
            RoundedRectangle(cornerRadius: 13, style: .continuous)
                .fill(tint.opacity(0.17))
                .overlay(Image(systemName: member.kind.symbol).font(.system(size: 17, weight: .semibold)).foregroundStyle(tint))
                .frame(width: 42, height: 42)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(member.name).font(.system(size: 15, weight: .semibold))
                Text(subtitle).font(.system(size: 13)).foregroundStyle(LP.muted)
            }
            Spacer()
            if member.isThisDevice {
                StatusPill(String(localized: "Here"), tint: LP.primary)
            } else {
                StatusPill(member.online ? String(localized: "Online") : String(localized: "Away"), tint: member.online ? LP.mint : LP.tang)
                Button("Remove") { env.devices.memberToRemove = member }.buttonStyle(.ghostPill)
                    .accessibilityLabel(Text("Remove \(member.name)"))
            }
        }
        .padding(14)
        .background(LP.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
        .accessibilityElement(children: .contain)
    }

    private var tint: Color { member.isThisDevice ? LP.primary : (member.online ? LP.mint : LP.muted) }

    private var subtitle: String {
        if member.isThisDevice {
            let count = member.favoriteCount.map { String(localized: " · \($0) favorites") } ?? ""
            return String(localized: "This Mac") + count
        }
        return Fmt.memberLine(member)
    }
}

private struct PasswordCard: View {
    @Environment(AppEnvironment.self) private var env

    var body: some View {
        let dev = env.devices
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text("Group password").font(.system(size: 15, weight: .semibold))
                Text("Type it once on each new device. Anyone on your network who knows it can join.")
                    .font(.system(size: 13)).foregroundStyle(LP.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 8)
            Text(dev.revealedPassword ?? "•••••••••••••••")
                .font(.system(size: 13, design: .monospaced))
                .tracking(0.6)
                .textSelection(.enabled)
                .padding(.horizontal, 12).padding(.vertical, 8)
                .background(LP.surface2, in: RoundedRectangle(cornerRadius: 10))
                .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(LP.primary.opacity(0.45), style: StrokeStyle(lineWidth: 1.5, dash: [5, 4])))
                .accessibilityLabel(dev.revealedPassword == nil ? Text("Password hidden") : Text(dev.revealedPassword ?? ""))
            Button(dev.revealedPassword == nil ? "Show" : "Hide") { Task { await dev.toggleReveal() } }.buttonStyle(.ghostPill)
            Button("Change…") { dev.showChangePassword = true }.buttonStyle(.ghostPill)
        }
        .padding(14)
        .background(LP.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
    }
}

private struct AddDeviceCard: View {
    @Environment(AppEnvironment.self) private var env
    @State private var showConnect = false
    @State private var address = ""
    @State private var error: String?

    var body: some View {
        let dev = env.devices
        Card(title: "Add a device", padding: 14) {
            VStack(alignment: .leading, spacing: 6) {
                step(1, "Install FaveShare on the device and connect it to this Wi-Fi.")
                step(2, "Open it, pick the Mac showing this code and type the group password.")
                step(3, "Your own device: choose **Another of my devices** and type the code from **Add my device** below. A teammate: they choose **I'm new to this team**.")
            }
            if let code = dev.shortCode {
                HStack(spacing: 10) {
                    Text("This Mac's code").font(.system(size: 13, weight: .semibold))
                    Text(code)
                        .font(.system(size: 17, weight: .bold, design: .monospaced))
                        .tracking(2)
                        .padding(.horizontal, 10).padding(.vertical, 4)
                        .background(LP.sun.opacity(0.25), in: RoundedRectangle(cornerRadius: 8))
                        .textSelection(.enabled)
                        .accessibilityLabel(Text("Code \(code)"))
                }
            }
            DeviceCodeRow()
            if !dev.manualAddresses.isEmpty {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Not showing up? On the other device, enter this Mac's address:")
                        .font(.system(size: 12)).foregroundStyle(LP.muted)
                    ForEach(dev.manualAddresses, id: \.self) { a in
                        Text(a).font(.system(size: 12, design: .monospaced)).textSelection(.enabled)
                    }
                }
            } else {
                Text("Sync is off on this network, so other devices can't reach this Mac right now.")
                    .font(.system(size: 12)).foregroundStyle(LP.muted)
            }
            Button(showConnect ? "Hide" : "Connect to a device by address…") { withAnimation(LP.spring) { showConnect.toggle() } }
                .buttonStyle(.textPill)
            if showConnect {
                HStack(spacing: 8) {
                    TextField("192.168.1.20:52011", text: $address)
                        .textFieldStyle(.roundedBorder)
                        .font(.system(size: 13, design: .monospaced))
                        .onSubmit(connect)
                    Button("Connect", action: connect).buttonStyle(.ghostPill)
                        .disabled(address.trimmingCharacters(in: .whitespaces).isEmpty)
                }
                Text("For a device already in this group that Bonjour can't find (for example on a network that blocks it).")
                    .font(.system(size: 12)).foregroundStyle(LP.muted)
                if let error { Text(error).font(.system(size: 12, weight: .semibold)).foregroundStyle(LP.danger) }
            }
        }
    }

    private func connect() {
        let a = address
        Task {
            error = await env.devices.connect(address: a)
            if error == nil { address = ""; showConnect = false }
        }
    }

    private func step(_ n: Int, _ text: LocalizedStringKey) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text("\(n)")
                .font(.system(size: 11, weight: .bold))
                .foregroundStyle(LP.onSun)
                .frame(width: 20, height: 20)
                .background(LP.sun, in: Circle())
            Text(text).font(.system(size: 13))
        }
    }
}

/// "Add my device": a one-time code that makes the joining device one of this person's devices,
/// so it also gets their "Only me" favorites.
private struct DeviceCodeRow: View {
    @Environment(AppEnvironment.self) private var env

    var body: some View {
        let dev = env.devices
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 10) {
                Text("Add my device").font(.system(size: 13, weight: .semibold))
                if let code = dev.deviceCode, let until = dev.deviceCodeExpires {
                    TimelineView(.periodic(from: .now, by: 1)) { ctx in
                        if until > ctx.date {
                            HStack(spacing: 8) {
                                Text(code)
                                    .font(.system(size: 17, weight: .bold, design: .monospaced))
                                    .tracking(2)
                                    .padding(.horizontal, 10).padding(.vertical, 4)
                                    .background(LP.mint.opacity(0.22), in: RoundedRectangle(cornerRadius: 8))
                                    .textSelection(.enabled)
                                    .accessibilityLabel(Text("Device code \(code)"))
                                    .accessibilityIdentifier("devices.deviceCode")
                                let left = Int(until.timeIntervalSince(ctx.date))
                                Text("Valid for \(left / 60):\(String(format: "%02d", left % 60))")
                                    .font(.system(size: 12).monospacedDigit()).foregroundStyle(LP.muted)
                            }
                        } else {
                            Button("Show a new code") { Task { await dev.makeDeviceCode() } }.buttonStyle(.ghostPill)
                        }
                    }
                } else {
                    Button("Show code") { Task { await dev.makeDeviceCode() } }
                        .buttonStyle(.ghostPill)
                        .accessibilityIdentifier("devices.showDeviceCode")
                }
            }
            Text("Only for your own devices: a device that joins with this code gets your Only me favorites too. Never give it to a teammate.")
                .font(.system(size: 12)).foregroundStyle(LP.muted)
                .fixedSize(horizontal: false, vertical: true)
        }
    }
}

/// Who the joining device belongs to (teams).
enum JoinChoice: Hashable {
    case myDevice, newPerson
}

/// Join the group another device already has: pick it from the Bonjour list (or type its
/// address), then type the group password.
struct JoinGroupCard: View {
    @Environment(AppEnvironment.self) private var env
    @State private var picked: PeerEndpoint?
    @State private var address = ""
    @State private var password = ""
    @State private var error: String?
    @State private var busy = false
    @State private var choice: JoinChoice = .myDevice
    @State private var code = ""
    @State private var name = ""

    var body: some View {
        let dev = env.devices
        Card(padding: 16) {
            VStack(alignment: .leading, spacing: 2) {
                Text("Or join a group you already have").font(LP.display(17, .bold))
                Text("Open FaveShare on a device in your group, pick it here and type the group password.")
                    .font(.system(size: 13)).foregroundStyle(LP.muted)
            }
            if dev.nearby.isEmpty {
                HStack(spacing: 8) {
                    if dev.sync != nil, !dev.localNetworkDenied { ProgressView().controlSize(.small) }
                    Text(dev.localNetworkDenied ? "Local Network access is off, so nearby devices can't be found. Enter the address instead."
                                                : "Looking for FaveShare on this network…")
                        .font(.system(size: 12)).foregroundStyle(LP.muted)
                }
            } else {
                VStack(spacing: 6) {
                    ForEach(dev.nearby) { p in
                        Button { picked = p; address = "" } label: {
                            HStack(spacing: 10) {
                                Image(systemName: p.kind.symbol).frame(width: 18)
                                Text(p.name).font(.system(size: 13, weight: .semibold))
                                Spacer()
                                if let c = p.shortCode {
                                    Text(c).font(.system(size: 13, weight: .bold, design: .monospaced)).tracking(1.5)
                                }
                                Image(systemName: picked == p ? "checkmark.circle.fill" : "circle")
                                    .foregroundStyle(picked == p ? LP.primary : LP.muted)
                            }
                            .padding(8)
                            .background(LP.surface2, in: RoundedRectangle(cornerRadius: 10))
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(Text("\(p.name), code \(p.shortCode ?? "")"))
                    }
                }
            }
            HStack(spacing: 8) {
                Text("Address").font(.system(size: 12, weight: .semibold)).foregroundStyle(LP.muted)
                TextField("192.168.1.20:52011", text: $address)
                    .textFieldStyle(.roundedBorder)
                    .font(.system(size: 13, design: .monospaced))
                    .onChange(of: address) { _, a in if !a.isEmpty { picked = nil } }
            }
            SecureField("Group password", text: $password)
                .textFieldStyle(.roundedBorder)
                .onSubmit(join)
            Picker("Whose device is this Mac?", selection: $choice) {
                Text("Another of my devices").tag(JoinChoice.myDevice)
                Text("I'm new to this team").tag(JoinChoice.newPerson)
            }
            .pickerStyle(.segmented)
            .accessibilityIdentifier("join.choice")
            switch choice {
            case .myDevice:
                TextField("Code from Devices › Add my device, like K7Q2-M9XD", text: $code)
                    .textFieldStyle(.roundedBorder)
                    .font(.system(size: 13, design: .monospaced))
                    .accessibilityIdentifier("join.deviceCode")
                Text("Gets all your favorites, including Only me ones.")
                    .font(.system(size: 12)).foregroundStyle(LP.muted)
            case .newPerson:
                TextField("Your name, as teammates will see it", text: $name)
                    .textFieldStyle(.roundedBorder)
                    .accessibilityIdentifier("join.personName")
                Text("Gets only what teammates share in Team collections. Your own favorites stay Only me.")
                    .font(.system(size: 12)).foregroundStyle(LP.muted)
            }
            if let error { Text(error).font(.system(size: 13, weight: .semibold)).foregroundStyle(LP.danger) }
            HStack {
                Spacer()
                if busy { ProgressView().controlSize(.small) }
                Button("Join group", action: join)
                    .buttonStyle(.primaryPill)
                    .disabled(busy || password.isEmpty || (picked == nil && address.trimmingCharacters(in: .whitespaces).isEmpty))
            }
        }
    }

    private func join() {
        let pw = password, target = picked, typed = address
        guard !busy, target != nil || !typed.isEmpty else { return }
        let n = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let joinAs: JoinAs = choice == .myDevice ? .myDevice(code: code) : .newPerson(name: n.isEmpty ? nil : n)
        busy = true
        error = nil
        Task {
            if let target {
                error = await env.devices.join(target, password: pw, as: joinAs)
            } else {
                error = await env.devices.join(address: typed, password: pw, as: joinAs)
            }
            busy = false
            if error == nil { password = ""; code = "" }
        }
    }
}

private struct RemovedCard: View {
    @Environment(AppEnvironment.self) private var env

    var body: some View {
        Card(padding: 16) {
            HStack(spacing: 10) {
                Image(systemName: "person.crop.circle.badge.xmark").font(.system(size: 26)).foregroundStyle(LP.tang)
                Text("This Mac was removed").font(LP.display(19, .bold))
            }
            Text("Another device stopped syncing with this Mac. Favorites already saved here stay on this Mac.")
                .font(.system(size: 13)).foregroundStyle(LP.muted)
            Button("Start a new group") { env.devices.startingNewGroup = true }.buttonStyle(.primaryPill)
        }
    }
}

/// Create the sync group with a password (≥ 10 characters, strength meter).
struct CreateGroupCard: View {
    @Environment(AppEnvironment.self) private var env
    @State private var name = ""
    @State private var password = ""
    @State private var error: String?
    @State private var busy = false

    var body: some View {
        Card(padding: 16) {
            HStack(spacing: 12) {
                PocketMark(size: 40)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Create your sync group").font(LP.display(19, .bold))
                    Text("Pick a group password. You type it once on each device you add.")
                        .font(.system(size: 13)).foregroundStyle(LP.muted)
                }
            }
            TextField("Your name (optional, for a team)", text: $name)
                .textFieldStyle(.roundedBorder)
                .accessibilityIdentifier("create.personName")
            PasswordEntry(password: $password, onSubmit: create)
            if let error { Text(error).font(.system(size: 13, weight: .semibold)).foregroundStyle(LP.danger) }
            HStack {
                Text("Your favorites go to all your devices. Teammates only see collections you share with the team.")
                    .font(.system(size: 12)).foregroundStyle(LP.muted)
                Spacer()
                if env.devices.startingNewGroup {
                    Button("Cancel") { env.devices.startingNewGroup = false }.buttonStyle(.ghostPill)
                }
                Button("Create group", action: create)
                    .buttonStyle(.primaryPill)
                    .disabled(PasswordStrength.evaluate(password) == .tooShort || busy)
            }
        }
    }

    private func create() {
        busy = true
        let pw = password, n = name
        Task {
            error = await env.devices.createGroup(password: pw, personName: n)
            busy = false
            if error == nil { password = "" }
        }
    }
}

/// Password field with show/hide, a suggestion and the strength meter.
struct PasswordEntry: View {
    @Binding var password: String
    var onSubmit: () -> Void
    @State private var visible = false
    @FocusState private var focused: Bool

    var body: some View {
        let strength = PasswordStrength.evaluate(password)
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Group {
                    if visible {
                        TextField("Group password", text: $password)
                    } else {
                        SecureField("Group password", text: $password)
                    }
                }
                .textFieldStyle(.plain)
                .font(.system(size: 14, design: .monospaced))
                .focused($focused)
                .onSubmit(onSubmit)
                Button { visible.toggle() } label: { Image(systemName: visible ? "eye.slash" : "eye") }
                    .buttonStyle(.plain)
                    .foregroundStyle(LP.muted)
                    .help(visible ? Text("Hide password") : Text("Show password"))
                    .accessibilityLabel(visible ? Text("Hide password") : Text("Show password"))
            }
            .padding(10)
            .background(LP.surface2, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(focused ? LP.primary : LP.line, lineWidth: 1.5))
            HStack(spacing: 10) {
                StrengthMeter(strength: strength, empty: password.isEmpty)
                Spacer()
                Button("Suggest one") {
                    password = PasswordStrength.suggestion()
                    visible = true
                }
                .buttonStyle(.textPill)
            }
        }
    }
}

struct StrengthMeter: View {
    let strength: PasswordStrength
    var empty = false

    var body: some View {
        HStack(spacing: 8) {
            HStack(spacing: 4) {
                ForEach(1...4, id: \.self) { i in
                    Capsule()
                        .fill(i <= strength.rawValue ? color : LP.line)
                        .frame(width: 34, height: 6)
                }
            }
            Text(empty ? String(localized: "At least 10 characters") : strength.label)
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(empty ? LP.muted : (strength == .tooShort ? LP.tang : color))
        }
        .animation(LP.spring, value: strength)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text("Password strength: \(strength.label)"))
    }

    private var color: Color {
        switch strength {
        case .tooShort, .weak: return LP.coral
        case .fair: return LP.tang
        case .good: return LP.mint
        case .strong: return LP.mint
        }
    }
}

struct ChangePasswordSheet: View {
    @Environment(AppEnvironment.self) private var env
    @Environment(\.dismiss) private var dismiss
    @State private var password = ""
    @State private var error: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Change group password").font(LP.display(19, .bold))
            Text("Devices already in the group stay joined. New devices, and any device you removed, need the new password.")
                .font(.system(size: 13)).foregroundStyle(LP.muted)
                .fixedSize(horizontal: false, vertical: true)
            PasswordEntry(password: $password, onSubmit: save)
            if let error { Text(error).font(.system(size: 13, weight: .semibold)).foregroundStyle(LP.danger) }
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }.buttonStyle(.ghostPill).keyboardShortcut(.cancelAction)
                Button("Change password", action: save)
                    .buttonStyle(.primaryPill)
                    .disabled(PasswordStrength.evaluate(password) == .tooShort)
            }
        }
        .padding(20)
        .frame(width: 460)
        .background(LP.surface)
    }

    private func save() {
        let pw = password
        Task { error = await env.devices.changePassword(pw) }
    }
}
