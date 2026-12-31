import SwiftUI
import StoreKit
import LocalPocketKit
import LocalPocketUI

/// The subscription screen: Apple's subscription store view (price, free month, Restore, Terms
/// and Privacy, localized by the App Store) under a short FaveShare header.
struct PaywallView: View {
    @Environment(AppEnvironment.self) private var env
    @Environment(\.dismiss) private var dismiss
    @Environment(\.purchase) private var purchase

    var body: some View {
        SubscriptionStoreView(productIDs: Subscription.productIDs) {
            VStack(spacing: 12) {
                Image(systemName: "star.square.on.square.fill")
                    .font(.system(size: 48))
                    .foregroundStyle(LP.primary)
                Text("Save once. Share anywhere.")
                    .font(.title2.bold())
                VStack(alignment: .leading, spacing: 8) {
                    point("plus.circle.fill", "Save photos, videos, files and replies")
                    point("arrow.triangle.2.circlepath", "Sync your Mac and iPhone over your Wi-Fi")
                    point("lock.fill", "No account, no cloud, end-to-end encrypted")
                }
                Text("Try it free for a month. Cancel anytime in System Settings.")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            }
            .padding(24)
        }
        .subscriptionStoreButtonLabel(.multiline)
        .storeButton(.visible, for: .restorePurchases)
        .storeButton(.visible, for: .policies)
        .storeButton(.visible, for: .cancellation)
        .subscriptionStorePolicyDestination(url: Subscription.termsURL, for: .termsOfService)
        .subscriptionStorePolicyDestination(url: Subscription.privacyURL, for: .privacyPolicy)
        .onInAppPurchaseCompletion { product, result in
            // This modifier replaces StoreKit's default handling: finish the transaction and
            // count it at once (see Subscription.purchaseCompleted).
            let subscribed = await env.subscription.purchaseCompleted(result) {
                do { return .success(try await purchase(product)) } catch { return .failure(error) }
            }
            if subscribed { dismiss() }
        }
        .frame(minWidth: 460, minHeight: 560)
    }

    private func point(_ icon: String, _ text: LocalizedStringKey) -> some View {
        Label { Text(text) } icon: { Image(systemName: icon).foregroundStyle(LP.primary) }
    }
}

/// Settings › Subscription.
struct SubscriptionSection: View {
    @Environment(AppEnvironment.self) private var env
    @State private var restoring = false

    var body: some View {
        let sub = env.subscription
        if !sub.alwaysUnlocked {
            SettingsGroup("Subscription",
                          footer: "One subscription covers your iPhone and Mac, after a free first month. Without it your favorites stay viewable and shareable; saving new ones and syncing are paused.") {
                SettingsRow(title: Text("Status")) { SettingsValue(Text(statusText(sub.state))) }
                SettingsDivider()
                HStack(spacing: 8) {
                    if case .active = sub.state {
                        Link("Manage Subscription", destination: URL(string: "https://apps.apple.com/account/subscriptions")!)
                            .font(.system(size: 13, weight: .medium))
                    } else {
                        Button("Start Free Month") { ActivityLog.ui("Tapped Start Free Month"); env.showPaywall = true }.buttonStyle(.primaryPill)
                    }
                    Spacer()
                    Button(restoring ? "Restoring…" : "Restore Purchases") {
                        restoring = true
                        Task { await sub.restore(); restoring = false }
                    }
                    .buttonStyle(.ghostPill)
                    .disabled(restoring)
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 10)
            }
        }
    }

    private func statusText(_ s: Subscription.State) -> String {
        switch s {
        case .checking: return String(localized: "Checking…")
        case .inactive: return String(localized: "Not subscribed")
        case .active(let end, let trial):
            let date = end.map { $0.formatted(date: .abbreviated, time: .omitted) }
            switch (trial, date) {
            case (true, let d?): return String(localized: "Free month until \(d)")
            case (true, nil): return String(localized: "Free month")
            case (false, let d?): return String(localized: "Renews \(d)")
            case (false, nil): return String(localized: "Subscribed")
            }
        }
    }
}

/// Presents the paywall on the main window whenever the environment asks for it.
struct PaywallPresenter: ViewModifier {
    @Environment(AppEnvironment.self) private var env

    func body(content: Content) -> some View {
        @Bindable var env = env
        content.sheet(isPresented: $env.showPaywall) { PaywallView().environment(env) }
    }
}
