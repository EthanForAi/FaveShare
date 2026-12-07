import SwiftUI
import LocalPocketKit
import LocalPocketUI
import LocalPocketPlatform

/// First launch: welcome → Add my device / Invite to shared group / Ask to join (nearby
/// devices, no password), or "This is my first device" → create a group; also the "This iPhone
/// was removed" state.
struct OnboardingFlow: View {
    let entry: OnboardingEntry
    @Environment(AppModel.self) private var model
    @State private var path: [Step] = []

    enum Step: Hashable {
        case create, getOther, nearby(mine: Bool), askToJoin

        var logName: String {
            switch self {
            case .create: return "create group"
            case .getOther: return "group created (get it on the other device)"
            case .nearby(let mine): return mine ? "nearby (my device)" : "nearby (shared group)"
            case .askToJoin: return "ask to join"
            }
        }
    }

    var body: some View {
        NavigationStack(path: $path) {
            Group {
                switch entry {
                case .welcome: WelcomeStep(path: $path)
                case .removed: WelcomeStep(path: $path, removedNotice: true)
                }
            }
            .toolbar(.hidden, for: .navigationBar)
            .navigationDestination(for: Step.self) { step in
                Group {
                    switch step {
                    case .create: CreateGroupStep(path: $path)
                    case .getOther: GetOtherDeviceStep()
                    case .nearby(let mine): NearbyStep(mine: mine)
                    case .askToJoin: AskToJoinStep()
                    }
                }
                .navigationBarBackButtonHidden(step == .getOther)
                .logScreen("onboarding step \(step.logName)")
            }
        }
        .tint(LP.primary)
    }
}

/// Shared page frame: content top, actions bottom.
struct StepPage<Content: View, Actions: View>: View {
    @ViewBuilder var content: Content
    @ViewBuilder var actions: Actions

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) { content }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 24)
                    .padding(.top, 28)
                    .padding(.bottom, 24)
                    .tapToHideKeyboard()
            }
            .scrollBounceBehavior(.basedOnSize)
            .keyboardDismissal()
            VStack(spacing: 8) { actions }
                .padding(.horizontal, 24)
                .padding(.bottom, 16)
        }
        .background(LP.bg.ignoresSafeArea())
    }
}

struct Headline: View {
    let text: LocalizedStringKey
    var body: some View {
        Text(text).font(.lpDisplay(.largeTitle, weight: .bold)).foregroundStyle(LP.ink)
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityAddTraits(.isHeader)
    }
}

struct Lead: View {
    let text: LocalizedStringResource
    var body: some View {
        // A plain string: a localized Text brings its own language, which wins over typesettingLanguage.
        Text(verbatim: String(localized: text)).font(.body).foregroundStyle(LP.muted)
            // German: SwiftUI measures the height with hyphenation but may draw without it, which cut off
            // the last words ("… auch „Nur ich“" on Add my device). Without hyphenation both agree.
            .typesettingLanguage(Locale.Language(identifier: "en"), isEnabled: Bundle.main.preferredLocalizations.first == "de")
            .fixedSize(horizontal: false, vertical: true)
    }
}

// MARK: Steps

struct WelcomeStep: View {
    @Binding var path: [OnboardingFlow.Step]
    /// After this iPhone was removed from its group: the same start screen, with a short note.
    var removedNotice = false
    @Environment(AppModel.self) private var model
    @State private var appeared = false

    var body: some View {
        StepPage {
            if removedNotice {
                NoteBanner(icon: "person.crop.circle.badge.xmark",
                           text: Text("This iPhone was removed from its group. Favorites saved here stay on this iPhone."), tint: LP.tang)
                    .padding(.top, 8)
                    .accessibilityIdentifier("onboarding.removedNotice")
            }
            LogoMark(size: 64)
                .opacity(appeared ? 1 : 0)
                .offset(y: appeared ? 0 : 8)
                .padding(.top, removedNotice ? 4 : 30)
            Headline(text: "Your favorites on your Mac and iPhone")
            Lead(text: "Save the text, photos and files you reuse. They sync over your own Wi-Fi. No account, no cloud.")
            VStack(alignment: .leading, spacing: 12) {
                feature("star.fill", LP.sun, "Keep what you reuse, in collections")
                feature("wifi", LP.mint, "Syncs device to device, encrypted")
                feature("square.and.arrow.up.fill", LP.primary, "Share to WeChat, WhatsApp, Mail in two taps")
            }
            .padding(.top, 8)
            TrustFootnote().padding(.top, 6)
        } actions: {
            Button { ActivityLog.ui("Onboarding: tapped Add my device"); if model.requirePaid() { path.append(.nearby(mine: true)) } } label: { Label("Add my device", systemImage: "iphone.and.arrow.forward") }
                .buttonStyle(BigButtonStyle())
                .accessibilityIdentifier("onboarding.addMine")
            Button { ActivityLog.ui("Onboarding: tapped Invite to shared group"); if model.requirePaid() { path.append(.nearby(mine: false)) } } label: { Label("Invite to shared group", systemImage: "person.badge.plus") }
                .buttonStyle(BigButtonStyle(kind: .ghost))
                .accessibilityIdentifier("onboarding.nearby")
            Button { ActivityLog.ui("Onboarding: tapped Ask to join"); if model.requirePaid() { path.append(.askToJoin) } } label: { Label("Ask to join", systemImage: "hand.wave") }
                .buttonStyle(BigButtonStyle(kind: .ghost))
                .accessibilityIdentifier("onboarding.askToJoin")
            Button("This is my first device") { ActivityLog.ui("Onboarding: tapped This is my first device"); path.append(.create) }
                .font(.subheadline.weight(.semibold))
                .frame(minHeight: 44)
                .accessibilityIdentifier("onboarding.firstDevice")
        }
        .onAppear { withAnimation(.easeOut(duration: 0.4).delay(0.1)) { appeared = true } }
    }

