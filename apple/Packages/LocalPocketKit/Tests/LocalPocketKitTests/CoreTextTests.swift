import XCTest
@testable import LocalPocketKit

/// `CoreText`: every code → wording mapping. Unit tests have no String Catalog, so the result is
/// the exact English text.
final class CoreTextTests: XCTestCase {

    func testLookupReturnsTheKeyWithoutACatalog() {
        // Case: any key, including an empty one and one with format characters.
        // Expected: the key itself, unchanged.
        XCTAssertEqual(CoreText.l("Saved here"), "Saved here")
        XCTAssertEqual(CoreText.l(""), "")
        XCTAssertEqual(CoreText.l("100% done · %lld", comment: "ignored"), "100% done · %lld")
        XCTAssertEqual(CoreText.l("课程介绍"), "课程介绍")
    }

    func testFormatFillsArguments() {
        // Case: format keys with an integer, a string, both, and an escaped percent sign.
        // Expected: standard String(format:) substitution.
        XCTAssertEqual(CoreText.f("Text · %lld bytes", Int64(0)), "Text · 0 bytes")
        XCTAssertEqual(CoreText.f("(%@ version)", "iPhone"), "(iPhone version)")
        XCTAssertEqual(CoreText.f("%@ has %lld", "Mac", Int64(-3)), "Mac has -3")
        XCTAssertEqual(CoreText.f("Downloading… %lld%%", Int64(100)), "Downloading… 100%")
        XCTAssertEqual(CoreText.f("No arguments"), "No arguments")
    }

    func testDeliveryWordingForEveryCode() {
        // Case: each of the 12 delivery codes without a percentage.
        // Expected: the exact line shown in "Where it lives"; `.other` has no wording.
        let table: [(DeliveryCode, String)] = [
            (.savedHere, "Saved here"), (.upToDate, "Up to date"), (.sending, "Sending…"), (.waitingForWiFi, "Waiting for Wi-Fi"),
            (.offline, "Offline · catches up when it is back"), (.downloadsWhenOpened, "Downloads when opened"),
            (.downloading, "Downloading…"), (.differentVersion, "Has a different version"), (.notPaired, "Not paired"),
            (.paused, "Sync paused"), (.updateRequired, "Needs a FaveShare update"), (.other, ""),
        ]
        XCTAssertEqual(table.count, 12)
        for (code, text) in table { XCTAssertEqual(CoreText.delivery(code), text, code.rawValue) }
    }

    func testDeliveryPercentOnlyAffectsDownloading() {
        // Case: a percentage passed with `.downloading` (0, 1, 42, 100) and with other codes.
        // Expected: "Downloading… N%" for downloading; other codes ignore the percentage.
        XCTAssertEqual(CoreText.delivery(.downloading, percent: 0), "Downloading… 0%")
        XCTAssertEqual(CoreText.delivery(.downloading, percent: 1), "Downloading… 1%")
        XCTAssertEqual(CoreText.delivery(.downloading, percent: 42), "Downloading… 42%")
        XCTAssertEqual(CoreText.delivery(.downloading, percent: 100), "Downloading… 100%")
        XCTAssertEqual(CoreText.delivery(.savedHere, percent: 50), "Saved here")
        XCTAssertEqual(CoreText.delivery(.sending, percent: 50), "Sending…")
        XCTAssertEqual(CoreText.delivery(.other, percent: 50), "")
    }

