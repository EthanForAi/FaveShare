import XCTest
@testable import LocalPocketKit

/// `AppLanguage`: the 22 choices, identifier matching (regions, scripts, separators, case) and the
/// saved choice in a defaults domain. Every test uses its own throw-away defaults suite.
final class AppLanguageTests: XCTestCase {
    private var suite = ""
    private var defaults: UserDefaults!

    override func setUpWithError() throws {
        suite = "lp-lang-test-\(UUID().uuidString)"
        defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
    }

    override func tearDown() {
        defaults.removePersistentDomain(forName: suite)
        defaults = nil
    }

    private func saved() -> [String]? { defaults.persistentDomain(forName: suite)?["AppleLanguages"] as? [String] }

    // MARK: Cases

    func testCasesAndRawValues() {
        // Case: the full list of choices in declaration order.
        // Expected: "system" followed by the 21 shipped language codes; `id` equals the raw value.
        XCTAssertEqual(AppLanguage.allCases.map(\.rawValue),
                       ["system", "en", "zh-Hans", "zh-Hant", "ja", "ko", "de", "es", "fr", "it", "nl", "pl", "pt-BR", "ru", "uk", "tr",
                        "ar", "hi", "id", "ms", "th", "vi"])
        for language in AppLanguage.allCases { XCTAssertEqual(language.id, language.rawValue) }
        XCTAssertEqual(AppLanguage.key, "AppleLanguages")
    }

    func testNativeNameOfEveryLanguage() {
        // Case: every choice.
        // Expected: each language's own name; "Follow system" for the system choice (English without a catalog).
        let expected: [AppLanguage: String] = [
            .system: "Follow system", .english: "English", .simplifiedChinese: "简体中文", .traditionalChinese: "繁體中文",
            .japanese: "日本語", .korean: "한국어", .german: "Deutsch", .spanish: "Español", .french: "Français", .italian: "Italiano",
            .dutch: "Nederlands", .polish: "Polski", .portugueseBrazil: "Português (Brasil)", .russian: "Русский",
            .ukrainian: "Українська", .turkish: "Türkçe", .arabic: "العربية", .hindi: "हिन्दी", .indonesian: "Bahasa Indonesia",
            .malay: "Bahasa Melayu", .thai: "ไทย", .vietnamese: "Tiếng Việt",
        ]
        XCTAssertEqual(expected.count, 22)
        for language in AppLanguage.allCases { XCTAssertEqual(language.nativeName, expected[language], language.rawValue) }
    }

    // MARK: match

    func testMatchEveryShippedCodeExactly() {
        // Case: each shipped language's own code, as written, upper-cased and lower-cased.
        // Expected: it maps to that language in all three spellings.
        for language in AppLanguage.allCases where language != .system {
            XCTAssertEqual(AppLanguage.match(language.rawValue), language, language.rawValue)
            XCTAssertEqual(AppLanguage.match(language.rawValue.uppercased()), language, language.rawValue.uppercased())
            XCTAssertEqual(AppLanguage.match(language.rawValue.lowercased()), language, language.rawValue.lowercased())
        }
    }

    func testMatchChineseScriptsAndRegions() {
        // Case: Chinese identifiers with script and/or region, hyphen or underscore, any case.
        // Expected: Hant, TW, HK and MO → Traditional; everything else (bare zh, Hans, CN, SG, MY) → Simplified.
        let table: [(String, AppLanguage)] = [
            ("zh", .simplifiedChinese), ("zh-Hans", .simplifiedChinese), ("zh-Hans-CN", .simplifiedChinese), ("zh-CN", .simplifiedChinese),
            ("zh-SG", .simplifiedChinese), ("zh-MY", .simplifiedChinese), ("zh_CN", .simplifiedChinese), ("zh_Hans_CN", .simplifiedChinese),
            ("zh-Hans-HK", .simplifiedChinese), ("zh-Hans-TW", .simplifiedChinese), ("ZH-HANS", .simplifiedChinese),
            ("zh-Hant", .traditionalChinese), ("zh-Hant-TW", .traditionalChinese), ("zh-Hant-HK", .traditionalChinese),
            ("zh-Hant-MO", .traditionalChinese), ("zh-Hant-CN", .traditionalChinese), ("zh-TW", .traditionalChinese),
            ("zh-HK", .traditionalChinese), ("zh-MO", .traditionalChinese), ("zh_TW", .traditionalChinese), ("zh_HK", .traditionalChinese),
            ("zh_Hant_HK", .traditionalChinese), ("ZH-TW", .traditionalChinese), ("zh-hant", .traditionalChinese),
        ]
        for (identifier, expected) in table { XCTAssertEqual(AppLanguage.match(identifier), expected, identifier) }
    }

