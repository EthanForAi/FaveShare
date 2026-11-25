import SwiftUI
import LocalPocketKit
import LocalPocketUI

@main
struct LocalPocketApp: App {
    @State private var model = AppModel(core: CoreProvider.makeCore())
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(model)
                .tint(LP.primary)
                .task { await model.start() }
        }
        .onChange(of: phase) { _, p in
            switch p {
            case .active: Task { await model.didBecomeActive() }
            case .background: model.didEnterBackground()
            default: break
            }
        }
        .backgroundTask(.appRefresh(AppModel.refreshTaskId)) {
            await model.backgroundRefresh()
        }
    }
}

/// Onboarding or the tabs, plus the toast layer.
struct RootView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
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

    var body: some View {
        VStack {
            if let t = model.toast {
                HStack(spacing: 10) {
                    Image(systemName: t.icon).foregroundStyle(t.tint == .clear ? LP.mint : t.tint)
                        .accessibilityHidden(true)
                    Text(t.message).font(.subheadline.weight(.medium)).foregroundStyle(LP.bg)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .fixedSize(horizontal: false, vertical: true)
                    if let title = t.actionTitle, let action = t.action {
                        Button(title) {
                            action()
                            withAnimation(LP.spring) { model.toast = nil }
                        }
                        .font(.subheadline.weight(.bold))
                        .foregroundStyle(LP.sun)
                        .frame(minWidth: 44, minHeight: 44)
                        .accessibilityIdentifier("toast.action")
                    }
                }
                .padding(.horizontal, 16).padding(.vertical, 10)
                .background(RoundedRectangle(cornerRadius: 18, style: .continuous).fill(LP.ink))
                .shadow(color: .black.opacity(0.18), radius: 16, y: 8)
                .padding(.horizontal, 14)
                .transition(.move(edge: .top).combined(with: .opacity).combined(with: .scale(scale: 0.9)))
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
