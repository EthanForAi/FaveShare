import SwiftUI
import LocalPocketKit
import LocalPocketUI
import LocalPocketPlatform

/// First launch: welcome → local network → finding your Mac → password → "You are in".
/// Also "This is my first device" → create a group, and the "This iPhone was removed" state.
struct OnboardingFlow: View {
    let entry: OnboardingEntry
    @Environment(AppModel.self) private var model
    @State private var path: [Step] = []

    enum Step: Hashable {
        case localNetwork, find, password(PeerEndpoint), create, joined(created: Bool)
    }

    var body: some View {
        NavigationStack(path: $path) {
            Group {
                switch entry {
                case .welcome: WelcomeStep(path: $path)
                case .removed: RemovedStep(path: $path)
                }
            }
            .toolbar(.hidden, for: .navigationBar)
            .navigationDestination(for: Step.self) { step in
                Group {
                    switch step {
                    case .localNetwork: LocalNetworkStep(path: $path)
                    case .find: FindMacStep(path: $path)
                    case .password(let e): PasswordStep(endpoint: e, path: $path)
                    case .create: CreateGroupStep(path: $path)
                    case .joined(let created): JoinedStep(created: created)
                    }
                }
                .navigationBarBackButtonHidden(step.isJoined)
            }
        }
        .tint(LP.primary)
    }
}

private extension OnboardingFlow.Step {
    var isJoined: Bool { if case .joined = self { return true } else { return false } }
}

/// Shared page frame: content top, actions bottom.
private struct StepPage<Content: View, Actions: View>: View {
    @ViewBuilder var content: Content
    @ViewBuilder var actions: Actions

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) { content }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 24)
                    .padding(.top, 28)
            }
            .scrollBounceBehavior(.basedOnSize)
            VStack(spacing: 8) { actions }
                .padding(.horizontal, 24)
                .padding(.bottom, 16)
        }
        .background(LP.bg.ignoresSafeArea())
    }
}

private struct Headline: View {
    let text: LocalizedStringKey
    var body: some View {
        Text(text).font(.lpDisplay(.largeTitle, weight: .heavy)).foregroundStyle(LP.ink)
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityAddTraits(.isHeader)
    }
}

private struct Lead: View {
    let text: LocalizedStringKey
    var body: some View {
        Text(text).font(.body).foregroundStyle(LP.muted).fixedSize(horizontal: false, vertical: true)
    }
}

// MARK: Steps

struct WelcomeStep: View {
    @Binding var path: [OnboardingFlow.Step]
    @Environment(AppModel.self) private var model
    @State private var appeared = false

    var body: some View {
        StepPage {
            LogoMark(size: 72)
                .scaleEffect(appeared ? 1 : 0.5)
                .rotationEffect(.degrees(appeared ? 0 : -30))
                .padding(.top, 30)
            Headline(text: "Your favorites on your Mac and iPhone")
            Lead(text: "Save the text, photos and files you reuse. They sync over your own Wi-Fi. No account, no cloud.")
            VStack(alignment: .leading, spacing: 12) {
                feature("star.fill", LP.sun, "Keep what you reuse, in collections")
                feature("wifi", LP.mint, "Syncs device to device, encrypted")
                feature("square.and.arrow.up.fill", LP.primary, "Share to WeChat, WhatsApp, Mail in two taps")
            }
            .padding(.top, 8)
        } actions: {
            Button("Find my Mac") { if model.requirePaid() { path.append(.localNetwork) } }
                .buttonStyle(BigButtonStyle())
                .accessibilityIdentifier("onboarding.findMac")
            Button("This is my first device") { path.append(.create) }
                .font(.subheadline.weight(.semibold))
                .frame(minHeight: 44)
                .accessibilityIdentifier("onboarding.firstDevice")
        }
        .onAppear { withAnimation(LP.pop.delay(0.1)) { appeared = true } }
    }

    private func feature(_ icon: String, _ tint: Color, _ text: LocalizedStringKey) -> some View {
        HStack(spacing: 12) {
            Image(systemName: icon).font(.headline).foregroundStyle(tint)
                .frame(width: 36, height: 36).background(RoundedRectangle(cornerRadius: 11, style: .continuous).fill(tint.opacity(0.16)))
            Text(text).font(.subheadline.weight(.medium)).foregroundStyle(LP.ink)
        }
    }
}

struct RemovedStep: View {
    @Binding var path: [OnboardingFlow.Step]
    @Environment(AppModel.self) private var model

    var body: some View {
        StepPage {
            LogoMark(size: 72).saturation(0.2).padding(.top, 30)
            Headline(text: "This iPhone was removed")
            Lead(text: "Your Mac stopped syncing with it. Favorites already saved here stay on this phone.")
            NoteBanner(icon: "lock.fill", text: Text("To join again you need the group's current password."), tint: LP.tang)
        } actions: {
            Button("Join again") { if model.requirePaid() { path.append(.localNetwork) } }.buttonStyle(BigButtonStyle())
            Button("Keep using offline") { model.onboarding = nil }
                .font(.subheadline.weight(.semibold)).frame(minHeight: 44)
        }
    }
}

