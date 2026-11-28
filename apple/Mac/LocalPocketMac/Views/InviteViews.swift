import SwiftUI
import LocalPocketKit
import LocalPocketUI

/// For a device already in this group that Bonjour can't find (a network that blocks it):
/// connect to it by address. It doesn't let a new device join; that takes an invitation.
struct ConnectByAddressCard: View {
    @Environment(AppEnvironment.self) private var env
    @State private var showConnect = false
    @State private var address = ""
    @State private var error: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Button(showConnect ? "Hide" : "Connect to a device by address…") { withAnimation(LP.spring) { showConnect.toggle() } }
                .buttonStyle(.textPill)
                .accessibilityIdentifier("devices.connectByAddress")
            if showConnect {
                HStack(spacing: 8) {
                    TextField("192.168.1.20:52011", text: $address)
                        .textFieldStyle(.roundedBorder)
                        .font(.system(size: 13, design: .monospaced))
                        .onSubmit(connect)
                    Button("Connect", action: connect).buttonStyle(.ghostPill)
                        .disabled(address.trimmingCharacters(in: .whitespaces).isEmpty)
                }
                Text("For a device already in this group that Bonjour can't find (for example on a network that blocks it).")
                    .font(.system(size: 12)).foregroundStyle(LP.muted)
                if let error { Text(error).font(.system(size: 12, weight: .semibold)).foregroundStyle(LP.danger) }
                if let a = env.devices.manualAddress {
                    Text("This Mac's address: \(a)").font(.system(size: 12, design: .monospaced)).foregroundStyle(LP.muted)
                        .textSelection(.enabled)
                }
            }
        }
        .padding(.horizontal, 4)
    }

    private func connect() {
        let a = address
        Task {
            error = await env.devices.connect(address: a)
            if error == nil { address = ""; showConnect = false }
        }
    }
}
