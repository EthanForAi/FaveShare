import XCTest
@testable import LocalPocketKit

final class GetAppTests: XCTestCase {
    func test_address_on_screen_is_the_link() {
        // Case: the address shown to type and the link in the QR code and the share sheet.
        // Expected: https, and the same address without the scheme.
        XCTAssertEqual(GetApp.url.absoluteString, "https://" + GetApp.address)
        XCTAssertEqual(GetApp.address, "faveshare.wiseengage.ai/get")
    }
}
