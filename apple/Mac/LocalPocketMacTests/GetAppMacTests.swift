import CoreImage
import XCTest
import LocalPocketKit
@testable import LocalPocketMac

/// The step after "Create group": get FaveShare on the other device.
@MainActor
final class GetAppMacTests: XCTestCase {
    private func mac(group: Bool = false) -> MockCore {
        let core = MockCore(deviceName: "Studio Mac", kind: .mac, hasGroup: group)
        core.syncDelay = .milliseconds(20)
        core.demoInviteDelay = .milliseconds(40)
        return core
    }

    func test_step_shows_after_create_group_and_closes() async {
        // Case: a new Mac creates its group, then Skip.
        // Expected: no step before; the step after Create group, also after another refresh; gone after Skip and it stays gone.
        let dev = startedEnv(mac()).devices
        await dev.refresh()
        XCTAssertFalse(dev.showsGetOther)
        let error = await dev.createGroup()
        XCTAssertNil(error)
        XCTAssertFalse(dev.showsStartScreen)
        XCTAssertTrue(dev.showsGetOther)
        await dev.refresh()
        XCTAssertTrue(dev.showsGetOther)
        dev.closeGetOther()
        await dev.refresh()
        XCTAssertFalse(dev.showsGetOther)
    }

    func test_linking_a_device_ends_the_step_for_good() async throws {
        // Case: the step is open when the phone is linked; later the phone is removed again.
        // Expected: linked → the step is gone by itself; after the removal it doesn't come back.
        let core = mac()
        let dev = startedEnv(core).devices
        _ = await dev.createGroup()
        XCTAssertTrue(dev.showsGetOther)
        let phone = MockCore(deviceName: "Wen's iPhone", kind: .iphone)   // in the group, as after accepting (the mock lists only such a peer)
        MockCore.link(core, phone)
        await dev.refresh()
        XCTAssertFalse(dev.others.isEmpty)
        XCTAssertFalse(dev.showsGetOther)
        try await core.removeMember(deviceId: try XCTUnwrap(dev.others.first).id)
        await dev.refresh()
        XCTAssertTrue(dev.others.isEmpty)
        XCTAssertFalse(dev.showsGetOther)
    }

    func test_no_step_for_a_mac_already_in_a_group() async {
        // Case: a Mac that already has a group starts; and a Mac that accepts an Add my device invitation.
        // Expected: neither shows the step: only Create group does.
        let old = startedEnv(mac(group: true)).devices
        await old.refresh()
        XCTAssertFalse(old.showsGetOther)
        let core = mac()
        let env = startedEnv(core)
        core.simulateIncomingInvite(mine: true)
        await waitUntil("invitation") { env.devices.incomingInvite != nil }
        if let inv = env.devices.incomingInvite { _ = await env.devices.answerInvite(inv, accept: true, name: "") }
        XCTAssertTrue(env.devices.group.hasGroup)
        XCTAssertFalse(env.devices.showsGetOther)
    }

    func test_copy_link_puts_the_address_on_the_clipboard() async {
        // Case: Copy link on the step.
        // Expected: the clipboard holds https://faveshare.wiseengage.ai/get, marked as FaveShare's own write (History
        // ignores it); toast "Copied. Paste it anywhere."
        let pb = privatePasteboard()
        let env = AppEnvironment(core: mac(), subscription: nil, pasteboard: pb)
        env.history.copyAppLink()
        XCTAssertEqual(pb.string(forType: .string), "https://faveshare.wiseengage.ai/get")
        XCTAssertTrue(PasteboardWriter.holdsOwnWrite(pb))
        XCTAssertEqual(env.toasts.current?.message, "Copied. Paste it anywhere.")
    }

    func test_qr_code_reads_back_as_the_link() throws {
        // Case: the QR code as drawn on screen (no smoothing, 8 px per module), read by the system's detector.
        // Expected: exactly the link, with a white border of 4 modules.
        let qr = try XCTUnwrap(QRCode.image(GetApp.url.absoluteString))
        let side = qr.width * 8
        let ctx = try XCTUnwrap(CGContext(data: nil, width: side, height: side, bitsPerComponent: 8, bytesPerRow: 0,
                                          space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        ctx.interpolationQuality = .none
        ctx.draw(qr, in: CGRect(x: 0, y: 0, width: side, height: side))
        let detector = try XCTUnwrap(CIDetector(ofType: CIDetectorTypeQRCode, context: nil, options: nil))
        let found = detector.features(in: CIImage(cgImage: try XCTUnwrap(ctx.makeImage()))).compactMap { ($0 as? CIQRCodeFeature)?.messageString }
        XCTAssertEqual(found, [GetApp.url.absoluteString])
        XCTAssertEqual((qr.width - 17) % 4, (2 * 4 + 2) % 4, "modules plus the quiet zone")
    }
}
