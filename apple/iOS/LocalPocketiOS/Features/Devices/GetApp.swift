import SwiftUI
import LocalPocketKit
import LocalPocketUI

/// "On your computer, open:" and the short address.
struct GetAppAddress: View {
    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("On your computer, open:").font(.subheadline).foregroundStyle(LP.muted)
            Text(verbatim: GetApp.address)
                .font(.headline.monospaced()).foregroundStyle(LP.ink)
                // Always whole, on one line: a cut-off address is useless, so the largest text sizes stop growing here.
                .lineLimit(1).minimumScaleFactor(0.5).dynamicTypeSize(...DynamicTypeSize.accessibility1)
                .environment(\.layoutDirection, .leftToRight)
                .textSelection(.enabled)
                .accessibilityIdentifier("getApp.address")
        }
    }
}

/// The system share sheet with the link: AirDrop, Mail, Messages, WeChat…
@MainActor
enum SendAppLink {
    static func present() {
        ActivityLog.ui("Tapped Send link")
        ShareService.present([GetApp.url])
    }
}

/// Under "Add my device" when nothing is nearby: FaveShare may not be on the other device yet.
/// Opens in place, not as a sheet, so an invitation from that device can still come up, and the
/// device's own Add row replaces it once it is found.
struct GetAppHelp: View {
    @State private var open = false

    var body: some View {
        if open {
            Card {
                GetAppAddress()
                Text("Install FaveShare and open it on the same Wi-Fi.").font(.subheadline).foregroundStyle(LP.muted)
                    .fixedSize(horizontal: false, vertical: true)
                Button { SendAppLink.present() } label: { Label("Send link", systemImage: "square.and.arrow.up") }
                    .buttonStyle(PillButtonStyle(prominent: true))
                    .accessibilityIdentifier("getApp.send")
            }
        } else {
            Button("Don't have FaveShare there yet? Get it") {
                ActivityLog.ui("Tapped Don't have FaveShare there yet")
                withAnimation(LP.spring) { open = true }
            }
            .font(.subheadline.weight(.semibold))
            .multilineTextAlignment(.leading)
            .frame(minHeight: 44)
            .accessibilityIdentifier("getApp.help")
        }
    }
}