    private func feature(_ icon: String, _ tint: Color, _ text: LocalizedStringKey) -> some View {
        HStack(spacing: 12) {
            Image(systemName: icon).font(.body.weight(.medium)).foregroundStyle(tint)
                .frame(width: 34, height: 34)
                .background(RoundedRectangle(cornerRadius: 9, style: .continuous).fill(LP.surface))
                .overlay(RoundedRectangle(cornerRadius: 9, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
                .accessibilityHidden(true)
            Text(text).font(.subheadline.weight(.medium)).foregroundStyle(LP.ink)
        }
    }
}

/// Invite a device on this Wi-Fi without making a group first: one is made when it accepts.
struct NearbyStep: View {
    /// "Add my device" (else "Invite to shared group").
    var mine = false
    var body: some View {
        StepPage {
            Headline(text: mine ? "Add my device" : "Invite to shared group")
            Lead(text: mine ? "Open FaveShare on your other iPhone or Mac, on the same Wi-Fi. Tap Add, check that both screens show the same number, and tap Accept there. Everything syncs, including Only me."
                            : "Open FaveShare on their iPhone or Mac, on the same Wi-Fi. Tap Invite, check that both screens show the same number, and they tap Accept.")
            NearbySection(mine: mine, showsHeader: false)
            TrustFootnote().padding(.top, 6)
        } actions: {
            EmptyView()
        }
    }
}

/// Ask to join someone's shared group on this Wi-Fi: type your name, tap Ask to join.
struct AskToJoinStep: View {
    @Environment(AppModel.self) private var model
    @State private var name = ""

    var body: some View {
        StepPage {
            Headline(text: "Ask to join")
            Lead(text: "Join someone's shared group on this Wi-Fi. Tap Ask to join, check that both screens show the same number, and they tap Accept.")
            VStack(alignment: .leading, spacing: 6) {
                Text("Your name in the team").font(.subheadline.weight(.semibold))
                TextField("Your name", text: $name)
                    .padding(12)
                    .background(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).fill(LP.surface2))
                    .submitLabel(.done)
                    .accessibilityIdentifier("askJoin.name")
            }
            AskToJoinList(name: name)
            TrustFootnote().padding(.top, 6)
        } actions: {
            EmptyView()
        }
    }
}

/// Manual fallback for networks that block Bonjour (architecture §8.5): connect to a device
/// already in the group by address (Devices). It never lets a new device join.
struct ManualAddressSheet: View {
    let onDone: (PeerEndpoint) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var host = ""
    @State private var port = "47600"
    @State private var error: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Enter the device's address").font(.lpDisplay(.title3, weight: .semibold))
            Text("On your Mac, open FaveShare > Devices. The address looks like 192.168.1.20:47600.")
                .font(.subheadline).foregroundStyle(LP.muted)
            HStack(spacing: 10) {
                TextField("192.168.1.20", text: $host)
                    .keyboardType(.numbersAndPunctuation).textInputAutocapitalization(.never).autocorrectionDisabled()
                    .padding(12).background(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).fill(LP.surface2))
                    .accessibilityLabel("Address")
                TextField("Port", text: $port)
                    .keyboardType(.numberPad).frame(width: 90)
                    .padding(12).background(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).fill(LP.surface2))
                    .accessibilityLabel("Port")
            }
            if let error { Text(error).font(.subheadline.weight(.semibold)).foregroundStyle(LP.danger) }
            Spacer(minLength: 0)
            Button("Continue") { ActivityLog.ui("Onboarding: tapped Continue"); submit() }.buttonStyle(BigButtonStyle())
        }
        .padding(22)
        .presentationDetents([.medium])
        .presentationCornerRadius(28)
        .presentationBackground(LP.surface)
    }

    private func submit() {
        guard let e = parse(host) else { error = String(localized: "Check the address and port."); return }
        dismiss()
        onDone(e)
    }

    /// Accepts "host", "host:port" or "[v6]:port".
    func parse(_ raw: String) -> PeerEndpoint? {
        var h = raw.trimmingCharacters(in: .whitespaces)
        var p = UInt16(port.trimmingCharacters(in: .whitespaces))
        if h.hasPrefix("["), let close = h.firstIndex(of: "]") {
            let rest = h[h.index(after: close)...]
            if rest.hasPrefix(":") { p = UInt16(rest.dropFirst()) }
            h = String(h[h.index(after: h.startIndex)..<close])
        } else if h.filter({ $0 == ":" }).count == 1, let i = h.lastIndex(of: ":") {
            p = UInt16(h[h.index(after: i)...])
            h = String(h[..<i])
        }
        guard !h.isEmpty, !h.contains(" "), let p, p > 0 else { return nil }
        return PeerEndpoint(host: h, port: p, name: String(localized: "Mac"), kind: .mac, shortCode: nil, groupTag: nil)
    }
}

