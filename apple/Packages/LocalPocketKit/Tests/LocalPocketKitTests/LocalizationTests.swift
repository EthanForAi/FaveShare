import XCTest
@testable import LocalPocketKit

final class LocalizationTests: XCTestCase {
    func testLanguageChoiceRoundTrip() throws {
        let suite = "lp-lang-test-\(UUID().uuidString)"
        let d = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { d.removePersistentDomain(forName: suite) }
        XCTAssertEqual(AppLanguage.current(d, domain: suite), .system)
        AppLanguage.simplifiedChinese.apply(d)
        XCTAssertEqual(d.persistentDomain(forName: suite)?["AppleLanguages"] as? [String], ["zh-Hans"])
        XCTAssertEqual(AppLanguage.current(d, domain: suite), .simplifiedChinese)
        AppLanguage.traditionalChinese.apply(d)
        XCTAssertEqual(AppLanguage.current(d, domain: suite), .traditionalChinese)
        AppLanguage.system.apply(d)
        XCTAssertNil(d.persistentDomain(forName: suite)?["AppleLanguages"])
        XCTAssertEqual(AppLanguage.current(d, domain: suite), .system)
    }

    func testLanguageIdentifiers() {
        XCTAssertEqual(AppLanguage.match("zh-Hans-CN"), .simplifiedChinese)
        XCTAssertEqual(AppLanguage.match("zh-Hant-TW"), .traditionalChinese)
        XCTAssertEqual(AppLanguage.match("zh-TW"), .traditionalChinese)
        XCTAssertEqual(AppLanguage.match("en-GB"), .english)
        XCTAssertEqual(AppLanguage.match("fr"), .french)
        XCTAssertEqual(AppLanguage.match("fr-CA"), .french)
        XCTAssertEqual(AppLanguage.match("ja-JP"), .japanese)
        XCTAssertEqual(AppLanguage.match("es-419"), .spanish)
        XCTAssertEqual(AppLanguage.match("pt-PT"), .portugueseBrazil)
        XCTAssertEqual(AppLanguage.match("pt_BR"), .portugueseBrazil)
        XCTAssertEqual(AppLanguage.match("ar-SA"), .arabic)
        XCTAssertEqual(AppLanguage.match("sv"), .system)
        XCTAssertEqual(AppLanguage.allCases.count, 22)
        XCTAssertEqual(Set(AppLanguage.allCases.map(\.nativeName)).count, 22)
        XCTAssertEqual(AppLanguage.english.nativeName, "English")
        XCTAssertEqual(AppLanguage.simplifiedChinese.nativeName, "简体中文")
    }

    /// Without an app catalog the core wording stays the exact English text.
    func testCoreTextEnglishIsUnchanged() {
        XCTAssertEqual(CoreText.delivery(.downloading, percent: 42), "Downloading… 42%")
        XCTAssertEqual(CoreText.delivery(.waitingForWiFi), "Waiting for Wi-Fi")
        XCTAssertEqual(CoreText.member(.sending, online: true, pendingChanges: 3), "Nearby · sending 3 changes")
        XCTAssertEqual(CoreText.member(.upToDate, online: false), "Up to date")
        XCTAssertEqual(CoreText.storedTextCharacters(12), "Text · 12 characters")
        XCTAssertEqual(CoreText.storedTextBytes(41), "Text · 41 bytes")
        XCTAssertEqual(CoreText.storedCachedCopy("1.2 MB"), "Temporary copy · 1.2 MB · cleared after 7 days")
        XCTAssertEqual(CoreError.wrongPassword(attemptsLeft: 4).errorDescription, "That password didn't work. 4 tries left before a short wait.")
        XCTAssertEqual(CoreError.tooManyAttempts(retryAfterSeconds: 300).errorDescription, "Too many tries. Wait 5 minutes, then try again.")
    }

    func testMockCoreWordingUsesCodes() async throws {
        let mac = MockCore(deviceName: "MacBook", kind: .mac)
        let g = try await mac.groupState()
        XCTAssertEqual(g.members.first?.status, "This device")
        XCTAssertEqual(g.members.first?.statusCode, .thisDevice)
        let first = try await mac.favorites(FavoriteQuery()).first!
        let d = try await mac.favorite(id: first.id)
        XCTAssertEqual(d.deliveries.first?.code, .savedHere)
        XCTAssertEqual(d.deliveries.first?.status, "Saved here")
    }
}
