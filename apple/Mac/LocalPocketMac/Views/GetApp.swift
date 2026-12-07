import AppKit
import CoreImage.CIFilterBuiltins
import SwiftUI
import LocalPocketKit
import LocalPocketUI

enum QRCode {
    /// One pixel per module with a 4-module quiet zone; scale it up without smoothing.
    static func image(_ text: String) -> CGImage? {
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(text.utf8)
        filter.correctionLevel = "M"
        guard let code = filter.outputImage else { return nil }
        let area = code.extent.insetBy(dx: -4, dy: -4)
        return CIContext().createCGImage(code.composited(over: CIImage(color: .white).cropped(to: area)), from: area)
    }
}

/// The QR code for the phone, and the address for another computer.
struct GetAppLink: View {
    @Environment(AppEnvironment.self) private var env
    /// The link was copied (the setup step's Skip becomes Done).
    var onCopy: () -> Void = {}
    @State private var qr = QRCode.image(GetApp.url.absoluteString)

    var body: some View {
        HStack(alignment: .center, spacing: 18) {
            if let qr {
                Image(decorative: qr, scale: 1).interpolation(.none).resizable()
                    // 4 points per module: edges fall on whole pixels, so the code stays sharp.
                    .frame(width: CGFloat(qr.width * 4), height: CGFloat(qr.height * 4))
                    .clipShape(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
                    .accessibilityElement()
                    .accessibilityLabel(Text("QR code"))
                    .accessibilityIdentifier("getApp.qr")
            }
            VStack(alignment: .leading, spacing: 6) {
                Label("Scan with your phone's camera.", systemImage: "iphone").font(.system(size: 14, weight: .semibold))
                Text("Install FaveShare and open it on the same Wi-Fi.").font(.system(size: 13)).foregroundStyle(LP.muted)
                Text("Another computer? Open:").font(.system(size: 13)).foregroundStyle(LP.muted).padding(.top, 8)
                Text(verbatim: GetApp.address)
                    .font(.system(size: 13, weight: .semibold, design: .monospaced))
                    .environment(\.layoutDirection, .leftToRight)
                    .textSelection(.enabled)
                    .accessibilityIdentifier("getApp.address")
                Button("Copy link") { env.history.copyAppLink(); onCopy() }
                    .buttonStyle(.ghostPill)
                    .accessibilityIdentifier("getApp.copy")
            }
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

/// Right after "Create group": FaveShare on the other device, until Skip / Done or a device is linked.
struct GetOtherDeviceCard: View {
    @Environment(AppEnvironment.self) private var env
    @State private var copied = false

    var body: some View {
        Card(padding: 20) {
            Text("Get FaveShare on your other device")
                .font(LP.display(22, .bold)).fixedSize(horizontal: false, vertical: true)
                .accessibilityAddTraits(.isHeader)
            Text("Save it on one, find it on the other.").font(.system(size: 14)).foregroundStyle(LP.muted)
            GetAppLink { copied = true }.padding(.vertical, 10)
            HStack {
                Text("Then add it here: Devices › Add my device.").font(.system(size: 13)).foregroundStyle(LP.muted)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer()
                Button(copied ? "Done" : "Skip") { env.devices.closeGetOther() }
                    .buttonStyle(.ghostPill)
                    .accessibilityIdentifier("getApp.close")
            }
        }
        .frame(maxWidth: 560)
        .onAppear { ActivityLog.screen("Get FaveShare on your other device") }
    }
}

/// Under "Add my device" when nothing is nearby. Opens in place; the device's own Add row
/// replaces it once it is found.
struct GetAppHelp: View {
    @State private var open = false

    var body: some View {
        if open {
            GetAppLink().padding(.top, 4)
        } else {
            Button("Don't have FaveShare there yet? Get it") {
                ActivityLog.ui("Tapped Don't have FaveShare there yet")
                open = true
            }
            .buttonStyle(.textPill)
            .padding(.leading, -6)   // the button's own inset, so the link lines up with the text above
            .accessibilityIdentifier("getApp.help")
        }
    }
}
