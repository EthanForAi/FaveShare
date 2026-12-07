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
                 ? "Link another of your own devices on this network. Click Add, then tap Accept on that device. Everything syncs, including Only me."
                 : intro
                 ? "Open FaveShare on their iPhone or Mac, on the same network, and click Invite. They tap Accept there."
                 : "Share Team collections with someone on this network. Click Invite; they tap Accept on their device.")
                .font(.system(size: 13)).foregroundStyle(LP.muted)
                .fixedSize(horizontal: false, vertical: true)
            if dev.networkUnavailable {
                Text("Connect to Wi-Fi or Ethernet to see devices nearby.").font(.system(size: 12)).foregroundStyle(LP.muted)
            } else if dev.invitable.isEmpty {
                // No spinner: discovery keeps running and devices appear here when they come online.
                Text("No new devices nearby. Open FaveShare on the other device, on the same network.")
                    .font(.system(size: 12)).foregroundStyle(LP.muted)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("nearby.empty")
                if mine { GetAppHelp() }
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
            if !mine && d.canAskToJoin {
                // It is in another shared group: this person can ask to join that one instead.
                Button("Ask to join") { ActivityLog.ui("Tapped Ask to join"); Task { await env.devices.askToJoin(d) } }
                    .buttonStyle(.ghostPill)
                    .disabled(busy)
                    .accessibilityIdentifier("nearby.askToJoin.\(d.id)")
            }
            Button(mine ? "Add" : "Invite") { Task { await env.devices.invite(d, mine: mine) } }
                .buttonStyle(.primaryPill)
                .disabled(busy)
                .accessibilityIdentifier(mine ? "nearby.add.\(d.id)" : "nearby.invite.\(d.id)")
        }
        .padding(10)
        .background(LP.surface2.opacity(0.5), in: RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous))
    }

    private var busy: Bool { env.devices.outgoing != nil || env.devices.outgoingJoin != nil }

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
                Button("Done") { ActivityLog.ui("Tapped Done"); env.devices.outgoing = nil; dismiss() }
                    .buttonStyle(.primaryPill)
                    .keyboardShortcut(.defaultAction)
            } else {
                ProgressView().controlSize(.regular)
                Text("Waiting for \(state.model)…").font(.system(size: 15, weight: .semibold))
                NumberBadge(text: state.invite.numberText)
                Text("Check that \(state.model) shows the same number. If it doesn't, cancel.")
                    .font(.system(size: 13)).foregroundStyle(LP.muted).multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
                Button("Cancel invitation") { ActivityLog.ui("Tapped Cancel invitation");
                    Task { await env.devices.cancelOutgoing(state) }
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
                Button("Decline") { ActivityLog.ui("Tapped Decline"); answer(false) }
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

    /// Say what accepting leaves behind.
    private var leaveWarning: String? { DevicesModel.leaveWarning(env.devices.group, mine: invite.mine) }

    private func answer(_ accept: Bool) {
        working = true
        Task {
            _ = await env.devices.answerInvite(invite, accept: accept, name: name)
            working = false
            dismiss()
        }
    }
}

/// First run: nearby devices in a shared group, each with "Ask to join". Someone there taps
/// Accept and this person joins as a new person (all of their devices with it).
struct AskToJoinCard: View {
    @Environment(AppEnvironment.self) private var env
    @State private var name = ""

    var body: some View {
        let dev = env.devices
        Card(title: "Ask to join", padding: 14) {
            Text("Join someone's shared group on this network. Click Ask to join; they tap Accept on their device.")
                .font(.system(size: 13)).foregroundStyle(LP.muted)
                .fixedSize(horizontal: false, vertical: true)
            VStack(alignment: .leading, spacing: 4) {
                Text("Your name in the team").font(.system(size: 12, weight: .semibold))
                TextField("Your name", text: $name).textFieldStyle(.roundedBorder)
                    .accessibilityIdentifier("askJoin.name")
            }
            if dev.networkUnavailable {
                Text("Connect to Wi-Fi or Ethernet to see devices nearby.").font(.system(size: 12)).foregroundStyle(LP.muted)
            } else if dev.joinable.isEmpty {
                Text("No shared group nearby. Open FaveShare on a device in it, on the same network.")
                    .font(.system(size: 12)).foregroundStyle(LP.muted)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("askJoin.empty")
            } else {
                ForEach(dev.joinable) { d in row(d) }
            }
        }
        .task { await dev.reloadNearby() }
        .onAppear { if name.isEmpty { name = dev.group.myPersonName ?? "" } }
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
                if let c = d.shortCode { Text(String(localized: "Code \(c)")).font(.system(size: 12)).foregroundStyle(LP.muted) }
            }
            Spacer()
            let n = name
            Button("Ask to join") { ActivityLog.ui("Tapped Ask to join"); Task { await env.devices.askToJoin(d, name: n) } }
                .buttonStyle(.primaryPill)
                .disabled(env.devices.outgoingJoin != nil || env.devices.outgoing != nil)
                .accessibilityIdentifier("askJoin.ask.\(d.id)")
        }
        .padding(10)
        .background(LP.surface2.opacity(0.5), in: RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous))
    }
}

