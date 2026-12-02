import SwiftUI
import LocalPocketKit
import LocalPocketUI

/// The Mac's start when it is in no group (new, left, or removed): the same page and choices
/// as the iPhone's welcome screen. Each choice opens its card; Back returns here.
struct MacWelcome: View {
    @Environment(AppEnvironment.self) private var env
    @State private var mode: Mode = .home
    @State private var appeared = false

    enum Mode { case home, addMine, invite, askToJoin, create }

    var body: some View {
        let dev = env.devices
        VStack(alignment: .leading, spacing: 14) {
            if dev.group.removedFromGroup || dev.removedFromSharedGroup {
                NoteBanner(symbol: "person.crop.circle.badge.xmark", tint: LP.tang,
                           text: Text("**This Mac was removed from its group.** Favorites saved here stay on this Mac."))
                    .accessibilityIdentifier("welcome.removedNotice")
            }
            switch mode {
            case .home: home
            case .addMine: step { NearbyCard(intro: true, mine: true) }
            case .invite: step { NearbyCard(intro: true) }
            case .askToJoin: step { AskToJoinCard() }
            case .create: step { CreateGroupCard() }
            }
        }
        .frame(maxWidth: 560, alignment: .leading)
        .animation(LP.spring, value: mode)
    }

    private var home: some View {
        VStack(alignment: .leading, spacing: 14) {
            PocketMark(size: 56)
                .opacity(appeared ? 1 : 0)
                .offset(y: appeared ? 0 : 6)
                .padding(.top, 6)
            Text("Your favorites on your Mac and iPhone")
                .font(LP.display(26, .bold))
                .fixedSize(horizontal: false, vertical: true)
            Text("Save the text, photos and files you reuse. They sync over your own Wi-Fi. No account, no cloud.")
                .font(.system(size: 14)).foregroundStyle(LP.muted)
                .fixedSize(horizontal: false, vertical: true)
            VStack(alignment: .leading, spacing: 10) {
                feature("star.fill", LP.sun, "Keep what you reuse, in collections")
                feature("wifi", LP.mint, "Syncs device to device, encrypted")
                feature("square.and.arrow.up.fill", LP.primary, "Share to WeChat, WhatsApp, Mail in two taps")
            }
            .padding(.vertical, 4)
            VStack(spacing: 8) {
                choice("Add my device", "laptopcomputer.and.iphone", prominent: true, id: "welcome.addMine") { go(.addMine) }
                choice("Invite to shared group", "person.badge.plus", id: "welcome.invite") { go(.invite) }
                choice("Ask to join", "hand.wave", id: "welcome.askToJoin") { go(.askToJoin) }
            }
            .padding(.top, 4)
            Button("This is my first device") { ActivityLog.ui("Tapped This is my first device"); mode = .create }
                .buttonStyle(.textPill)
                .frame(maxWidth: .infinity)
                .accessibilityIdentifier("welcome.firstDevice")
        }
        .onAppear { withAnimation(.easeOut(duration: 0.4).delay(0.1)) { appeared = true } }
    }

    /// Joining and inviting need sync, which needs the subscription (the direct build is always unlocked).
    private func go(_ m: Mode) {
        if env.devices.requirePaid() { mode = m }
    }

    private func step<Content: View>(@ViewBuilder _ content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Button { ActivityLog.ui("Tapped Back"); mode = .home } label: { Label("Back", systemImage: "chevron.left") }
                .buttonStyle(.textPill)
                .accessibilityIdentifier("welcome.back")
            content()
        }
    }

    private func feature(_ icon: String, _ tint: Color, _ text: LocalizedStringKey) -> some View {
        HStack(spacing: 12) {
            Image(systemName: icon).font(.system(size: 14, weight: .medium)).foregroundStyle(tint)
                .frame(width: 30, height: 30)
                .background(LP.surface, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
                .accessibilityHidden(true)
            Text(text).font(.system(size: 13.5, weight: .medium)).foregroundStyle(LP.ink)
        }
    }

    private func choice(_ title: LocalizedStringKey, _ icon: String, prominent: Bool = false, id: String,
                        action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Label(title, systemImage: icon)
                .font(.system(size: 14, weight: .semibold))
                .frame(maxWidth: .infinity, minHeight: 40)
                .foregroundStyle(prominent ? LP.onPrimary : LP.ink)
                .background(prominent ? LP.primary : LP.surface, in: RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous)
                    .strokeBorder(prominent ? Color.clear : LP.line, lineWidth: 1))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier(id)
    }
}
