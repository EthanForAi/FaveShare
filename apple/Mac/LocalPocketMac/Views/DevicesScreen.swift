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
                    } else {
                        ForEach(dev.group.members) { m in MemberCard(member: m) }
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

    private var removeTitle: String {
        String(localized: "Remove the \(env.devices.memberToRemove?.name ?? "")?")
    }

    @ViewBuilder private var banners: some View {
        let dev = env.devices
        if let name = dev.versionMismatchDevice {
            NoteBanner(symbol: "arrow.down.app.fill", tint: LP.tang,
                       text: Text("**Update LocalPocket on \(name).** Sync with it is paused until both run a compatible version. Nothing is lost.")) {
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
        return member.status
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

    var body: some View {
        Card(title: "Add a device", padding: 14) {
            VStack(alignment: .leading, spacing: 6) {
                step(1, "Install LocalPocket on your iPhone and connect it to this Wi-Fi.")
                step(2, "Open it and tap **Find my Mac**.")
                step(3, "Type the group password. That's it.")
            }
            if let addr = env.devices.manualAddress {
                Text("Not showing up? On the iPhone, enter this Mac's address: \(addr)")
                    .font(.system(size: 12)).foregroundStyle(LP.muted)
                    .textSelection(.enabled)
            }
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
            PasswordEntry(password: $password, onSubmit: create)
            if let error { Text(error).font(.system(size: 13, weight: .semibold)).foregroundStyle(LP.danger) }
            HStack {
                Text("All your favorites are shared with every device in the group.")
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
        let pw = password
        Task {
            error = await env.devices.createGroup(password: pw)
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