    func testMatchPortugueseVariants() {
        // Case: Portuguese with and without a region.
        // Expected: all map to Portuguese (Brazil), the only Portuguese FaveShare ships.
        for identifier in ["pt", "pt-BR", "pt_BR", "pt-PT", "pt_PT", "pt-AO", "PT-br"] {
            XCTAssertEqual(AppLanguage.match(identifier), .portugueseBrazil, identifier)
        }
    }

    func testMatchRegionVariantsOfOtherLanguages() {
        // Case: a regional identifier for each shipped language.
        // Expected: the region is ignored and the base language is chosen.
        let table: [(String, AppLanguage)] = [
            ("en-US", .english), ("en-GB", .english), ("en_AU", .english), ("en-001", .english),
            ("ja-JP", .japanese), ("ko-KR", .korean), ("de-DE", .german), ("de-AT", .german), ("de-CH", .german),
            ("es-ES", .spanish), ("es-MX", .spanish), ("es-419", .spanish), ("fr-FR", .french), ("fr-CA", .french),
            ("it-IT", .italian), ("it-CH", .italian), ("nl-NL", .dutch), ("nl-BE", .dutch), ("pl-PL", .polish),
            ("ru-RU", .russian), ("uk-UA", .ukrainian), ("tr-TR", .turkish), ("ar-SA", .arabic), ("ar-EG", .arabic),
            ("hi-IN", .hindi), ("id-ID", .indonesian), ("ms-MY", .malay), ("th-TH", .thai), ("vi-VN", .vietnamese),
            ("sr-Latn-RS", .system),
        ]
        for (identifier, expected) in table { XCTAssertEqual(AppLanguage.match(identifier), expected, identifier) }
    }

    func testMatchUnsupportedAndInvalidIdentifiers() {
        // Case: languages FaveShare does not ship, and malformed input.
        // Expected: `.system` for all of them (never a wrong language, never a crash).
        for identifier in ["sv", "nb-NO", "da", "fi", "he-IL", "el", "cs-CZ", "yue-Hant-HK", "fil", "", " ", "-", "--", "-en", "_zh",
                           "system", "System", "english", "xx-YY", "123", "en us", " en", "日本語", "🇯🇵", "e"] {
            XCTAssertEqual(AppLanguage.match(identifier), .system, "\"\(identifier)\"")
        }
    }

    func testMatchUsesOnlyTheLanguagePart() {
        // Case: identifiers whose language part is a shipped language followed by unusual subtags.
        // Expected: the subtags are ignored.
        XCTAssertEqual(AppLanguage.match("en-"), .english)
        XCTAssertEqual(AppLanguage.match("fr-Latn-FR-u-ca-gregory"), .french)
        XCTAssertEqual(AppLanguage.match("ja_JP@calendar=japanese"), .japanese)
        XCTAssertEqual(AppLanguage.match("de-zh-Hant"), .german)
    }

    // MARK: current

    func testCurrentIsSystemWhenNothingIsSaved() {
        // Case: an empty defaults domain, and no domain name at all.
        // Expected: `.system` in both cases.
        XCTAssertEqual(AppLanguage.current(defaults, domain: suite), .system)
        XCTAssertEqual(AppLanguage.current(defaults, domain: nil), .system)
        XCTAssertEqual(AppLanguage.current(defaults, domain: "lp-lang-test-missing-\(UUID().uuidString)"), .system)
    }

