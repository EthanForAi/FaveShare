import XCTest
import LocalPocketKit
import LocalPocketRustCore
import LocalPocketPlatform
@testable import LocalPocketiOS

/// Settings › History › "Keep History for" on the iPhone: the Mac's choices and words, saved per
/// device through the app model, kept by the real core across a restart.
@MainActor
final class HistoryRetentionTests: XCTestCase {
    private var dirs: [URL] = []

    override func tearDown() async throws {
        for d in dirs { try? FileManager.default.removeItem(at: d) }
        dirs = []
    }

    func testChoicesAreTheMacsAndKeepAnUnusualStoredValue() {
        // Case: the picker's choices when the stored value is each standard one, 14 and 365.
        // Expected: [1, 7, 30, 90, 0] for a standard value; 14 and 365 are added in order, Forever (0) stays last.
        for d in [1, 7, 30, 90, 0] { XCTAssertEqual(HistoryRetention.choices(current: d), [1, 7, 30, 90, 0], "\(d)") }
        XCTAssertEqual(HistoryRetention.choices(current: 14), [1, 7, 14, 30, 90, 0])
        XCTAssertEqual(HistoryRetention.choices(current: 365), [1, 7, 30, 90, 365, 0])
    }

    func testLabelsInEnglish() {
        // Case: each choice's label (tests run in English).
        // Expected: "1 day", "7 days", "30 days", "90 days", "Forever"; 14 → "14 days".
        XCTAssertEqual([1, 7, 30, 90, 0].map(HistoryRetention.label), ["1 day", "7 days", "30 days", "90 days", "Forever"])
        XCTAssertEqual(HistoryRetention.label(14), "14 days")
    }

    func testEveryLanguageHasTheRetentionWords() throws {
        // Case: the four strings copied from the Mac catalog, in all 20 translated languages of the iPhone app.
        // Expected: each language translates each key (not missing); "%lld days" keeps its number placeholder;
        // Simplified Chinese reads 历史记录保留 / 1 天 / %lld 天 / 永久, like the Mac.
        let langs = ["ar", "de", "es", "fr", "hi", "id", "it", "ja", "ko", "ms", "nl", "pl", "pt-BR", "ru", "th", "tr", "uk",
                     "vi", "zh-Hans", "zh-Hant"]
        func bundle(_ l: String) throws -> Bundle {
            try XCTUnwrap((Bundle(for: AppModel.self).url(forResource: l, withExtension: "lproj")
                ?? Bundle.main.url(forResource: l, withExtension: "lproj")).flatMap(Bundle.init(url:)), l)
        }
        for l in langs {
            let b = try bundle(l)
            for key in ["Keep History for", "1 day", "%lld days", "Forever"] {
                let v = b.localizedString(forKey: key, value: "<missing>", table: nil)
                XCTAssertNotEqual(v, "<missing>", "\(l): \(key)")
                XCTAssertFalse(v.isEmpty, "\(l): \(key)")
                if key == "%lld days" { XCTAssertTrue(v.contains("%lld"), "\(l): \(v)") }
            }
        }
        let zh = try bundle("zh-Hans")
        XCTAssertEqual(["Keep History for", "1 day", "%lld days", "Forever"].map { zh.localizedString(forKey: $0, value: nil, table: nil) },
                       ["历史记录保留", "1 天", "%lld 天", "永久"])
    }

    func testPickingAChoiceSavesItAndNothingElse() async throws {
        // Case: a fresh iPhone (mock core) shows the default; the person picks 7 days, then Forever.
        // Expected: the default is 1 day; after each pick the core's historyRetentionDays is 7, then 0, and every other
        // setting is unchanged (Download automatically stays Always, clipboard sharing stays on).
        let core = MockCore(deviceName: "iPhone", kind: .iphone)
        let model = AppTest.model(core)
        await model.start()
        XCTAssertEqual(model.settings.historyRetentionDays, 1)
        let before = try await core.settings()
        model.updateSettings { $0.historyRetentionDays = 7 }
        await AppTest.eventually("saved 7") { try await core.settings().historyRetentionDays == 7 }
        model.updateSettings { $0.historyRetentionDays = 0 }
        await AppTest.eventually("saved Forever") { try await core.settings().historyRetentionDays == 0 }
        var after = try await core.settings()
        after.historyRetentionDays = before.historyRetentionDays
        XCTAssertEqual(after, before)
    }

    func testTheRealCoreKeepsThePhonesChoiceAfterARestart() async throws {
        // Case: an iPhone on the real core picks 90 days in Settings; the app is closed and opened again on the same data.
        // Expected: the reopened core reports 90 (only this device's value; nothing else changed: Download automatically
        // is still Always).
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("lp-ios-retention-\(UUID().uuidString)", isDirectory: true)
        dirs.append(dir)
        let secrets = InMemorySecretStore()
        let first = try RustCore.make(dataDirectory: dir, deviceName: "iPhone", kind: .iphone, secrets: secrets,
                                      options: .init(thumbnails: false, testMode: true))
        let model = AppTest.model(first)
        await model.start()
        XCTAssertEqual(model.settings.historyRetentionDays, 1)
        model.updateSettings { $0.historyRetentionDays = 90 }
        await AppTest.eventually("saved 90") { try await first.settings().historyRetentionDays == 90 }
        await first.shutdown()
        let again = try RustCore.make(dataDirectory: dir, deviceName: "iPhone", kind: .iphone, secrets: secrets,
                                      options: .init(thumbnails: false, testMode: true))
        let s = try await again.settings()
        XCTAssertEqual(s.historyRetentionDays, 90)
        XCTAssertEqual(s.phoneAutoDownloadMB, -1)
        await again.shutdown()
    }
}