struct LocalNetworkStep: View {
    @Binding var path: [OnboardingFlow.Step]

    var body: some View {
        StepPage {
            Radar(icon: "network", tint: LP.sky).padding(.top, 20)
            Headline(text: "Let FaveShare see your Mac")
            Lead(text: "iPhone asks once to let FaveShare find devices on your network. Choose Allow. Nothing goes to the internet.")
            Card {
                Label("Only devices on this Wi-Fi", systemImage: "house.fill").font(.subheadline.weight(.semibold))
                Label("Encrypted, device to device", systemImage: "lock.fill").font(.subheadline.weight(.semibold))
                Label("Never over mobile data", systemImage: "antenna.radiowaves.left.and.right.slash").font(.subheadline.weight(.semibold))
            }
            .foregroundStyle(LP.ink)
        } actions: {
            Button("Continue") { path.append(.find) }
                .buttonStyle(BigButtonStyle())
                .accessibilityIdentifier("onboarding.continue")
        }
    }
}

struct FindMacStep: View {
    @Binding var path: [OnboardingFlow.Step]
    @Environment(AppModel.self) private var model
    @State private var demoShown = false
    @State private var showManual = false

    private var found: [PeerEndpoint] {
        var list = model.coordinator.discovered
        #if LP_DEMO
        if demoShown, let mac = model.demoMac { list.insert(mac.endpoint, at: 0) }
        #endif
        return list
    }

    var body: some View {
        StepPage {
            Radar(icon: "wifi").padding(.top, 20)
            Headline(text: "Finding your Mac")
            Lead(text: "Open FaveShare on your Mac and keep it on the same Wi-Fi.")
            if !model.coordinator.networkAllowed {
                NoteBanner(icon: "wifi.exclamationmark", text: Text("Join a Wi-Fi network to find your Mac. FaveShare never syncs over mobile data."), tint: LP.tang)
            }
            if model.coordinator.browserState == .permissionDenied {
                NoteBanner(icon: "wifi.slash", text: Text("Local Network is off for FaveShare. Turn it on in Settings to find your Mac."), tint: LP.coral) {
                    Button("Settings") { openAppSettings() }.buttonStyle(PillButtonStyle())
                }
            }
            ForEach(found) { e in
                Button { path.append(.password(e)) } label: { FoundDeviceRow(endpoint: e) }
                    .buttonStyle(PressScaleStyle())
                    .transition(.scale(scale: 0.86).combined(with: .opacity))
                    .accessibilityIdentifier("onboarding.found")
            }
            if found.isEmpty {
                HStack(spacing: 10) {
                    ProgressView()
                    Text("Looking on this Wi-Fi…").font(.subheadline).foregroundStyle(LP.muted)
                }
                .padding(.top, 4)
            } else {
                Text("Check that the code matches the one on your Mac.").font(.footnote).foregroundStyle(LP.muted)
            }
        } actions: {
            Button("Not showing? Enter the Mac's address") { showManual = true }
                .font(.subheadline.weight(.semibold)).frame(minHeight: 44)
        }
        .animation(LP.pop, value: found)
        .sheet(isPresented: $showManual) {
            ManualAddressSheet { e in path.append(.password(e)) }
        }
        .task {
            try? await Task.sleep(for: .seconds(1.3))
            demoShown = true
        }
    }
}

struct FoundDeviceRow: View {
    let endpoint: PeerEndpoint
    var body: some View {
        HStack(spacing: 12) {
            DeviceTile(kind: endpoint.kind)
            VStack(alignment: .leading, spacing: 2) {
                Text(endpoint.name).font(.headline).foregroundStyle(LP.ink)
                Text(endpoint.shortCode.map { String(localized: "Nearby on Wi-Fi · code \($0)") } ?? String(localized: "Nearby on Wi-Fi"))
                    .font(.subheadline).foregroundStyle(LP.muted)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Image(systemName: "chevron.right").font(.headline).foregroundStyle(LP.primary)
        }
        .padding(14)
        .background(RoundedRectangle(cornerRadius: 18, style: .continuous).fill(LP.surface))
        .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous)
            .strokeBorder(LP.primary.opacity(0.5), style: StrokeStyle(lineWidth: 1.5, dash: [6, 4])))
        .accessibilityElement(children: .combine)
    }
}

