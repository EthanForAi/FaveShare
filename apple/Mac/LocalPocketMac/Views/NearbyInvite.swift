import SwiftUI
import LocalPocketKit
import LocalPocketUI

/// Devices on this network with an Invite button: "Invite to shared group" (a new person who
/// sees only Team collections) or "Add my device" (another of my devices, everything shared).
struct NearbyCard: View {
    @Environment(AppEnvironment.self) private var env
    /// No group yet: say that inviting makes one.
    var intro: Bool
    /// "Add my device" instead of "Invite to shared group".
    var mine = false

    var body: some View {
        let dev = env.devices
        Card(title: mine ? "Add my device" : "Invite to shared group", padding: 14) {
            Text(mine
                 ? "Link another of your own devices on this network. Click Add, then tap Accept on that device. Everything syncs, including Only me. No password needed."
                 : intro
                 ? "Open FaveShare on their iPhone or Mac, on the same network, and click Invite. They tap Accept there. No password needed."
                 : "Share Team collections with someone on this network. Click Invite; they tap Accept on their device.")
                .font(.system(size: 13)).foregroundStyle(LP.muted)
                .fixedSize(horizontal: false, vertical: true)
            if dev.networkUnavailable {
                Text("Connect to Wi-Fi or Ethernet to see devices nearby.").font(.system(size: 12)).foregroundStyle(LP.muted)
            } else if dev.invitable.isEmpty {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text("Looking for devices… Open FaveShare on the other device, on the same network.")
                        .font(.system(size: 12)).foregroundStyle(LP.muted)
                }
                .accessibilityIdentifier("nearby.empty")
            } else {
                ForEach(dev.invitable) { d in row(d) }
            }
        }
        .task { await dev.reloadNearby() }
    }

    private func row(_ d: NearbyDevice) -> some View {
        HStack(spacing: 12) {
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .fill(LP.surface2)
                .overlay(RoundedRectangle(cornerRadius: 9, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
                .overlay(Image(systemName: d.kind.symbol).font(.system(size: 16)).foregroundStyle(LP.ink))
                .frame(width: 38, height: 38)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(d.model).font(.system(size: 13.5, weight: .semibold))
                Text(detail(d)).font(.system(size: 12)).foregroundStyle(LP.muted)
            }
            Spacer()
            Button(mine ? "Add" : "Invite") { Task { await env.devices.invite(d, mine: mine) } }
                .buttonStyle(.primaryPill)
                .disabled(env.devices.outgoing != nil)
                .accessibilityIdentifier(mine ? "nearby.add.\(d.id)" : "nearby.invite.\(d.id)")
        }
        .padding(10)
        .background(LP.surface2.opacity(0.5), in: RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous))
    }

    private func detail(_ d: NearbyDevice) -> String {
        let code = d.shortCode.map { String(localized: "Code \($0)") }
        let group = d.inOtherGroup ? String(localized: "In another group") : nil
        return [code, group].compactMap { $0 }.joined(separator: " · ")
    }
}

/// The inviting side: the number to compare, then the answer.
struct InvitingSheet: View {
    @Environment(AppEnvironment.self) private var env
    @Environment(\.dismiss) private var dismiss
    let state: DevicesModel.Outgoing

    var body: some View {
        VStack(spacing: 14) {
            if let outcome = state.outcome {
                let ok = outcome == .joined
                Image(systemName: ok ? "checkmark.circle.fill" : "info.circle.fill")
                    .font(.system(size: 40)).foregroundStyle(ok ? LP.mint : LP.tang)
                    .accessibilityHidden(true)
                Text(env.devices.outcomeText(outcome, name: state.answeredName ?? state.model, mine: state.mine))
                    .font(.system(size: 15, weight: .semibold)).multilineTextAlignment(.center)
                    .accessibilityIdentifier("inviting.result")
                Button("Done") { env.devices.outgoing = nil; dismiss() }
                    .buttonStyle(.primaryPill)
                    .keyboardShortcut(.defaultAction)
            } else {
                ProgressView().controlSize(.regular)
                Text("Waiting for \(state.model)…").font(.system(size: 15, weight: .semibold))
                NumberBadge(text: state.invite.numberText)
                Text("Check that \(state.model) shows the same number. If it doesn't, cancel.")
                    .font(.system(size: 13)).foregroundStyle(LP.muted).multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
                Button("Cancel invitation") {
                    Task { await env.devices.cancelOutgoing() }
                    dismiss()
                }
                .buttonStyle(.ghostPill)
                .keyboardShortcut(.cancelAction)
                .accessibilityIdentifier("inviting.cancel")
            }
        }
        .padding(24)
        .frame(width: 380)
        .interactiveDismissDisabled(state.outcome == nil)
    }
}

