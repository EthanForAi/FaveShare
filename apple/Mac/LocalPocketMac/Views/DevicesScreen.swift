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
                    if !dev.group.hasGroup || dev.group.removedFromGroup || dev.startingNewGroup {
                        // New, left or removed: the same start page and choices as the iPhone.
                        MacWelcome()
                    } else {
                        let people = dev.group.people
                        let others = people.filter { !$0.isMe }
                        DeviceSectionHeader(symbol: "person.crop.circle.fill", tint: LP.primary, title: "My devices",
                                            subtitle: "Yours. They get all your favorites, including Only me.")
                        ForEach(people.first(where: \.isMe)?.devices ?? []) { m in MemberCard(member: m) }
                        NearbyCard(intro: false, mine: true)
                        DeviceSectionHeader(symbol: "person.2.fill", tint: LP.mint, title: "Shared group",
                                            subtitle: "Other people. They see only Team collections, never your Only me favorites.")
                        if others.isEmpty {
                            Text("No one else yet. Invite someone below under Invite to shared group.")
                                .font(.system(size: 13)).foregroundStyle(LP.muted)
                                .padding(.horizontal, 4)
                        }
                        ForEach(others) { person in
                            PersonHeader(person: person)
                            ForEach(person.devices) { m in MemberCard(member: m, shared: true) }
                        }
                        if dev.group.inShared { LeaveSharedRow() }
                        NearbyCard(intro: false)
                        YourNameCard()
                        if !dev.group.autoPassword { PasswordCard() }
                        AddDeviceCard()
                        LeaveGroupCard()
                    }
                    NoteBanner(symbol: "wifi", tint: LP.sky,
                               text: Text("Sync runs only on your own network, encrypted device to device. Your iPhone syncs on Wi-Fi, never on mobile data."))
                    TrustFootnote().padding(.top, 2).padding(.horizontal, 4)
                }
                .padding(.horizontal, 20)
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
        .alert(Text(removePersonTitle), isPresented: Binding(get: { dev.personToRemove != nil }, set: { if !$0 { dev.personToRemove = nil } })) {
            Button("Cancel", role: .cancel) { dev.personToRemove = nil }
            Button("Remove", role: .destructive) { Task { await dev.confirmRemovePerson() } }
        } message: {
            Text("All of their devices stop syncing with the group. What they already have stays on their devices. Change the group password next so they cannot rejoin with it.")
        }
        .task { await dev.refresh() }
    }

    static func openLocalNetworkSettings() {
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_LocalNetwork") {
            NSWorkspace.shared.open(url)
        }
    }

    private var removePersonTitle: String {
        String(localized: "Remove \(env.devices.personToRemove?.name ?? String(localized: "this person")) and all their devices?")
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

/// "My devices" / "Team" heading in the device list.
private struct DeviceSectionHeader: View {
    let symbol: String
    let tint: Color
    let title: LocalizedStringKey
    let subtitle: LocalizedStringKey

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: symbol)
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(tint)
                .frame(width: 26, height: 26)
                .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(tint.opacity(0.10)))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text(title).font(.system(size: 14, weight: .semibold))
                Text(subtitle).font(.system(size: 12)).foregroundStyle(LP.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(.top, 10)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }
}

/// "You" or a teammate's name above their devices (teams).
private struct PersonHeader: View {
    @Environment(AppEnvironment.self) private var env
    let person: PersonGroup

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: person.isMe ? "person.fill" : "person")
                .font(.system(size: 12, weight: .semibold))
                .accessibilityHidden(true)
            Text(title).font(.system(size: 13, weight: .semibold))
            Text(String(localized: "· \(person.devices.count) devices")).font(.system(size: 12)).foregroundStyle(LP.muted)
            Spacer()
            if !person.isMe && person.devices.contains(where: { !$0.isThisDevice }) {
                Button("Remove person…") { env.devices.personToRemove = person }
                    .buttonStyle(.textPill)
                    .accessibilityLabel(Text("Remove \(title)"))
            }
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
        .background(LP.surface, in: RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
    }

    private func save() {
        let n = name
        Task {
            error = await env.devices.setPersonName(n)
            if error == nil { editing = false; name = "" }
        }
    }
}

