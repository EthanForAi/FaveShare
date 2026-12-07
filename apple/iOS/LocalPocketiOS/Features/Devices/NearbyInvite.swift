import SwiftUI
import LocalPocketKit
import LocalPocketUI

/// Devices on this Wi-Fi with an Invite button: "Invite to shared group" (a new person who sees
/// only Team collections) or "Add my device" (another of my devices, everything shared).
struct NearbySection: View {
    @Environment(AppModel.self) private var model
    /// "Add my device" instead of "Invite to shared group".
    var mine = false
    /// Onboarding shows it without the section header.
    var showsHeader = true

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if showsHeader {
                HStack(alignment: .top, spacing: 10) {
                    Image(systemName: mine ? "iphone.and.arrow.forward" : "person.badge.plus")
                        .font(.subheadline.weight(.medium)).foregroundStyle(mine ? LP.primary : LP.sky)
                        .frame(width: 28, height: 28)
                        .background(RoundedRectangle(cornerRadius: 7, style: .continuous).fill((mine ? LP.primary : LP.sky).opacity(0.10)))
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 1) {
                        Text(mine ? "Add my device" : "Invite to shared group").font(.headline)
                        Text(mine ? "Link another of your own devices on this Wi-Fi. Tap Add, then Accept on that device. Everything syncs, including Only me."
                                  : "Invite someone on this Wi-Fi to share Team collections. They tap Accept on their device.")
                            .font(.footnote).foregroundStyle(LP.muted)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .padding(.top, 8)
                .accessibilityElement(children: .combine)
                .accessibilityAddTraits(.isHeader)
            }
            if !model.coordinator.networkAllowed {
                Text("Connect to Wi-Fi to see devices nearby.").font(.subheadline).foregroundStyle(LP.muted)
            } else if model.nearby.isEmpty {
                // No spinner: discovery keeps running and devices appear here when they come online.
                Text("No new devices nearby. Open FaveShare on the other device, on the same Wi-Fi.")
                    .font(.subheadline).foregroundStyle(LP.muted)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("nearby.empty")
                if mine { GetAppHelp() }
            } else {
                ForEach(model.nearby) { d in row(d) }
            }
        }
        .task { await model.reloadNearby() }
    }

    private func row(_ d: NearbyDevice) -> some View {
        HStack(spacing: 12) {
            DeviceTile(kind: d.kind, tint: LP.ink)
            VStack(alignment: .leading, spacing: 2) {
                Text(d.model).font(.body.weight(.semibold))
                Text(detail(d)).font(.subheadline).foregroundStyle(LP.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            VStack(alignment: .trailing, spacing: 6) {
                Button(mine ? "Add" : "Invite") { Task { await model.invite(d, mine: mine) } }
                    .buttonStyle(PillButtonStyle(prominent: true))
                    .disabled(busy)
                    .accessibilityIdentifier(mine ? "nearby.add.\(d.id)" : "nearby.invite.\(d.id)")
                if !mine && d.canAskToJoin {
                    // It is in another shared group: this person can ask to join that one instead.
                    Button("Ask to join") { ActivityLog.ui("Tapped Ask to join"); Task { await model.askToJoin(d) } }
                        .buttonStyle(PillButtonStyle())
                        .disabled(busy)
                        .accessibilityIdentifier("nearby.askToJoin.\(d.id)")
                }
            }
        }
        .padding(.vertical, 12).padding(.horizontal, 12)
        .background(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).fill(LP.surface))
        .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
        .accessibilityElement(children: .contain)
    }

    private var busy: Bool { model.outgoing != nil || model.outgoingJoin != nil }

    func detail(_ d: NearbyDevice) -> String {
        let code = d.shortCode.map { String(localized: "Code \($0)") }
        let group = d.inOtherGroup ? String(localized: "In another group") : nil
        return [code, group].compactMap { $0 }.joined(separator: " · ")
    }
}

