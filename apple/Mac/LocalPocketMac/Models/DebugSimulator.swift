import Foundation
import Observation
import LocalPocketKit

/// Debug menu helper: a simulated iPhone (a second `MockCore`) linked to the Mac's mock core,
/// so sync badges, arrivals, "Waiting for Wi-Fi" and removal can be exercised without hardware.
@MainActor
@Observable
final class DebugSimulator {
    @ObservationIgnored let macCore: any LocalPocketCore
    @ObservationIgnored var onChange: (() -> Void)?

    private(set) var phone: MockCore?
    private(set) var phoneOnWiFi = true
    private var noteCount = 0

    init(macCore: any LocalPocketCore) { self.macCore = macCore }

    /// Only the mock core can be linked to a simulated phone.
    var isAvailable: Bool { macCore is MockCore }
    var isOn: Bool { phone != nil }

    func toggle() {
        guard let mac = macCore as? MockCore else { return }
        if phone != nil {
            // MockCore holds its peer weakly; dropping the phone unlinks it.
            phone = nil
            phoneOnWiFi = true
        } else {
            let p = MockCore(deviceName: "iPhone", kind: .iphone)
            MockCore.link(mac, p)
            phone = p
            phoneOnWiFi = true
            Task { await mac.syncNow() }
        }
        onChange?()
    }

    private static let notes = [
        ("Reply: trial class", "Your trial class is free. Just pick a time that suits you and we'll save a seat."),
        ("Showroom address", "Northwind Studio, 18 Harbor Lane, 2nd floor. Parking behind the building."),
        ("周三见", "周三下午两点见，地址稍后发你。"),
        ("Wi-Fi for guests", "Network: Northwind-Guest · Password is on the card at the front desk."),
    ]

    func phoneAddNote() {
        guard let phone else { return }
        let n = Self.notes[noteCount % Self.notes.count]
        noteCount += 1
        Task { _ = try? await phone.createText(title: n.0, body: n.1, kind: .text, collectionId: nil) }
    }

    func phoneToggleWiFi() {
        guard let phone else { return }
        phoneOnWiFi.toggle()
        let on = phoneOnWiFi
        Task {
            await phone.setNetworkAllowed(on)
            onChange?()
        }
    }
}