/// Manual fallback for networks that block Bonjour (architecture §8.5).
struct ManualAddressSheet: View {
    let onDone: (PeerEndpoint) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var host = ""
    @State private var port = "47600"
    @State private var error: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Enter the Mac's address").font(.lpDisplay(.title2, weight: .heavy))
            Text("On your Mac, open FaveShare > Devices. The address looks like 192.168.1.20:47600.")
                .font(.subheadline).foregroundStyle(LP.muted)
            HStack(spacing: 10) {
                TextField("192.168.1.20", text: $host)
                    .keyboardType(.numbersAndPunctuation).textInputAutocapitalization(.never).autocorrectionDisabled()
                    .padding(12).background(RoundedRectangle(cornerRadius: 14).fill(LP.surface2))
                    .accessibilityLabel("Address")
                TextField("Port", text: $port)
                    .keyboardType(.numberPad).frame(width: 90)
                    .padding(12).background(RoundedRectangle(cornerRadius: 14).fill(LP.surface2))
                    .accessibilityLabel("Port")
            }
            if let error { Text(error).font(.subheadline.weight(.semibold)).foregroundStyle(LP.danger) }
            Spacer(minLength: 0)
            Button("Continue") { submit() }.buttonStyle(BigButtonStyle())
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

/// Whose device the joining iPhone is (teams).
enum JoinChoice: Hashable { case myDevice, newPerson }

struct PasswordStep: View {
    let endpoint: PeerEndpoint
    @Binding var path: [OnboardingFlow.Step]
    @Environment(AppModel.self) private var model
    @State private var choice: JoinChoice = .myDevice
    @State private var code = ""
    @State private var name = ""
    @State private var password = ""
    @State private var error: String?
    @State private var joining = false
    @State private var lockedUntil: Date?
    @State private var shake = 0

    var body: some View {
        StepPage {
            HStack(spacing: 10) {
                DeviceTile(kind: endpoint.kind)
                VStack(alignment: .leading) {
                    Text(endpoint.name).font(.headline)
                    if let code = endpoint.shortCode { Text("Code \(code)").font(.footnote).foregroundStyle(LP.muted) }
                }
            }
            .padding(.top, 12)
            Headline(text: "Enter your group password")
            Lead(text: "You can see it on your Mac under Devices.")
            PasswordField(text: $password) { join() }
                .modifier(Shake(animatableData: CGFloat(shake)))
                .animation(.linear(duration: 0.4), value: shake)
            Picker("Whose iPhone is this?", selection: $choice) {
                Text("Another of my devices").tag(JoinChoice.myDevice)
                Text("I'm new to this team").tag(JoinChoice.newPerson)
            }
            .pickerStyle(.segmented)
            .accessibilityIdentifier("onboarding.choice")
            switch choice {
            case .myDevice:
                VStack(alignment: .leading, spacing: 6) {
                    Text("Device code").font(.subheadline.weight(.semibold))
                    TextField("K7Q2-M9XD", text: $code)
                        .textInputAutocapitalization(.characters)
                        .autocorrectionDisabled()
                        .font(.body.monospaced())
                        .padding(12)
                        .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(LP.surface2))
                        .accessibilityIdentifier("onboarding.deviceCode")
                    Text("On your Mac, open Devices and click Show code under Add my device. This iPhone gets all your favorites.")
                        .font(.footnote).foregroundStyle(LP.muted)
                }
            case .newPerson:
                VStack(alignment: .leading, spacing: 6) {
                    Text("Your name").font(.subheadline.weight(.semibold))
                    TextField("As teammates will see it", text: $name)
                        .padding(12)
                        .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(LP.surface2))
                        .accessibilityIdentifier("onboarding.personName")
                    Text("You get what teammates share in Team collections. Your own favorites stay Only me.")
                        .font(.footnote).foregroundStyle(LP.muted)
                }
            }
            if let error {
                Label(error, systemImage: "exclamationmark.circle.fill")
                    .font(.subheadline.weight(.semibold)).foregroundStyle(LP.danger)
                    .transition(.opacity)
                    .accessibilityIdentifier("onboarding.error")
            }
            if let until = lockedUntil, until > Date() {
                TimelineView(.periodic(from: .now, by: 1)) { ctx in
                    let left = max(0, Int(until.timeIntervalSince(ctx.date)))
                    Text("Try again in \(left / 60):\(String(format: "%02d", left % 60))").font(.footnote.monospacedDigit()).foregroundStyle(LP.muted)
                }
            }
            #if LP_DEMO
            if model.demoMac != nil {
                Text("Demo password: harbor-maple-71").font(.footnote).foregroundStyle(LP.muted)
            }
            #endif
        } actions: {
            Button { join() } label: {
                HStack(spacing: 8) {
                    if joining { ProgressView().tint(LP.onPrimary) }
                    Text(joining ? "Joining…" : "Join")
                }
            }
            .buttonStyle(BigButtonStyle())
            .disabled(password.isEmpty || joining || (choice == .myDevice && code.trimmingCharacters(in: .whitespaces).isEmpty)
                      || (lockedUntil.map { $0 > Date() } ?? false))
            .accessibilityIdentifier("onboarding.join")
        }
        .animation(LP.spring, value: error)
    }

    private func join() {
        guard !password.isEmpty, !joining else { return }
        joining = true
        error = nil
        Task {
            defer { joining = false }
            do {
                let n = name.trimmingCharacters(in: .whitespacesAndNewlines)
                let joinAs: JoinAs = choice == .myDevice ? .myDevice(code: code) : .newPerson(name: n.isEmpty ? nil : n)
                try await model.core.join(endpoint: endpoint, password: password, as: joinAs)
                path.append(.joined(created: false))
            } catch let e as CoreError {
                if case .tooManyAttempts(let s) = e { lockedUntil = Date().addingTimeInterval(TimeInterval(s)) }
                error = e.errorDescription
                shake += 1
            } catch {
                self.error = String(localized: "Couldn't reach the Mac. Check that both are on the same Wi-Fi.")
                shake += 1
            }
        }
    }
}