/// Leave the group on this Mac only.
private struct LeaveGroupCard: View {
    @Environment(AppEnvironment.self) private var env
    @State private var confirm = false

    var body: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text("Stop syncing this Mac").font(.system(size: 15, weight: .semibold))
                Text("This Mac stops syncing with your other devices and your team, and keeps its favorites. Your other devices keep syncing with each other.")
                    .font(.system(size: 13)).foregroundStyle(LP.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 8)
            Button("Stop syncing…", role: .destructive) { confirm = true }
                .buttonStyle(.ghostPill)
                .accessibilityIdentifier("devices.leave")
        }
        .padding(14)
        .background(LP.surface, in: RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
        .confirmationDialog(Text("Stop syncing this Mac?"), isPresented: $confirm, titleVisibility: .visible) {
            Button("Stop syncing", role: .destructive) { Task { await env.devices.leaveGroup() } }
        } message: {
            Text("This Mac stops syncing with your iPhones and with your team. Favorites already on it stay. To sync again, join with a code from one of your devices or accept an invitation.")
        }
    }
}

private struct MemberCard: View {
    @Environment(AppEnvironment.self) private var env
    let member: DeviceInfo
    /// Another person's device in the shared group (not one of mine).
    var shared = false

    var body: some View {
        HStack(spacing: 12) {
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .fill(LP.surface2)
                .overlay(RoundedRectangle(cornerRadius: 9, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
                .overlay(Image(systemName: member.kind.symbol).font(.system(size: 16, weight: .regular)).foregroundStyle(tint))
                .frame(width: 38, height: 38)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(member.name).font(.system(size: 13.5, weight: .semibold))
                    Text(shared ? String(localized: "Team") : String(localized: "My device"))
                        .font(.system(size: 10, weight: .semibold))
                        .padding(.horizontal, 5).padding(.vertical, 1)
                        .foregroundStyle(LP.muted)
                        .background(LP.surface2, in: RoundedRectangle(cornerRadius: 4, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: 4, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
                }
                Text(subtitle).font(.system(size: 12)).foregroundStyle(LP.muted)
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
        .padding(12)
        .background(LP.surface, in: RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
        .accessibilityElement(children: .contain)
    }

    private var tint: Color { member.isThisDevice ? LP.primary : (member.online ? LP.ink : LP.muted) }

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
                .background(LP.surface2, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
                .accessibilityLabel(dev.revealedPassword == nil ? Text("Password hidden") : Text(dev.revealedPassword ?? ""))
            Button(dev.revealedPassword == nil ? "Show" : "Hide") { Task { await dev.toggleReveal() } }.buttonStyle(.ghostPill)
            Button("Change…") { dev.showChangePassword = true }.buttonStyle(.ghostPill)
        }
        .padding(14)
        .background(LP.surface, in: RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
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
                step(2, "Open it on the same Wi-Fi. An iPhone can scan the QR code; otherwise pick the Mac showing this code.")
                step(3, "Show a code below: **Add my device** for your own devices, **Invite family** for someone else. They scan it or type it there.")
            }
            if let code = dev.shortCode {
                HStack(spacing: 10) {
                    Text("This Mac's code").font(.system(size: 13, weight: .semibold))
                    Text(code)
                        .font(.system(size: 16, weight: .semibold, design: .monospaced))
                        .tracking(3)
                        .padding(.horizontal, 10).padding(.vertical, 4)
                        .background(LP.surface2, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: 6, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
                        .textSelection(.enabled)
                        .accessibilityLabel(Text("Code \(code)"))
                }
            }
            InviteRow()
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
                .font(.system(size: 11, weight: .semibold).monospacedDigit())
                .foregroundStyle(LP.primary)
                .frame(width: 20, height: 20)
                .background(LP.primarySoft, in: Circle())
                .overlay(Circle().strokeBorder(LP.primary.opacity(0.3), lineWidth: 1))
            Text(text).font(.system(size: 13))
        }
    }
}

/// "Add my device" / "Invite family": a one-time code shown as a QR code and as text. The new
/// device scans it (iPhone) or picks this Mac and types it; no password needed.
private struct InviteRow: View {
    @Environment(AppEnvironment.self) private var env

    var body: some View {
        let dev = env.devices
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Button { Task { await dev.makeInvite(myDevice: true) } } label: { Label("Add my device", systemImage: "laptopcomputer.and.iphone") }
                    .buttonStyle(.ghostPill)
                    .accessibilityIdentifier("devices.inviteMine")
                Button { Task { await dev.makeInvite(myDevice: false) } } label: { Label("Invite family", systemImage: "person.badge.plus") }
                    .buttonStyle(.ghostPill)
                    .accessibilityIdentifier("devices.inviteFamily")
            }
            if let inv = dev.invite {
                TimelineView(.periodic(from: .now, by: 1)) { ctx in
                    if inv.expiresAt > ctx.date {
                        HStack(alignment: .top, spacing: 14) {
                            if let url = dev.inviteURL, let img = QRCode.image(for: url.absoluteString, size: 132) {
                                Image(nsImage: img).interpolation(.none).resizable().frame(width: 132, height: 132)
                                    .padding(6).background(Color.white, in: RoundedRectangle(cornerRadius: 10))
                                    .accessibilityLabel(Text("QR code"))
                            }
                            VStack(alignment: .leading, spacing: 6) {
                                Text(inv.myDevice ? "Add one of your devices" : "Invite a family member")
                                    .font(.system(size: 13, weight: .semibold))
                                Text(inv.code)
                                    .font(.system(size: 20, weight: .bold, design: .monospaced)).tracking(2)
                                    .textSelection(.enabled)
                                    .accessibilityLabel(Text("Device code \(inv.code)"))
                                    .accessibilityIdentifier("devices.inviteCode")
                                let left = Int(inv.expiresAt.timeIntervalSince(ctx.date))
                                Text("Valid for \(left / 60):\(String(format: "%02d", left % 60))")
                                    .font(.system(size: 12).monospacedDigit()).foregroundStyle(LP.muted)
                                Text(inv.myDevice
                                     ? "Scan it with the new iPhone, or on the new device pick this Mac and type the code. It gets all your favorites, including Only me ones. Never give it to someone else."
                                     : "Scan it with their iPhone, or on their device pick this Mac and type the code. They join as a new person and see only Team collections.")
                                    .font(.system(size: 12)).foregroundStyle(LP.muted)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                        }
                    } else {
                        Text("The code expired. Show a new one when you're ready.").font(.system(size: 12)).foregroundStyle(LP.muted)
                    }
                }
            }
        }
    }
}

/// How a joining Mac proves it may join.
enum JoinMethod: Hashable {
    case code, password
}

/// Join the group another device already has: pick it from the Bonjour list (or type its
/// address), then type the code it shows (no password) or the group password.
struct JoinGroupCard: View {
    @Environment(AppEnvironment.self) private var env
    @State private var picked: PeerEndpoint?
    @State private var address = ""
    @State private var password = ""
    @State private var error: String?
    @State private var busy = false
    @State private var method: JoinMethod = .code
    @State private var code = ""
    @State private var name = ""

    var body: some View {
        let dev = env.devices
        Card(padding: 16) {
            VStack(alignment: .leading, spacing: 2) {
                Text("Or join a group you already have").font(LP.display(15, .semibold))
                Text("On a device in the group, open Devices › Add a device and show a code. Pick that device here and type the code, or use the group password.")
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
                            .background(LP.surface2, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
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
            Picker("How do you join?", selection: $method) {
                Text("Code from that device").tag(JoinMethod.code)
                Text("Group password").tag(JoinMethod.password)
            }
            .pickerStyle(.segmented)
            .accessibilityIdentifier("join.method")
            switch method {
            case .code:
                TextField("Code, like K7Q2-M9XD", text: $code)
                    .textFieldStyle(.roundedBorder)
                    .font(.system(size: 13, design: .monospaced))
                    .onSubmit(join)
                    .accessibilityIdentifier("join.inviteCode")
                TextField("Your name (if it's a family invite)", text: $name)
                    .textFieldStyle(.roundedBorder)
                    .accessibilityIdentifier("join.personName")
                Text("Add my device codes make this Mac yours, with all your favorites. Invite family codes make you a new person who sees Team collections.")
                    .font(.system(size: 12)).foregroundStyle(LP.muted)
            case .password:
                SecureField("Group password", text: $password)
                    .textFieldStyle(.roundedBorder)
                    .onSubmit(join)
                TextField("Your name, as others in the group will see it", text: $name)
                    .textFieldStyle(.roundedBorder)
                Text("With the password you join as a new person: you see only Team collections. To make this Mac one of your devices, use a code from your other device.")
                    .font(.system(size: 12)).foregroundStyle(LP.muted)
            }
            if let error { Text(error).font(.system(size: 13, weight: .semibold)).foregroundStyle(LP.danger) }
            HStack {
                Spacer()
                if busy { ProgressView().controlSize(.small) }
                Button("Join group", action: join)
                    .buttonStyle(.primaryPill)
                    .disabled(busy || (method == .code ? code.trimmingCharacters(in: .whitespaces).count < 8 : password.isEmpty)
                              || (picked == nil && address.trimmingCharacters(in: .whitespaces).isEmpty))
            }
        }
    }

    private func join() {
        let target = picked, typed = address
        guard !busy, target != nil || !typed.isEmpty else { return }
        let n = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let personName: String? = n.isEmpty ? nil : n
        busy = true
        error = nil
        let m = method, pw = password, c = code
        Task {
            let endpoint = target ?? LocalAddress.parse(typed).map { PeerEndpoint(host: $0.host, port: $0.port, name: $0.host, kind: .other, shortCode: nil, groupTag: nil) }
            if let endpoint {
                error = m == .code
                    ? await env.devices.joinWithCode(endpoint, code: c, name: personName)
                    : await env.devices.join(endpoint, password: pw, as: .newPerson(name: personName))
            } else {
                error = String(localized: "Type the address as shown on the other device, like 192.168.1.20:52011.")
            }
            busy = false
            if error == nil { password = ""; code = "" }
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
                    Text("Create your sync group").font(LP.display(17, .semibold))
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
            Text("Change group password").font(LP.display(17, .semibold))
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

/// Leave the shared group with all of my devices (they stay linked).
private struct LeaveSharedRow: View {
    @Environment(AppEnvironment.self) private var env
    @State private var confirm = false

    var body: some View {
        HStack {
            Spacer()
            Button("Leave shared group…", role: .destructive) { confirm = true }
                .buttonStyle(.ghostPill)
                .accessibilityIdentifier("devices.leaveShared")
        }
        .confirmationDialog(Text("Leave the shared group?"), isPresented: $confirm, titleVisibility: .visible) {
            Button("Leave shared group", role: .destructive) {
                Task {
                    do {
                        try await env.core.leaveSharedGroup()
                        await env.devices.refresh()
                        env.toasts.show(String(localized: "You left the shared group. Your devices are still linked."))
                    } catch { env.toasts.show(error: error) }
                }
            }
        } message: {
            Text("All your devices leave together and stay linked to each other. The others keep what they already have.")
        }
    }
}