    func testMemberWordingForEveryCodeOnlineStateAndPendingCount() {
        // Case: each of the 9 member status codes × online yes/no × pending changes 0 and 3.
        // Expected: `online` only changes upToDate and connected; `pendingChanges` only changes sending.
        // Rows: (code, online, pending, expected).
        let table: [(MemberStatusCode, Bool, Int, String)] = [
            (.thisDevice, true, 0, "This device"), (.thisDevice, false, 3, "This device"),
            (.upToDate, true, 0, "Nearby · up to date"), (.upToDate, false, 0, "Up to date"), (.upToDate, true, 3, "Nearby · up to date"),
            (.sending, true, 0, "Nearby · sending…"), (.sending, true, 3, "Nearby · sending 3 changes"),
            (.sending, false, 0, "Nearby · sending…"), (.sending, false, 3, "Nearby · sending 3 changes"),
            (.sending, true, 1, "Nearby · sending 1 changes"), (.sending, true, -2, "Nearby · sending…"),
            (.waitingForNetwork, true, 0, "Off Wi-Fi · catches up when it is back"), (.waitingForNetwork, false, 3, "Off Wi-Fi · catches up when it is back"),
            (.paused, true, 0, "Sync paused"), (.paused, false, 3, "Sync paused"),
            (.offline, true, 0, "Not nearby · catches up when it is back"), (.offline, false, 3, "Not nearby · catches up when it is back"),
            (.updateRequired, true, 0, "Needs a FaveShare update"), (.updateRequired, false, 3, "Needs a FaveShare update"),
            (.receiving, true, 0, "Receiving…"), (.receiving, false, 3, "Receiving…"),
            (.connected, true, 0, "Nearby"), (.connected, false, 0, "Not nearby"), (.connected, true, 3, "Nearby"),
        ]
        for (code, online, pending, text) in table {
            XCTAssertEqual(CoreText.member(code, online: online, pendingChanges: pending), text, "\(code) online=\(online) pending=\(pending)")
        }
        XCTAssertEqual(CoreText.member(.sending, online: true), "Nearby · sending…", "pendingChanges defaults to 0")
    }

    func testFixedWords() {
        // Case: the fixed labels.
        // Expected: their exact English text.
        XCTAssertEqual(CoreText.thisDevice, "This device")
        XCTAssertEqual(CoreText.unsorted, "Unsorted")
        XCTAssertEqual(CoreText.storedReference, "Reference only · 0 bytes copied")
        XCTAssertEqual(CoreText.storedReferenceMissing, "Reference — source missing")
        XCTAssertEqual(CoreText.storedNameOnly, "File name only · drag it in to save")
        XCTAssertEqual(CoreText.storedExpired, "Temporary copy expired")
    }

    func testKindWordForEveryKind() {
        // Case: each favorite kind.
        // Expected: the capitalised type word used at the start of list subtitles.
        let table: [(FavoriteKind, String)] = [(.text, "Text"), (.link, "Link"), (.image, "Image"), (.video, "Video"), (.file, "File"), (.code, "Code")]
        for (kind, word) in table { XCTAssertEqual(CoreText.kindWord(kind), word) }
        XCTAssertEqual(Set(FavoriteKind.allCases.map(CoreText.kindWord)).count, 6, "every kind has its own word")
    }

    func testHistoryStoredAsWording() {
        // Case: character and byte counts 0, 1, large; a formatted size string.
        // Expected: the count or size is inserted verbatim (no pluralisation in English fallback).
        XCTAssertEqual(CoreText.storedTextCharacters(0), "Text · 0 characters")
        XCTAssertEqual(CoreText.storedTextCharacters(1), "Text · 1 characters")
        XCTAssertEqual(CoreText.storedTextCharacters(1_000_000), "Text · 1000000 characters")
        XCTAssertEqual(CoreText.storedTextBytes(0), "Text · 0 bytes")
        XCTAssertEqual(CoreText.storedTextBytes(9_000_000_000), "Text · 9000000000 bytes")
        XCTAssertEqual(CoreText.storedCachedCopy(""), "Temporary copy ·  · cleared after 7 days")
        XCTAssertEqual(CoreText.storedCachedCopy("1,2 Mo"), "Temporary copy · 1,2 Mo · cleared after 7 days")
        XCTAssertEqual(CoreText.storedCachedCopy("100% %@"), "Temporary copy · 100% %@ · cleared after 7 days", "the size is data, not a format")
    }
}