/// The inviting side: the number to compare, then the answer.
struct InvitingSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let state: AppModel.Outgoing

    var body: some View {
        VStack(spacing: 18) {
            Capsule().fill(LP.line).frame(width: 36, height: 5).padding(.top, 8).accessibilityHidden(true)
            if let outcome = state.outcome {
                result(outcome)
            } else {
                Radar(icon: "dot.radiowaves.left.and.right", tint: LP.primary, animating: true)
                    .scaleEffect(0.8).frame(width: 72, height: 72)
                Text("Waiting for \(state.model)…").font(.title3.weight(.semibold)).multilineTextAlignment(.center)
                NumberBadge(text: state.invite.numberText)
                Text("Check that \(state.model) shows the same number. If it doesn't, cancel.")
                    .font(.subheadline).foregroundStyle(LP.muted).multilineTextAlignment(.center)
                Button("Cancel invitation", role: .cancel) { ActivityLog.ui("Tapped Cancel invitation");
                    let shown = state
                    Task { await model.cancelOutgoing(shown) }
                    dismiss()
                }
                .buttonStyle(BigButtonStyle(kind: .ghost))
                .accessibilityIdentifier("inviting.cancel")
            }
        }
        .padding(22)
        .presentationDetents([.medium])
        .presentationCornerRadius(28)
        .presentationBackground(LP.surface)
        .interactiveDismissDisabled(state.outcome == nil)
    }

    @ViewBuilder private func result(_ o: InviteOutcome) -> some View {
        let ok = o == .joined
        Image(systemName: ok ? "checkmark.circle.fill" : "info.circle.fill")
            .font(.system(size: 48)).foregroundStyle(ok ? LP.mint : LP.tang)
            .accessibilityHidden(true)
        Text(model.outcomeText(o, name: state.answeredName ?? state.model, mine: state.mine))
            .font(.title3.weight(.semibold)).multilineTextAlignment(.center)
            .accessibilityIdentifier("inviting.result")
        Button("Done") { ActivityLog.ui("Tapped Done"); model.outgoing = nil; dismiss() }
            .buttonStyle(BigButtonStyle())
            .accessibilityIdentifier("inviting.done")
    }
}

/// The invited side: who invites, the number, Accept or Decline.
struct InvitePromptSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let invite: IncomingInvite
    @State private var name = ""
    @State private var working = false

    var body: some View {
        ScrollView {
            VStack(spacing: 16) {
                Capsule().fill(LP.line).frame(width: 36, height: 5).padding(.top, 8).accessibilityHidden(true)
                DeviceTile(kind: invite.fromKind, tint: LP.primary).scaleEffect(1.3).padding(.top, 6)
                Text(invite.mine ? "\(invite.fromName) wants to add this iPhone as one of its own devices"
                                 : "\(invite.fromName) invites you to join their shared group")
                    .font(.title3.weight(.semibold)).multilineTextAlignment(.center)
                    .accessibilityIdentifier("invite.title")
                if !invite.people.isEmpty && !invite.mine {
                    Text("Team: \(ListFormatter.localizedString(byJoining: invite.people))")
                        .font(.subheadline).foregroundStyle(LP.muted).multilineTextAlignment(.center)
                }
                NumberBadge(text: invite.numberText)
                Text(invite.mine ? "Check that \(invite.fromName) shows the same number. Accept only if it is your own device and the number matches."
                                 : "Check that \(invite.fromName) shows the same number. Accept only if it does.")
                    .font(.subheadline).foregroundStyle(LP.muted).multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
                if invite.mine {
                    NoteBanner(icon: "arrow.triangle.2.circlepath", text: Text("Both devices then share all favorites, including Only me."), tint: LP.primary)
                } else {
                    NoteBanner(icon: "lock.fill", text: Text("You'll share only Team collections. Your Only me favorites stay on your devices."), tint: LP.mint)
                }
                if let warning = leaveWarning {
                    NoteBanner(icon: "arrow.triangle.branch", text: Text(warning), tint: LP.tang)
                        .accessibilityIdentifier("invite.leaveWarning")
                }
                if !invite.mine {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Your name in the team").font(.subheadline.weight(.semibold))
                    TextField("Your name", text: $name)
                        .padding(.horizontal, 12).frame(minHeight: 44)
                        .background(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).fill(LP.surface2))
                        .overlay(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
                        .submitLabel(.done)
                        .accessibilityIdentifier("invite.name")
                }
                }
                Button { answer(true) } label: {
                    if working { ProgressView() } else { Text("Accept") }
                }
                .buttonStyle(BigButtonStyle())
                .disabled(working)
                .accessibilityIdentifier("invite.accept")
                Button("Decline") { ActivityLog.ui("Tapped Decline"); answer(false) }
                    .font(.subheadline.weight(.semibold)).frame(minHeight: 44)
                    .disabled(working)
                    .accessibilityIdentifier("invite.decline")
            }
            .padding(22)
        }
        .presentationDetents([.large])
        .presentationCornerRadius(28)
        .presentationBackground(LP.surface)
        .interactiveDismissDisabled(working)
        .onAppear { name = model.groupState?.myPersonName ?? "" }
        // Accept without a subscription opens the paywall; it has to come from this sheet, since the
        // root can't present a second sheet while this one is up.
        .modifier(PaywallPresenter())
    }

    private var leaveWarning: String? { Self.leaveWarning(model.groupState, mine: invite.mine) }

    /// What accepting means for my other devices, or nil when there is nothing to say. "Add my
    /// device" (`mine`): this iPhone becomes the inviter's device and my other devices come along
    /// (any number of devices can be linked); a shared group my person is in is left. A
    /// shared-group invitation: My devices stay linked (and join too); only a shared group my
    /// person is already in is left, so the warning names the other people's devices there.
    static func leaveWarning(_ g: GroupState?, mine: Bool) -> String? {
        guard let g, g.hasGroup, !g.removedFromGroup else { return nil }
        let me = g.myPersonId ?? ""
        let teammates = g.inShared ? g.members.filter { !$0.isThisDevice && ($0.personId ?? me) != me } : []
        let leaving = teammates.isEmpty ? nil : String(localized: "You leave your current shared group and stop syncing with \(ListFormatter.localizedString(byJoining: teammates.prefix(3).map(\.name))). Your own devices stay linked.")
        guard mine else { return leaving }
        // "Add my device": my other devices come along (any number of devices can be linked).
        let own = g.members.filter { !$0.isThisDevice && ($0.personId ?? me) == me }
        let along = own.isEmpty ? nil : String(localized: "Your other devices come along: \(ListFormatter.localizedString(byJoining: own.prefix(3).map(\.name))). All your devices stay linked.")
        let parts = [along, leaving].compactMap { $0 }
        return parts.isEmpty ? nil : parts.joined(separator: " ")
    }

    private func answer(_ accept: Bool) {
        if accept && !model.requirePaid() { return }
        working = true
        Task {
            let ok = await model.answerInvite(invite, accept: accept, name: name)
            working = false
            if ok || !accept { dismiss() }
        }
    }
}