struct CreateGroupStep: View {
    @Binding var path: [OnboardingFlow.Step]
    @Environment(AppModel.self) private var model
    @State private var name = ""
    @State private var error: String?
    @State private var busy = false

    var body: some View {
        StepPage {
            LogoMark(size: 56).padding(.top, 20)
            Headline(text: "Create your sync group")
            Lead(text: "Then add your other devices and invite family from Devices.")
            VStack(alignment: .leading, spacing: 6) {
                Text("Your name (optional, for a team)").font(.subheadline.weight(.semibold))
                TextField("As teammates will see it", text: $name)
                    .padding(12)
                    .background(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).fill(LP.surface2))
                    .accessibilityIdentifier("onboarding.createName")
            }
            if let error { Text(error).font(.subheadline.weight(.semibold)).foregroundStyle(LP.danger) }
        } actions: {
            Button("Create group") { ActivityLog.ui("Tapped Create group");
                busy = true
                Task {
                    defer { busy = false }
                    if let e = await model.createGroup(personName: name) { error = e } else { path.append(.getOther) }
                }
            }
            .buttonStyle(BigButtonStyle())
            .disabled(busy)
            .accessibilityIdentifier("onboarding.create")
        }
    }
}

/// The group exists: now FaveShare on the other device. An address to type there, or send the link.
struct GetOtherDeviceStep: View {
    @Environment(AppModel.self) private var model
    /// The link was sent, so leaving is "Done", not "Skip".
    @State private var sent = false

    var body: some View {
        StepPage {
            Label("Your group is ready", systemImage: "checkmark.circle.fill")
                .font(.subheadline.weight(.semibold)).foregroundStyle(LP.mint)
                .accessibilityIdentifier("onboarding.ready")
            Headline(text: "Get FaveShare on your other device")
            Lead(text: "Save it on one, find it on the other.")
            HStack(spacing: 14) {
                Image(systemName: "iphone")
                Image(systemName: "arrow.left.arrow.right").font(.title3.weight(.semibold)).foregroundStyle(LP.muted)
                Image(systemName: "laptopcomputer")
            }
            .font(.system(size: 52, weight: .light)).foregroundStyle(LP.primary)
            .frame(maxWidth: .infinity).padding(.vertical, 4)
            .accessibilityHidden(true)
            Card {
                GetAppAddress()
                Divider()
                Text("Install FaveShare and open it on the same Wi-Fi.")
                Text("Then add it here: Devices › Add my device.")
            }
            .font(.subheadline)
        } actions: {
            Button { SendAppLink.present(); sent = true } label: { Label("Send link", systemImage: "square.and.arrow.up") }
                .buttonStyle(BigButtonStyle())
                .accessibilityIdentifier("getApp.send")
            Button(sent ? "Done" : "Skip") { ActivityLog.ui("Onboarding: tapped \(sent ? "Done" : "Skip")"); Task { await model.finishOnboarding() } }
                .buttonStyle(BigButtonStyle(kind: .ghost))
                .accessibilityIdentifier("onboarding.open")
        }
        .task { await model.reloadGroup() }
    }
}

extension AppModel {
    func finishOnboarding() async {
        onboarding = nil
        tab = .favorites
        favoritesPath = []
        await reloadAll()
        libraryVersion += 1
        await coordinator.refreshAdvertisement()
        await syncNow()
    }
}
