import SwiftUI
import LocalPocketKit
import LocalPocketUI

/// "Add a device": two choices, each with what the new device will get. Picking one shows a
/// one-time code (QR and text) in a sheet; the fallbacks live there too, out of the way.
struct AddDeviceCard: View {
    @Environment(AppEnvironment.self) private var env
    @State private var inviteShown = false
    @State private var showConnect = false
    @State private var address = ""
    @State private var error: String?

    var body: some View {
        let dev = env.devices
        Card(title: "Add a device", padding: 14) {
            HStack(alignment: .top, spacing: 10) {
                InviteChoice(symbol: "laptopcomputer.and.iphone", title: "Add my device",
                             detail: "Gets all your favorites, including Only me ones.",
                             identifier: "devices.inviteMine") { start(myDevice: true) }
                InviteChoice(symbol: "person.badge.plus", title: "Invite family",
                             detail: "Other people. They see only Team collections, never your Only me favorites.",
                             identifier: "devices.inviteFamily") { start(myDevice: false) }
            }
            Text("Install FaveShare on the device and connect it to this Wi-Fi.")
                .font(.system(size: 12)).foregroundStyle(LP.muted)
            Button(showConnect ? "Hide" : "Connect to a device by address…") { withAnimation(LP.spring) { showConnect.toggle() } }
                .buttonStyle(.textPill)
                .padding(.leading, -6)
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
        .sheet(isPresented: $inviteShown) { InviteSheet().environment(env) }
        // The code is used up when a device joins with it (DevicesModel.refresh clears it).
        .onChange(of: dev.invite == nil) { _, gone in if gone { inviteShown = false } }
    }

    private func start(myDevice: Bool) {
        Task {
            await env.devices.makeInvite(myDevice: myDevice)
            if env.devices.invite != nil { inviteShown = true }
        }
    }

    private func connect() {
        let a = address
        Task {
            error = await env.devices.connect(address: a)
            if error == nil { address = ""; showConnect = false }
        }
    }
}

/// One of the two ways to add a device: icon, name, and what the new device gets.
private struct InviteChoice: View {
    let symbol: String
    let title: LocalizedStringKey
    let detail: LocalizedStringKey
    let identifier: String
    let action: () -> Void
    @State private var hover = false

    var body: some View {
        Button(action: action) {
            HStack(alignment: .top, spacing: 12) {
                Image(systemName: symbol)
                    .font(.system(size: 15, weight: .medium))
                    .foregroundStyle(LP.primary)
                    .frame(width: 36, height: 36)
                    .background(LP.primarySoft, in: RoundedRectangle(cornerRadius: 9, style: .continuous))
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).font(.system(size: 13.5, weight: .semibold)).foregroundStyle(LP.ink)
                    Text(detail).font(.system(size: 12)).foregroundStyle(LP.muted)
                        .multilineTextAlignment(.leading)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 4)
                Image(systemName: "chevron.right").font(.system(size: 11, weight: .semibold)).foregroundStyle(LP.muted)
                    .padding(.top, 3)
            }
            .padding(12)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .background(hover ? LP.surface2 : LP.surface, in: RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).strokeBorder(hover ? LP.primary.opacity(0.45) : LP.line, lineWidth: LP.hairline))
            .contentShape(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous))
            .animation(.easeOut(duration: 0.12), value: hover)
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .accessibilityIdentifier(identifier)
    }
}

/// The one-time code for a new device: QR code, the code as text, how long it is valid, and what
/// the joiner gets. "Not showing up?" keeps the manual address for networks without Bonjour.
struct InviteSheet: View {
    @Environment(AppEnvironment.self) private var env
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let dev = env.devices
        VStack(alignment: .leading, spacing: 16) {
            if let inv = dev.invite {
                Text(inv.myDevice ? "Add one of your devices" : "Invite a family member")
                    .font(LP.display(17, .semibold))
                TimelineView(.periodic(from: .now, by: 1)) { ctx in
                    if inv.expiresAt > ctx.date {
                        HStack(alignment: .top, spacing: 18) {
                            if let url = dev.inviteURL, let img = QRCode.image(for: url.absoluteString, size: 156) {
                                Image(nsImage: img).interpolation(.none).resizable().frame(width: 156, height: 156)
                                    .padding(8).background(Color.white, in: RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous))
                                    .overlay(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).strokeBorder(LP.line, lineWidth: LP.hairline))
                                    .accessibilityLabel(Text("QR code"))
                            }
                            VStack(alignment: .leading, spacing: 8) {
                                Text(inv.code)
                                    .font(.system(size: 24, weight: .bold, design: .monospaced)).tracking(2)
                                    .foregroundStyle(LP.ink)
                                    .textSelection(.enabled)
                                    .accessibilityLabel(Text("Device code \(inv.code)"))
                                    .accessibilityIdentifier("devices.inviteCode")
                                let left = Int(inv.expiresAt.timeIntervalSince(ctx.date))
                                Text("Valid for \(left / 60):\(String(format: "%02d", left % 60))")
                                    .font(.system(size: 12).monospacedDigit()).foregroundStyle(LP.muted)
                                Text(inv.myDevice
                                     ? "Scan it with the new iPhone, or on the new device pick this Mac and type the code. It gets all your favorites, including Only me ones. Never give it to someone else."
                                     : "Scan it with their iPhone, or on their device pick this Mac and type the code. They join as a new person and see only Team collections.")
                                    .font(.system(size: 12.5)).foregroundStyle(LP.muted)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                        }
                    } else {
                        VStack(alignment: .leading, spacing: 10) {
                            Text("The code expired. Show a new one when you're ready.")
                                .font(.system(size: 13)).foregroundStyle(LP.muted)
                            Button("Show a new code") { Task { await dev.makeInvite(myDevice: inv.myDevice) } }
                                .buttonStyle(.primaryPill)
                        }
                    }
                }
                Divider().overlay(LP.line)
                fallback(dev)
            }
            HStack {
                Spacer()
                Button("Done") { dismiss() }
                    .buttonStyle(.ghostPill)
                    .keyboardShortcut(.defaultAction)
                    .accessibilityIdentifier("devices.inviteDone")
            }
        }
        .padding(20)
        .frame(width: 540)
        .background(LP.surface)
        .tint(LP.primary)
    }

    /// This Mac's code (to pick it in the list on the other device) and its address.
    @ViewBuilder private func fallback(_ dev: DevicesModel) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            if let code = dev.shortCode {
                HStack(spacing: 10) {
                    Text("This Mac's code").font(.system(size: 13, weight: .medium))
                    Text(code)
                        .font(.system(size: 14, weight: .semibold, design: .monospaced))
                        .tracking(3)
                        .padding(.horizontal, 9).padding(.vertical, 3)
                        .background(LP.surface2, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: 6, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
                        .textSelection(.enabled)
                        .accessibilityLabel(Text("Code \(code)"))
                }
            }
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
        }
    }
}