/// The two digits both screens show.
struct NumberBadge: View {
    let text: String
    var body: some View {
        Text(text)
            .font(.system(size: 52, weight: .bold, design: .rounded).monospacedDigit())
            .tracking(6)
            .foregroundStyle(LP.primary)
            .padding(.horizontal, 26).padding(.vertical, 6)
            .background(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).fill(LP.primarySoft))
            .accessibilityLabel(Text("Number \(text)"))
            .accessibilityIdentifier("invite.number")
    }
}

/// "Add my device": the nearby list in "my device" mode.
struct AddMineSheet: View {
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                NearbySection(mine: true)
                Button("Done") { ActivityLog.ui("Tapped Done"); dismiss() }.buttonStyle(BigButtonStyle())
            }
            .padding(22)
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        .presentationCornerRadius(28)
        .presentationBackground(LP.surface)
    }
}

/// Nearby devices in a shared group, each with "Ask to join" (first run). Someone there taps
/// Accept and this person joins as a new person, with all of their devices.
struct AskToJoinList: View {
    @Environment(AppModel.self) private var model
    /// The name to join with.
    let name: String

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if !model.coordinator.networkAllowed {
                Text("Connect to Wi-Fi to see devices nearby.").font(.subheadline).foregroundStyle(LP.muted)
            } else if model.joinable.isEmpty {
                Text("No shared group nearby. Open FaveShare on a device in it, on the same Wi-Fi.")
                    .font(.subheadline).foregroundStyle(LP.muted)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("askJoin.empty")
            } else {
                ForEach(model.joinable) { d in
                    HStack(spacing: 12) {
                        DeviceTile(kind: d.kind, tint: LP.ink)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(d.model).font(.body.weight(.semibold))
                            if let c = d.shortCode { Text(String(localized: "Code \(c)")).font(.subheadline).foregroundStyle(LP.muted) }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        Button("Ask to join") { ActivityLog.ui("Tapped Ask to join"); Task { await model.askToJoin(d, name: name) } }
                            .buttonStyle(PillButtonStyle(prominent: true))
                            .disabled(model.outgoingJoin != nil || model.outgoing != nil)
                            .accessibilityIdentifier("askJoin.ask.\(d.id)")
                    }
                    .padding(12)
                    .background(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).fill(LP.surface))
                    .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
                }
            }
        }
        .task { await model.reloadNearby() }
    }
}

