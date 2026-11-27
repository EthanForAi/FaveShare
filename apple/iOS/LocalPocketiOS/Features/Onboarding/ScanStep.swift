import SwiftUI
import VisionKit
import AVFoundation
import LocalPocketKit
import LocalPocketUI

/// Scan the QR code another device shows under Devices › Add a device, then join with it.
struct ScanStep: View {
    @Binding var path: [OnboardingFlow.Step]
    @Environment(AppModel.self) private var model
    @State private var error: String?
    @State private var joining = false
    @State private var handled = false
    @State private var camera: CameraState = .checking

    enum CameraState { case checking, ready, denied, unsupported }

    var body: some View {
        StepPage {
            Headline(text: "Scan the code")
            Lead(text: "On your Mac or another iPhone in the group, open Devices › Add a device and show a code.")
            Group {
                switch camera {
                case .checking:
                    ProgressView().frame(maxWidth: .infinity, minHeight: 300)
                case .ready:
                    QRScanner { text in found(text) }
                        .frame(height: 300)
                        .clipShape(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
                        .accessibilityLabel(Text("Camera"))
                case .denied:
                    NoteBanner(icon: "camera.fill", text: Text("FaveShare can't use the camera. Allow it in Settings, or type the code instead."), tint: LP.tang) {
                        Button("Settings") { openAppSettings() }.buttonStyle(PillButtonStyle())
                    }
                case .unsupported:
                    NoteBanner(icon: "camera.fill", text: Text("The camera isn't available. Tap Type the code instead below."), tint: LP.tang)
                }
            }
            .task {
                if let inv = model.pendingInvite {
                    // Opened from the Camera app: join without scanning again.
                    model.pendingInvite = nil
                    handled = true
                    await join(inv)
                    if handled { return }
                }
                await checkCamera()
            }
            if joining {
                HStack(spacing: 8) { ProgressView(); Text("Joining…").font(.subheadline).foregroundStyle(LP.muted) }
            }
            if let error {
                Label(error, systemImage: "exclamationmark.circle.fill")
                    .font(.subheadline.weight(.semibold)).foregroundStyle(LP.danger)
                    .accessibilityIdentifier("scan.error")
            }
        } actions: {
            Button("Type the code instead") { path.append(.localNetwork) }
                .font(.subheadline.weight(.semibold)).frame(minHeight: 44)
                .accessibilityIdentifier("scan.typeCode")
        }
    }

    /// `DataScannerViewController.isAvailable` stays false until the user has allowed the camera,
    /// so ask first; checking it before asking showed "camera isn't available" on every new install.
    private func checkCamera() async {
        guard DataScannerViewController.isSupported else { camera = .unsupported; return }
        var allowed: Bool
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized: allowed = true
        case .notDetermined: allowed = await AVCaptureDevice.requestAccess(for: .video)
        default: allowed = false
        }
        if allowed && !DataScannerViewController.isAvailable { allowed = false }
        camera = allowed ? .ready : .denied
    }

    private func found(_ text: String) {
        guard !handled else { return }
        guard let inv = ScannedInvite(string: text) else {
            error = String(localized: "That isn't a FaveShare code.")
            return
        }
        handled = true
        if inv.myDevice {
            Task { await join(inv) }
        } else {
            path.append(.inviteName(inv))
        }
    }

    private func join(_ inv: ScannedInvite) async {
        joining = true
        error = nil
        defer { joining = false }
        if let e = await InviteJoin.run(model: model, invite: inv, name: nil) {
            error = e
            handled = false
        } else {
            path.append(.joined(created: false))
        }
    }
}

/// After scanning a family invite: the name others in the group will see.
struct InviteNameStep: View {
    let invite: ScannedInvite
    @Binding var path: [OnboardingFlow.Step]
    @Environment(AppModel.self) private var model
    @State private var name = ""
    @State private var error: String?
    @State private var joining = false

    var body: some View {
        StepPage {
            Headline(text: "Your name")
            Lead(text: "You're joining as a new person. Others in the group see this name and the collections they share with everyone.")
            TextField("Your name", text: $name)
                .padding(12)
                .background(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).fill(LP.surface2))
                .accessibilityIdentifier("invite.name")
            if let error {
                Label(error, systemImage: "exclamationmark.circle.fill").font(.subheadline.weight(.semibold)).foregroundStyle(LP.danger)
            }
        } actions: {
            Button {
                Task {
                    joining = true
                    let n = name.trimmingCharacters(in: .whitespacesAndNewlines)
                    if let e = await InviteJoin.run(model: model, invite: invite, name: n.isEmpty ? nil : n) {
                        error = e
                    } else {
                        path.append(.joined(created: false))
                    }
                    joining = false
                }
            } label: {
                HStack(spacing: 8) {
                    if joining { ProgressView().tint(LP.onPrimary) }
                    Text(joining ? "Joining…" : "Join")
                }
            }
            .buttonStyle(BigButtonStyle())
            .disabled(joining)
        }
    }
}

/// Join with a scanned invite. The first connection can wait on the Local Network prompt, so
/// network errors are retried a few times. Returns an error message, or nil on success.
enum InviteJoin {
    @MainActor
    static func run(model: AppModel, invite: ScannedInvite, name: String?) async -> String? {
        var last: Error?
        for attempt in 0..<3 {
            do {
                try await model.core.joinWithInvite(endpoint: invite.endpoint, code: invite.code, name: name)
                return nil
            } catch let e as CoreError {
                if case .other = e, attempt < 2 { last = e; try? await Task.sleep(for: .seconds(2)); continue }
                return e.errorDescription
            } catch {
                last = error
                try? await Task.sleep(for: .seconds(2))
            }
        }
        return (last as? LocalizedError)?.errorDescription ?? String(localized: "Couldn't reach that device. Make sure it is on the same Wi-Fi and FaveShare is open on it.")
    }
}

/// VisionKit QR scanner: reports each barcode payload it recognizes.
struct QRScanner: UIViewControllerRepresentable {
    let onCode: (String) -> Void

    func makeUIViewController(context: Context) -> DataScannerViewController {
        let vc = DataScannerViewController(recognizedDataTypes: [.barcode(symbologies: [.qr])], qualityLevel: .balanced,
                                           recognizesMultipleItems: false, isHighFrameRateTrackingEnabled: false,
                                           isHighlightingEnabled: true)
        vc.delegate = context.coordinator
        return vc
    }

    /// Scanning can only start once the scanner's view is on screen; starting it in
    /// makeUIViewController fails silently and leaves a frozen preview.
    func updateUIViewController(_ vc: DataScannerViewController, context: Context) {
        guard !vc.isScanning else { return }
        DispatchQueue.main.async { if !vc.isScanning { try? vc.startScanning() } }
    }

    static func dismantleUIViewController(_ vc: DataScannerViewController, coordinator: Coordinator) {
        vc.stopScanning()
    }

    func makeCoordinator() -> Coordinator { Coordinator(onCode: onCode) }

    final class Coordinator: NSObject, DataScannerViewControllerDelegate {
        let onCode: (String) -> Void
        init(onCode: @escaping (String) -> Void) { self.onCode = onCode }
        func dataScanner(_ s: DataScannerViewController, didAdd items: [RecognizedItem], allItems: [RecognizedItem]) {
            for item in items {
                if case .barcode(let b) = item, let text = b.payloadStringValue {
                    onCode(text)
                    return
                }
            }
        }
    }
}
