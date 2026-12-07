import SwiftUI
import LocalPocketKit
import LocalPocketUI

/// Devices: create the group, members with status, invite, ask to join, remove.
struct DevicesScreen: View {
    @Environment(AppEnvironment.self) private var env

    var body: some View {
        @Bindable var dev = env.devices
        VStack(alignment: .leading, spacing: 0) {
            ScreenHeader(title: String(localized: "Devices"), count: nil) {
                if dev.group.hasGroup {
                    Button { ActivityLog.ui("Tapped Sync now"); Task { await env.core.syncNow() } } label: { Label("Sync now", systemImage: "arrow.triangle.2.circlepath") }
                        .buttonStyle(.ghostPill)
                        .disabled(env.status.isPaused)
                }
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    banners
                    if dev.showsStartScreen {
                        // New, left or removed: the same start page and choices as the iPhone.
                        MacWelcome()
                    } else if dev.showsGetOther {
                        GetOtherDeviceCard()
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
                        DeviceNameCard()
                        YourNameCard()
                        ConnectByAddressCard()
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
            Button("Cancel", role: .cancel) { ActivityLog.ui("Tapped Cancel"); dev.memberToRemove = nil }
            Button("Remove", role: .destructive) { ActivityLog.ui("Tapped Remove"); let d = dev.memberToRemove; Task { await dev.confirmRemove(d) } }
        } message: {
            Text("Sync stops right away. Favorites already on the \(dev.memberToRemove?.kind.displayName ?? "") stay there and cannot be erased from here.")
        }
        .alert(Text(removePersonTitle), isPresented: Binding(get: { dev.personToRemove != nil }, set: { if !$0 { dev.personToRemove = nil } })) {
            Button("Cancel", role: .cancel) { ActivityLog.ui("Tapped Cancel"); dev.personToRemove = nil }
            Button("Remove", role: .destructive) { ActivityLog.ui("Tapped Remove"); let p = dev.personToRemove; Task { await dev.confirmRemovePerson(p) } }
        } message: {
            Text("All of their devices stop syncing with the group. What they already have stays on their devices.")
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
                Button("Subscribe") { ActivityLog.ui("Tapped Subscribe"); env.showPaywall = true }.buttonStyle(.ghostPill)
            }
        }
        if dev.localNetworkDenied {
            NoteBanner(symbol: "network.slash", tint: LP.coral,
                       text: Text("**Local Network access is off for FaveShare.** Your devices can't find this Mac. Turn it on in System Settings › Privacy & Security › Local Network.")) {
                Button("Open Settings") { ActivityLog.ui("Tapped Open Settings"); DevicesScreen.openLocalNetworkSettings() }.buttonStyle(.ghostPill)
            }
        } else if dev.networkUnavailable && env.subscription.allowsPaidFeatures {
            NoteBanner(symbol: "wifi.slash", tint: LP.tang,
                       text: Text("**Not on Wi-Fi or Ethernet.** Sync starts again when this Mac is back on your network."))
        }
        if let name = dev.versionMismatchDevice {
            NoteBanner(symbol: "arrow.down.app.fill", tint: LP.tang,
                       text: Text("**Update FaveShare on \(name).** Sync with it is paused until both run a compatible version. Nothing is lost.")) {
                Button("OK") { ActivityLog.ui("Tapped OK"); dev.versionMismatchDevice = nil }.buttonStyle(.ghostPill)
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
struct PersonHeader: View {
    @Environment(AppEnvironment.self) private var env
    let person: PersonGroup

    var body: some View {
        HStack(spacing: 6) {
            // Only the title reads as one header; the Remove button stays its own element so
            // VoiceOver (and UI tests) can reach it — combining the whole row swallowed it.
            HStack(spacing: 6) {
                Image(systemName: person.isMe ? "person.fill" : "person")
                    .font(.system(size: 12, weight: .semibold))
                    .accessibilityHidden(true)
                Text(title).font(.system(size: 13, weight: .semibold))
                Text(String(localized: "· \(person.devices.count) devices")).font(.system(size: 12)).foregroundStyle(LP.muted)
            }
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(.isHeader)
            Spacer()
            if Self.canRemove(person) {
                Button(String(localized: "Remove \(title)…")) { env.devices.personToRemove = person }
                    .buttonStyle(.textPill)
                    .accessibilityIdentifier("devices.removePerson.\(person.id)")
            }
        }
        .foregroundStyle(person.isMe ? LP.primary : LP.ink)
        .padding(.top, 6)
    }

    private var title: String { Self.title(person) }

    static func title(_ person: PersonGroup) -> String {
        if person.isMe {
            if let n = person.name { return String(localized: "You (\(n))") }
            return String(localized: "You")
        }
        return person.name ?? String(localized: "Teammate")
    }

    /// "Remove <person>…" shows for a teammate with at least one device other than this Mac.
    static func canRemove(_ person: PersonGroup) -> Bool {
        !person.isMe && person.devices.contains(where: { !$0.isThisDevice })
    }
}

/// This Mac's own name. Each device names itself; the team name is the shared one below.
private struct DeviceNameCard: View {
    @Environment(AppEnvironment.self) private var env
    @State private var name = ""
    @State private var error: String?
    @State private var editing = false

    var body: some View {
        let current = env.devices.thisDeviceName
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text("Device name").font(.system(size: 15, weight: .semibold))
                Text("Just this device. Your other devices keep their own names.")
                    .font(.system(size: 13)).foregroundStyle(LP.muted)
                    .fixedSize(horizontal: false, vertical: true)
                if let error { Text(error).font(.system(size: 12, weight: .semibold)).foregroundStyle(LP.danger) }
            }
            Spacer(minLength: 8)
            if editing {
                TextField("Name", text: $name)
                    .textFieldStyle(.roundedBorder)
                    .frame(width: 160)
                    .onSubmit(save)
                    .accessibilityIdentifier("devices.deviceName")
                Button("Save", action: save).buttonStyle(.ghostPill)
                    .disabled(name.trimmingCharacters(in: .whitespaces).isEmpty)
            } else {
                Text(current).font(.system(size: 14, weight: .semibold)).lineLimit(1)
                    .accessibilityIdentifier("devices.deviceNameValue")
                Button("Change…") { ActivityLog.ui("Tapped Change… device name"); name = current; error = nil; editing = true }
                    .buttonStyle(.ghostPill)
                    .accessibilityIdentifier("devices.changeDeviceName")
            }
        }
        .padding(14)
        .background(LP.surface, in: RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
    }

    private func save() {
        let n = name
        Task {
            error = await env.devices.renameThisDevice(n)
            if error == nil { editing = false; name = "" }
        }
    }
}

/// The name teammates see for this person, shared by all of their devices.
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
                Text("One name for all your devices. Teammates see it next to your devices and on favorites you add to Team collections.")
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
                Button("Change…") { ActivityLog.ui("Tapped Change…"); name = current; editing = true }.buttonStyle(.ghostPill)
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
            Button("Stop syncing…", role: .destructive) { ActivityLog.ui("Tapped Stop syncing…"); confirm = true }
                .buttonStyle(.ghostPill)
                .accessibilityIdentifier("devices.leave")
        }
        .padding(14)
        .background(LP.surface, in: RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
        .confirmationDialog(Text("Stop syncing this Mac?"), isPresented: $confirm, titleVisibility: .visible) {
            Button("Stop syncing", role: .destructive) { ActivityLog.ui("Tapped Stop syncing"); Task { await env.devices.leaveGroup() } }
        } message: {
            Text("This Mac stops syncing with your iPhones and with your team. Favorites already on it stay. To sync again, accept an invitation or ask to join.")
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
                // A teammate's device goes only with its person ("Remove <person>…" above it).
                if !shared {
                    Button("Remove") { ActivityLog.ui("Tapped Remove"); env.devices.memberToRemove = member }.buttonStyle(.ghostPill)
                        .accessibilityLabel(Text("Remove \(member.name)"))
                        .accessibilityIdentifier("devices.removeDevice.\(member.id)")
                }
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

/// Create the sync group: just a name (optional); no password to pick.
struct CreateGroupCard: View {
    @Environment(AppEnvironment.self) private var env
    @State private var name = ""
    @State private var error: String?
    @State private var busy = false

    var body: some View {
        Card(padding: 16) {
            HStack(spacing: 12) {
                PocketMark(size: 40)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Create your sync group").font(LP.display(17, .semibold))
                    Text("Then add your other devices and invite family from Devices.")
                        .font(.system(size: 13)).foregroundStyle(LP.muted)
                }
            }
            TextField("Your name (optional, for a team)", text: $name)
                .textFieldStyle(.roundedBorder)
                .accessibilityIdentifier("create.personName")
                .onSubmit(create)
            if let error { Text(error).font(.system(size: 13, weight: .semibold)).foregroundStyle(LP.danger) }
            HStack {
                Text("Your favorites go to all your devices. Teammates only see collections you share with the team.")
                    .font(.system(size: 12)).foregroundStyle(LP.muted)
                Spacer()
                if env.devices.startingNewGroup {
                    Button("Cancel") { ActivityLog.ui("Tapped Cancel"); env.devices.startingNewGroup = false }.buttonStyle(.ghostPill)
                }
                Button("Create group", action: create)
                    .buttonStyle(.primaryPill)
                    .disabled(busy)
                    .accessibilityIdentifier("create.submit")
            }
        }
    }

    private func create() {
        guard !busy else { return }
        busy = true
        let n = name
        Task {
            error = await env.devices.createGroup(personName: n)
            busy = false
        }
    }
}

/// Leave the shared group with all of my devices (they stay linked).
private struct LeaveSharedRow: View {
    @Environment(AppEnvironment.self) private var env
    @State private var confirm = false

    var body: some View {
        HStack {
            Spacer()
            Button("Leave shared group…", role: .destructive) { ActivityLog.ui("Tapped Leave shared group…"); confirm = true }
                .buttonStyle(.ghostPill)
                .accessibilityIdentifier("devices.leaveShared")
        }
        .confirmationDialog(Text("Leave the shared group?"), isPresented: $confirm, titleVisibility: .visible) {
            Button("Leave shared group", role: .destructive) { ActivityLog.ui("Tapped Leave shared group");
                Task { await env.devices.leaveSharedGroup() }
            }
        } message: {
            Text("All your devices leave together and stay linked to each other. The others keep what they already have.")
        }
    }
}
