import XCTest
@testable import LocalPocketiOS

/// `DeviceLogMirror` copies the activity log for `scripts/device-logs.sh` only on development-signed
/// builds: the embedded profile must grant `get-task-allow`.
final class DeviceLogMirrorTests: XCTestCase {
    private func profile(_ body: String) throws -> URL {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("embedded-\(UUID().uuidString).mobileprovision")
        // A real profile wraps the plist in CMS bytes; the XML is still plain text inside.
        var data = Data([0x30, 0x80, 0x06, 0x09, 0xFF, 0x00])
        data.append(Data(body.utf8))
        data.append(Data([0x00, 0x00, 0xA0]))
        try data.write(to: url)
        addTeardownBlock { try? FileManager.default.removeItem(at: url) }
        return url
    }

    func testDevelopmentProfileEnablesTheCopy() throws {
        let url = try profile("<dict><key>Entitlements</key><dict><key>get-task-allow</key>\n\t\t<true/></dict></dict>")
        XCTAssertTrue(DeviceLogMirror.isDevelopmentSigned(profileURL: url))
    }

    func testDistributionProfileDoesNot() throws {
        let url = try profile("<dict><key>Entitlements</key><dict><key>get-task-allow</key>\n\t\t<false/></dict></dict>")
        XCTAssertFalse(DeviceLogMirror.isDevelopmentSigned(profileURL: url))
    }

    func testNoProfileDoesNot() {
        // App Store and TestFlight builds carry no embedded profile.
        XCTAssertFalse(DeviceLogMirror.isDevelopmentSigned(profileURL: nil))
        XCTAssertFalse(DeviceLogMirror.isDevelopmentSigned(profileURL: URL(fileURLWithPath: "/nonexistent/embedded.mobileprovision")))
    }

    func testOffUnderUnitTests() {
        XCTAssertFalse(DeviceLogMirror.isEnabled)
    }
}