/// The asking side: the number to compare, then the answer.
struct AskingToJoinSheet: View {
    @Environment(AppEnvironment.self) private var env
    @Environment(\.dismiss) private var dismiss
    let state: DevicesModel.OutgoingJoin

    var body: some View {
        VStack(spacing: 14) {
            if let outcome = state.outcome {
                let ok = outcome == .joined
                Image(systemName: ok ? "checkmark.circle.fill" : "info.circle.fill")
                    .font(.system(size: 40)).foregroundStyle(ok ? LP.mint : LP.tang)
                    .accessibilityHidden(true)
                Text(env.devices.joinOutcomeText(outcome, model: state.model))
                    .font(.system(size: 15, weight: .semibold)).multilineTextAlignment(.center)
                    .accessibilityIdentifier("asking.result")
                Button("Done") { ActivityLog.ui("Tapped Done"); env.devices.outgoingJoin = nil; dismiss() }
                    .buttonStyle(.primaryPill)
                    .keyboardShortcut(.defaultAction)
                    .accessibilityIdentifier("asking.done")
            } else {
                ProgressView().controlSize(.regular)
                Text("Waiting for someone on \(state.model)…").font(.system(size: 15, weight: .semibold))
                    .multilineTextAlignment(.center)
                NumberBadge(text: state.request.numberText)
                Text("Check that \(state.model) shows the same number. If it doesn't, cancel.")
                    .font(.system(size: 13)).foregroundStyle(LP.muted).multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
                Button("Cancel request") { ActivityLog.ui("Tapped Cancel request");
                    Task { await env.devices.cancelOutgoingJoin(state) }
                    dismiss()
                }
                .buttonStyle(.ghostPill)
                .keyboardShortcut(.cancelAction)
                .accessibilityIdentifier("asking.cancel")
            }
        }
        .padding(24)
        .frame(width: 380)
        .interactiveDismissDisabled(state.outcome == nil)
    }
}

/// The member's side: who asks, the number, Accept or Decline.
struct JoinRequestPromptSheet: View {
    @Environment(AppEnvironment.self) private var env
    @Environment(\.dismiss) private var dismiss
    let request: IncomingJoinRequest
    @State private var working = false

    var body: some View {
        VStack(alignment: .center, spacing: 12) {
            Image(systemName: request.fromKind.symbol).font(.system(size: 30)).foregroundStyle(LP.primary)
                .accessibilityHidden(true)
            Text("\(request.fromName) wants to join your shared group")
                .font(.system(size: 16, weight: .semibold)).multilineTextAlignment(.center)
                .accessibilityIdentifier("joinRequest.title")
            NumberBadge(text: request.numberText)
            Text("Check that their device shows the same number. Accept only if it does.")
                .font(.system(size: 13)).foregroundStyle(LP.muted).multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
            NoteBanner(symbol: "lock.fill", tint: LP.mint,
                       text: Text("They'll see only Team collections, never your Only me favorites."))
            HStack {
                Button("Decline") { ActivityLog.ui("Tapped Decline"); answer(false) }
                    .buttonStyle(.ghostPill)
                    .keyboardShortcut(.cancelAction)
                    .accessibilityIdentifier("joinRequest.decline")
                Spacer()
                Button { answer(true) } label: {
                    if working { ProgressView().controlSize(.small) } else { Text("Accept") }
                }
                .buttonStyle(.primaryPill)
                .keyboardShortcut(.defaultAction)
                .accessibilityIdentifier("joinRequest.accept")
            }
            .disabled(working)
        }
        .padding(24)
        .frame(width: 420)
        .interactiveDismissDisabled(working)
    }

    private func answer(_ accept: Bool) {
        working = true
        Task {
            await env.devices.answerJoinRequest(request, accept: accept)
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