/// The asking side: the number to compare, then the answer.
struct AskingToJoinSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let state: AppModel.OutgoingJoin

    var body: some View {
        VStack(spacing: 18) {
            Capsule().fill(LP.line).frame(width: 36, height: 5).padding(.top, 8).accessibilityHidden(true)
            if let o = state.outcome {
                let ok = o == .joined
                Image(systemName: ok ? "checkmark.circle.fill" : "info.circle.fill")
                    .font(.system(size: 48)).foregroundStyle(ok ? LP.mint : LP.tang)
                    .accessibilityHidden(true)
                Text(model.joinOutcomeText(o, model: state.model))
                    .font(.title3.weight(.semibold)).multilineTextAlignment(.center)
                    .accessibilityIdentifier("asking.result")
                Button("Done") { ActivityLog.ui("Tapped Done"); model.outgoingJoin = nil; dismiss() }
                    .buttonStyle(BigButtonStyle())
                    .accessibilityIdentifier("asking.done")
            } else {
                Radar(icon: "dot.radiowaves.left.and.right", tint: LP.primary, animating: true)
                    .scaleEffect(0.8).frame(width: 72, height: 72)
                Text("Waiting for someone on \(state.model)…").font(.title3.weight(.semibold)).multilineTextAlignment(.center)
                NumberBadge(text: state.request.numberText)
                Text("Check that \(state.model) shows the same number. If it doesn't, cancel.")
                    .font(.subheadline).foregroundStyle(LP.muted).multilineTextAlignment(.center)
                Button("Cancel request", role: .cancel) { ActivityLog.ui("Tapped Cancel request");
                    let shown = state
                    Task { await model.cancelOutgoingJoin(shown) }
                    dismiss()
                }
                .buttonStyle(BigButtonStyle(kind: .ghost))
                .accessibilityIdentifier("asking.cancel")
            }
        }
        .padding(22)
        .presentationDetents([.medium])
        .presentationCornerRadius(28)
        .presentationBackground(LP.surface)
        .interactiveDismissDisabled(state.outcome == nil)
    }
}

/// The member's side: who asks, the number, Accept or Decline.
struct JoinRequestPromptSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let request: IncomingJoinRequest
    @State private var working = false

    var body: some View {
        VStack(spacing: 16) {
            Capsule().fill(LP.line).frame(width: 36, height: 5).padding(.top, 8).accessibilityHidden(true)
            DeviceTile(kind: request.fromKind, tint: LP.primary).scaleEffect(1.3).padding(.top, 6)
            Text("\(request.fromName) wants to join your shared group")
                .font(.title3.weight(.semibold)).multilineTextAlignment(.center)
                .accessibilityIdentifier("joinRequest.title")
            NumberBadge(text: request.numberText)
            Text("Check that their device shows the same number. Accept only if it does.")
                .font(.subheadline).foregroundStyle(LP.muted).multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
            NoteBanner(icon: "lock.fill", text: Text("They'll see only Team collections, never your Only me favorites."), tint: LP.mint)
            Button { answer(true) } label: {
                if working { ProgressView() } else { Text("Accept") }
            }
            .buttonStyle(BigButtonStyle())
            .disabled(working)
            .accessibilityIdentifier("joinRequest.accept")
            Button("Decline") { ActivityLog.ui("Tapped Decline"); answer(false) }
                .font(.subheadline.weight(.semibold)).frame(minHeight: 44)
                .disabled(working)
                .accessibilityIdentifier("joinRequest.decline")
        }
        .padding(22)
        .presentationDetents([.large])
        .presentationCornerRadius(28)
        .presentationBackground(LP.surface)
        .interactiveDismissDisabled(working)
        .modifier(PaywallPresenter())
    }

    private func answer(_ accept: Bool) {
        working = true
        Task {
            let ok = await model.answerJoinRequest(request, accept: accept)
            working = false
            if ok || !accept { dismiss() }
        }
    }
}
