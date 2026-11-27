import SwiftUI
import LocalPocketKit
import LocalPocketUI

/// "Nearby on this Wi-Fi": devices that can be invited, each with an Invite button.
struct NearbySection: View {
    @Environment(AppModel.self) private var model
    /// Onboarding shows it without the section header.
    var showsHeader = true

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if showsHeader {
                HStack(alignment: .top, spacing: 10) {
                    Image(systemName: "dot.radiowaves.left.and.right")
                        .font(.subheadline.weight(.medium)).foregroundStyle(LP.sky)
                        .frame(width: 28, height: 28)
                        .background(RoundedRectangle(cornerRadius: 7, style: .continuous).fill(LP.sky.opacity(0.10)))
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 1) {
                        Text("Nearby on this Wi-Fi").font(.headline)
                        Text("Invite someone to share Team collections with you. They tap Accept on their device.")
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
                HStack(spacing: 10) {
                    ProgressView().controlSize(.small)
                    Text("Looking for devices… Open FaveShare on the other device, on the same Wi-Fi.")
                        .font(.subheadline).foregroundStyle(LP.muted)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .accessibilityIdentifier("nearby.empty")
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
            Button("Invite") { Task { await model.invite(d) } }
                .buttonStyle(PillButtonStyle(prominent: true))
                .disabled(model.outgoing != nil)
                .accessibilityIdentifier("nearby.invite.\(d.id)")
        }
        .padding(.vertical, 12).padding(.horizontal, 12)
        .background(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).fill(LP.surface))
        .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
        .accessibilityElement(children: .combine)
    }

    private func detail(_ d: NearbyDevice) -> String {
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
                Button("Cancel invitation", role: .cancel) {
                    Task { await model.cancelOutgoing() }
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
        Text(model.outcomeText(o, name: state.answeredName ?? state.model))
            .font(.title3.weight(.semibold)).multilineTextAlignment(.center)
            .accessibilityIdentifier("inviting.result")
        Button("Done") { model.outgoing = nil; dismiss() }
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
                Text("\(invite.fromName) invites you to join their team")
                    .font(.title3.weight(.semibold)).multilineTextAlignment(.center)
                    .accessibilityIdentifier("invite.title")
                if !invite.people.isEmpty {
                    Text("Team: \(ListFormatter.localizedString(byJoining: invite.people))")
                        .font(.subheadline).foregroundStyle(LP.muted).multilineTextAlignment(.center)
                }
                NumberBadge(text: invite.numberText)
                Text("Check that \(invite.fromName) shows the same number. Accept only if it does.")
                    .font(.subheadline).foregroundStyle(LP.muted).multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
                NoteBanner(icon: "lock.fill", text: Text("You'll share only Team collections. Your Only me favorites stay on your devices."), tint: LP.mint)
                if let warning = leaveWarning {
                    NoteBanner(icon: "arrow.triangle.branch", text: Text(warning), tint: LP.tang)
                        .accessibilityIdentifier("invite.leaveWarning")
                }
                VStack(alignment: .leading, spacing: 6) {
                    Text("Your name in the team").font(.subheadline.weight(.semibold))
                    TextField("Your name", text: $name)
                        .padding(.horizontal, 12).frame(minHeight: 44)
                        .background(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).fill(LP.surface2))
                        .overlay(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
                        .submitLabel(.done)
                        .accessibilityIdentifier("invite.name")
                }
                Button { answer(true) } label: {
                    if working { ProgressView() } else { Text("Accept") }
                }
                .buttonStyle(BigButtonStyle())
                .disabled(working)
                .accessibilityIdentifier("invite.accept")
                Button("Decline") { answer(false) }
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
    }

    /// One group at a time: say what accepting leaves behind.
    private var leaveWarning: String? {
        guard let g = model.groupState, g.hasGroup, !g.removedFromGroup else { return nil }
        let others = g.members.filter { !$0.isThisDevice }
        guard !others.isEmpty else { return nil }
        let names = ListFormatter.localizedString(byJoining: others.prefix(3).map(\.name))
        return String(localized: "This iPhone leaves its current group first and stops syncing with \(names). To link your own devices again, use Add my device.")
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
