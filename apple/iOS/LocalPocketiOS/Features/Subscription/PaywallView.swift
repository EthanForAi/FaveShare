import SwiftUI
import StoreKit
import LocalPocketKit
import LocalPocketUI

/// The subscription screen: Apple's subscription store view (price, free month, Restore, Terms
/// and Privacy, localized by the App Store) under a short FaveShare header.
struct PaywallView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @Environment(\.purchase) private var purchase

    var body: some View {
        SubscriptionStoreView(productIDs: Subscription.productIDs) {
            VStack(spacing: 14) {
                Image(systemName: "star.square.on.square.fill")
                    .font(.system(size: 52))
                    .foregroundStyle(LP.primary)
                Text("Save once. Share anywhere.")
                    .font(.title2.bold())
                    .multilineTextAlignment(.center)
                VStack(alignment: .leading, spacing: 8) {
                    PaywallPoint(icon: "plus.circle.fill", text: "Save photos, videos, files and replies")
                    PaywallPoint(icon: "arrow.triangle.2.circlepath", text: "Sync your Mac and iPhone over your Wi-Fi")
                    PaywallPoint(icon: "lock.fill", text: "No account, no cloud, end-to-end encrypted")
                }
                Text("Try it free for a month. Cancel anytime in Settings.")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
            }
            .padding(.horizontal, 24)
            .padding(.top, 24)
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
            let subscribed = await model.subscription.purchaseCompleted(result) {
                do { return .success(try await purchase(product)) } catch { return .failure(error) }
            }
            if subscribed { dismiss() }
        }
        .accessibilityIdentifier("paywall")
    }
}

private struct PaywallPoint: View {
    let icon: String
    let text: LocalizedStringKey

    var body: some View {
        Label { Text(text) } icon: { Image(systemName: icon).foregroundStyle(LP.primary) }
            .font(.subheadline)
    }
}

/// Settings › Subscription: what the user has, and the ways to change it.
struct SubscriptionSection: View {
    @Environment(AppModel.self) private var model
    @State private var showManage = false
    @State private var restoring = false

    var body: some View {
        let sub = model.subscription
        if !sub.alwaysUnlocked {
            Section {
                LabeledContent("Status") { Text(statusText(sub.state)).foregroundStyle(.secondary) }
                if case .active = sub.state {
                    Button("Manage Subscription") { ActivityLog.ui("Tapped Manage Subscription"); showManage = true }
                } else {
                    Button("Start Free Month") { ActivityLog.ui("Tapped Start Free Month"); model.showPaywall = true }
                }
                Button(restoring ? "Restoring…" : "Restore Purchases") {
                    restoring = true
                    Task { await sub.restore(); restoring = false }
                }
                .disabled(restoring)
            } header: { Text("Subscription") } footer: {
                Text("One subscription covers your iPhone and Mac, after a free first month. Without it your favorites stay viewable and shareable; saving new ones and syncing are paused.")
            }
            .manageSubscriptionsSheet(isPresented: $showManage)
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

/// Presents the paywall whenever the model asks for it.
struct PaywallPresenter: ViewModifier {
    @Environment(AppModel.self) private var model

    func body(content: Content) -> some View {
        @Bindable var model = model
        content.sheet(isPresented: $model.showPaywall) { PaywallView() }
    }
}