/// The invited side: who invites, the number, Accept or Decline.
struct InvitePromptSheet: View {
    @Environment(AppEnvironment.self) private var env
    @Environment(\.dismiss) private var dismiss
    let invite: IncomingInvite
    @State private var name = ""
    @State private var working = false

    var body: some View {
        VStack(alignment: .center, spacing: 12) {
            Image(systemName: invite.fromKind.symbol).font(.system(size: 30)).foregroundStyle(LP.primary)
                .accessibilityHidden(true)
            Text(invite.mine ? "\(invite.fromName) wants to add this Mac as one of its own devices"
                             : "\(invite.fromName) invites you to join their shared group")
                .font(.system(size: 16, weight: .semibold)).multilineTextAlignment(.center)
                .accessibilityIdentifier("invite.title")
            if !invite.people.isEmpty && !invite.mine {
                Text("Team: \(ListFormatter.localizedString(byJoining: invite.people))")
                    .font(.system(size: 13)).foregroundStyle(LP.muted)
            }
            NumberBadge(text: invite.numberText)
            Text(invite.mine ? "Check that \(invite.fromName) shows the same number. Accept only if it is your own device and the number matches."
                             : "Check that \(invite.fromName) shows the same number. Accept only if it does.")
                .font(.system(size: 13)).foregroundStyle(LP.muted).multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
            if invite.mine {
                NoteBanner(symbol: "arrow.triangle.2.circlepath", tint: LP.primary,
                           text: Text("Both devices then share all favorites, including Only me."))
            } else {
                NoteBanner(symbol: "lock.fill", tint: LP.mint,
                           text: Text("You'll share only Team collections. Your Only me favorites stay on your devices."))
            }
            if let warning = leaveWarning {
                NoteBanner(symbol: "arrow.triangle.branch", tint: LP.tang, text: Text(warning))
                    .accessibilityIdentifier("invite.leaveWarning")
            }
            if !invite.mine {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Your name in the team").font(.system(size: 12, weight: .semibold))
                    TextField("Your name", text: $name).textFieldStyle(.roundedBorder)
                        .accessibilityIdentifier("invite.name")
                }
            }
            HStack {
                Button("Decline") { answer(false) }
                    .buttonStyle(.ghostPill)
                    .keyboardShortcut(.cancelAction)
                    .accessibilityIdentifier("invite.decline")
                Spacer()
                Button { answer(true) } label: {
                    if working { ProgressView().controlSize(.small) } else { Text("Accept") }
                }
                .buttonStyle(.primaryPill)
                .keyboardShortcut(.defaultAction)
                .accessibilityIdentifier("invite.accept")
            }
            .disabled(working)
        }
        .padding(24)
        .frame(width: 420)
        .interactiveDismissDisabled(working)
        .onAppear { name = env.devices.group.myPersonName ?? "" }
    }

    /// One group at a time: say what accepting leaves behind.
    private var leaveWarning: String? {
        let g = env.devices.group
        guard g.hasGroup, !g.removedFromGroup else { return nil }
        let others = g.members.filter { !$0.isThisDevice }
        guard !others.isEmpty else { return nil }
        let names = ListFormatter.localizedString(byJoining: others.prefix(3).map(\.name))
        return String(localized: "This Mac leaves its current group first and stops syncing with \(names). To link your own devices again, use Add my device.")
    }

    private func answer(_ accept: Bool) {
        working = true
        Task {
            _ = await env.devices.answerInvite(invite, accept: accept, name: name)
            working = false
            dismiss()
        }
    }
}

/// The two digits both screens show.
struct NumberBadge: View {
    let text: String
    var body: some View {
        Text(text)
            .font(.system(size: 44, weight: .bold, design: .rounded).monospacedDigit())
            .tracking(6)
            .foregroundStyle(LP.primary)
            .padding(.horizontal, 22).padding(.vertical, 4)
            .background(LP.primarySoft, in: RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
            .accessibilityLabel(Text("Number \(text)"))
            .accessibilityIdentifier("invite.number")
    }
}