struct CreateGroupStep: View {
    @Binding var path: [OnboardingFlow.Step]
    @Environment(AppModel.self) private var model
    @State private var name = ""
    @State private var password = ""
    @State private var error: String?

    var body: some View {
        StepPage {
            LogoMark(size: 56).padding(.top, 20)
            Headline(text: "Create your sync group")
            Lead(text: "Pick a password you'll type once on each of your devices. It never leaves them.")
            VStack(alignment: .leading, spacing: 6) {
                Text("Your name (optional, for a team)").font(.subheadline.weight(.semibold))
                TextField("As teammates will see it", text: $name)
                    .padding(12)
                    .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(LP.surface2))
                    .accessibilityIdentifier("onboarding.createName")
            }
            PasswordField(text: $password, label: "New group password")
            StrengthMeter(password: password)
            if let error { Text(error).font(.subheadline.weight(.semibold)).foregroundStyle(LP.danger) }
        } actions: {
            Button("Create group") {
                Task {
                    do {
                        let n = name.trimmingCharacters(in: .whitespacesAndNewlines)
                        try await model.core.createGroup(password: password, personName: n.isEmpty ? nil : n)
                        path.append(.joined(created: true))
                    } catch { self.error = (error as? LocalizedError)?.errorDescription }
                }
            }
            .buttonStyle(BigButtonStyle())
            .disabled(PasswordStrength.evaluate(password) == .tooShort)
        }
    }
}

struct JoinedStep: View {
    let created: Bool
    @Environment(AppModel.self) private var model
    @State private var progress = 0.0
    @State private var count = 0
    @State private var pop = false
    @State private var shownAt = Date()

    var body: some View {
        StepPage {
            Radar(icon: "checkmark", tint: LP.mint, animating: false)
                .scaleEffect(pop ? 1 : 0.4)
                .padding(.top, 20)
            Headline(text: created ? "Your group is ready" : "You are in")
            Lead(text: created ? "Now open FaveShare on your Mac and join with the same password. For your own Mac, choose Another of my devices and use the code from Devices › Add a device here." :
                    "Your \(model.otherDeviceName()) and this iPhone now trust each other.")
            if !created {
                Card {
                    Text("\(count) favorites on this iPhone").font(.headline)
                        .contentTransition(.numericText())
                        .accessibilityIdentifier("onboarding.count")
                    ProgressBar(value: progress, tint: LP.mint)
                    Text("Text and previews first. Big files download when you open them.").font(.footnote).foregroundStyle(LP.muted)
                }
            } else if let code = model.groupState?.shortCode {
                Card {
                    Text("On your Mac, pick the iPhone with this code:").font(.subheadline).foregroundStyle(LP.muted)
                    Text(code).font(.lpDisplay(.title, weight: .heavy)).monospaced().foregroundStyle(LP.primary)
                        .accessibilityIdentifier("onboarding.code")
                }
            }
        } actions: {
            Button("Open FaveShare") { Task { await model.finishOnboarding() } }
                .buttonStyle(BigButtonStyle())
                .accessibilityIdentifier("onboarding.open")
        }
        .task {
            withAnimation(LP.pop) { pop = true }
            await model.reloadGroup()
            withAnimation(.easeInOut(duration: 1.6)) { progress = 1 }
        }
        // The first sync is running now: the count follows the library as favorites arrive.
        .task(id: model.libraryVersion) {
            let n = (try? await model.core.counts().all) ?? 0
            withAnimation(LP.spring) { count = n }
        }
    }
}

/// Horizontal shake for a wrong password.
struct Shake: GeometryEffect {
    var animatableData: CGFloat
    func effectValue(size: CGSize) -> ProjectionTransform {
        ProjectionTransform(CGAffineTransform(translationX: sin(animatableData * .pi * 4) * 8, y: 0))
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