    func testCurrentReadsTheFirstSavedIdentifier() {
        // Case: AppleLanguages holds several identifiers (as the system writes it).
        // Expected: only the first one decides; an unsupported first entry means `.system`
        // even when a supported language follows.
        defaults.set(["fr-CA", "ja"], forKey: "AppleLanguages")
        XCTAssertEqual(AppLanguage.current(defaults, domain: suite), .french)
        defaults.set(["zh-Hant-HK", "en"], forKey: "AppleLanguages")
        XCTAssertEqual(AppLanguage.current(defaults, domain: suite), .traditionalChinese)
        defaults.set(["sv-SE", "ja"], forKey: "AppleLanguages")
        XCTAssertEqual(AppLanguage.current(defaults, domain: suite), .system)
    }

    func testCurrentIgnoresMalformedSavedValues() {
        // Case: AppleLanguages is an empty list, a plain string, a number, or a list of numbers.
        // Expected: `.system` each time.
        defaults.set([String](), forKey: "AppleLanguages")
        XCTAssertEqual(AppLanguage.current(defaults, domain: suite), .system, "empty list")
        defaults.set("ja", forKey: "AppleLanguages")
        XCTAssertEqual(AppLanguage.current(defaults, domain: suite), .system, "plain string")
        defaults.set(7, forKey: "AppleLanguages")
        XCTAssertEqual(AppLanguage.current(defaults, domain: suite), .system, "number")
        defaults.set([1, 2], forKey: "AppleLanguages")
        XCTAssertEqual(AppLanguage.current(defaults, domain: suite), .system, "list of numbers")
    }

    // MARK: apply

    func testApplyAndCurrentRoundTripForEveryLanguage() {
        // Case: apply each of the 22 choices in turn.
        // Expected: a language is saved as a one-element list with its code and read back as itself;
        // `.system` removes the key.
        for language in AppLanguage.allCases {
            language.apply(defaults)
            if language == .system {
                XCTAssertNil(saved(), "system removes the key")
            } else {
                XCTAssertEqual(saved(), [language.rawValue], language.rawValue)
            }
            XCTAssertEqual(AppLanguage.current(defaults, domain: suite), language, language.rawValue)
        }
    }

    func testApplySystemTwiceAndOnAnEmptyDomainIsHarmless() {
        // Case: apply `.system` when nothing is saved, then again after a language was saved.
        // Expected: no key afterwards in both cases.
        AppLanguage.system.apply(defaults)
        XCTAssertNil(saved())
        AppLanguage.korean.apply(defaults)
        AppLanguage.system.apply(defaults)
        AppLanguage.system.apply(defaults)
        XCTAssertNil(saved())
        XCTAssertEqual(AppLanguage.current(defaults, domain: suite), .system)
    }

    func testApplyLeavesOtherKeysAlone() {
        // Case: the domain holds an unrelated key; a language is applied and then reset to system.
        // Expected: the unrelated key keeps its value throughout.
        defaults.set("keep me", forKey: "unrelated")
        AppLanguage.german.apply(defaults)
        XCTAssertEqual(defaults.string(forKey: "unrelated"), "keep me")
        XCTAssertEqual(saved(), ["de"])
        AppLanguage.system.apply(defaults)
        XCTAssertEqual(defaults.string(forKey: "unrelated"), "keep me")
    }

    func testApplyReplacesTheWholeList() {
        // Case: the system wrote a three-language list; the user picks Thai in the app.
        // Expected: the list becomes exactly ["th"].
        defaults.set(["en-US", "zh-Hans-CN", "ja-JP"], forKey: "AppleLanguages")
        AppLanguage.thai.apply(defaults)
        XCTAssertEqual(saved(), ["th"])
    }

    func testAtLaunchDoesNotFollowLaterChanges() {
        // Case: read `atLaunch`, then save a different language in a test domain.
        // Expected: `atLaunch` keeps the value it had (it is read once per process), while
        // `current` for the test domain reports the new choice.
        let before = AppLanguage.atLaunch
        let other: AppLanguage = before == .japanese ? .korean : .japanese
        other.apply(defaults)
        XCTAssertEqual(AppLanguage.current(defaults, domain: suite), other)
        XCTAssertEqual(AppLanguage.atLaunch, before)
    }
}
