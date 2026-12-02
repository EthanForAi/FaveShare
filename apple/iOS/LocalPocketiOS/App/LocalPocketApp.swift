import SwiftUI
import LocalPocketKit
import LocalPocketUI

@main
struct LocalPocketApp: App {
    /// Opening the library can fail (disk full, damaged database, Keychain unavailable): then the
    /// app shows why instead of crashing.
    @State private var boot = Boot.open()
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            switch boot {
            case .ready(let model):
                RootView()
                    .modifier(PaywallPresenter())
                    .environment(model)
                    .tint(LP.primary)
                    .task { await model.start() }
            case .failed(let message):
                StartupErrorView(message: message) { ActivityLog.ui("Tapped Try again (startup error)"); boot = Boot.open() }
            }
        }
        .onChange(of: phase) { _, p in
            guard case .ready(let model) = boot else { return }
            switch p {
            case .active: Task { await model.didBecomeActive() }
            case .background: model.didEnterBackground()
            default: break
            }
        }
        .backgroundTask(.appRefresh(AppModel.refreshTaskId)) {
            let current = await MainActor.run { boot }
            guard case .ready(let model) = current else { return }
            await model.backgroundRefresh()
        }
    }
}

/// The app's core, or why it could not be opened.
@MainActor
enum Boot {
    case ready(AppModel)
    case failed(String)

    static func open() -> Boot {
        do {
            return .ready(AppModel(core: try CoreProvider.makeCore()))
        } catch {
            let text = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
            ActivityLog.error("error", "Library could not be opened: \(text)")
            return .failed(text)
        }
    }
}

/// Shown when the library can't be opened.
struct StartupErrorView: View {
    let message: String
    let retry: () -> Void

    var body: some View {
        VStack(spacing: 16) {
            LogoMark(size: 64).saturation(0.2)
            Text("FaveShare couldn't open your library").font(.lpDisplay(.title2, weight: .bold))
                .multilineTextAlignment(.center)
            Text(message).font(.subheadline).foregroundStyle(LP.muted).multilineTextAlignment(.center)
            Button("Try again", action: retry).buttonStyle(BigButtonStyle())
        }
        .padding(28)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(LP.bg.ignoresSafeArea())
    }
}

/// Onboarding or the tabs, plus the toast layer.
struct RootView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        @Bindable var model = model
        ZStack(alignment: .top) {
            if let entry = model.onboarding {
                OnboardingFlow(entry: entry)
                    .transition(.asymmetric(insertion: .opacity, removal: .move(edge: .leading).combined(with: .opacity)))
            } else {
                MainTabs()
                    .transition(.asymmetric(insertion: .move(edge: .trailing).combined(with: .opacity), removal: .opacity))
            }
            ToastLayer()
        }
        .animation(LP.spring, value: model.onboarding)
        .background(LP.bg.ignoresSafeArea())
        // Invitations from nearby devices show wherever the user is, onboarding included.
        .sheet(item: $model.incomingInvite, onDismiss: { ActivityLog.info("screen", "Closed invitation received sheet") }) { inv in InvitePromptSheet(invite: inv) }
        .sheet(item: $model.outgoing) { o in InvitingSheet(state: o) }
        .sheet(item: $model.incomingJoin, onDismiss: { ActivityLog.info("screen", "Closed join request sheet") }) { r in JoinRequestPromptSheet(request: r) }
        .sheet(item: $model.outgoingJoin) { o in AskingToJoinSheet(state: o) }
    }
}

struct MainTabs: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        @Bindable var model = model
        TabView(selection: $model.tab) {
            FavoritesView()
                .tabItem { Label("Favorites", systemImage: "star.fill") }
                .tag(AppTab.favorites)
            HistoryView()
                .tabItem { Label("History", systemImage: "clock.fill") }
                .tag(AppTab.history)
            DevicesView()
                .tabItem { Label("Devices", systemImage: "laptopcomputer.and.iphone") }
                .tag(AppTab.devices)
            SettingsView()
                .tabItem { Label("Settings", systemImage: "gearshape.fill") }
                .tag(AppTab.settings)
        }
    }
}

/// Top toast (the prototype shows phone toasts under the Dynamic Island).
struct ToastLayer: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        VStack {
            if let t = model.toast {
                HStack(spacing: 10) {
                    // Content uses the opposite appearance so status colours stay readable on the ink toast.
                    Image(systemName: t.icon).foregroundStyle(t.tint == .clear ? LP.mint : t.tint)
                        .accessibilityHidden(true)
                    Text(t.message).font(.subheadline.weight(.medium)).foregroundStyle(LP.ink)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .fixedSize(horizontal: false, vertical: true)
                    if let title = t.actionTitle, let action = t.action {
                        Button(title) {
                            action()
                            withAnimation(LP.spring) { model.toast = nil }
                        }
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(LP.primary)
                        .frame(minWidth: 44, minHeight: 44)
                        .accessibilityIdentifier("toast.action")
                    }
                }
                .padding(.horizontal, 16).padding(.vertical, 10)
                .environment(\.colorScheme, scheme == .dark ? .light : .dark)
                .background(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).fill(LP.ink))
                .shadow(color: .black.opacity(0.16), radius: 16, y: 6)
                .padding(.horizontal, 14)
                .transition(.move(edge: .top).combined(with: .opacity))
                .id(t.id)
                .accessibilityElement(children: .contain)
                .accessibilityIdentifier("toast")
                .onTapGesture { if t.action == nil { withAnimation(LP.spring) { model.toast = nil } } }
            }
            Spacer()
        }
        .padding(.top, 4)
    }
}
