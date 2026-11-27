import XCTest
import SwiftUI
import LocalPocketKit
@testable import LocalPocketMac

/// Logic behind the list rows, the inspector, the quick panel and History's default selection.
@MainActor
final class DesignTests: XCTestCase {
    private func item(_ kind: FavoriteKind = .text, title: String, subtitle: String, delivery: DeliveryState = .synced,
                      local: AssetLocalState = .none) -> FavoriteSummary {
        FavoriteSummary(id: "f1", kind: kind, title: title, subtitle: subtitle, collectionId: nil, pinned: false,
                        delivery: delivery, localState: local, byteSize: nil, thumbnailURL: nil, updatedAt: Date())
    }

    // MARK: Row text

    func testRowDetailDoesNotRepeatTheTitle() {
        // Title = the whole text: say what it is instead of the same words again.
        XCTAssertEqual(Fmt.rowDetail(item(title: "可以了", subtitle: "可以了")), FavoriteKind.text.localizedName)
        XCTAssertEqual(Fmt.rowDetail(item(.code, title: "npm run build", subtitle: "npm run build")), FavoriteKind.code.localizedName)
        // Title = the start of the text: continue where the title stops.
        XCTAssertEqual(Fmt.rowDetail(item(title: "In the clipboard History on the iPhone...",
                                          subtitle: "In the clipboard History on the iPhone, images and files have no thumbnails.")),
                       "…images and files have no thumbnails.")
        XCTAssertEqual(Fmt.rowDetail(item(title: "在这边，平常生活，", subtitle: "在这边，平常生活， 别有其他事情")), "…别有其他事情")
        // A title longer than the excerpt (the excerpt was cut): still the same words.
        XCTAssertEqual(Fmt.rowDetail(item(title: "Orders ship within 2 business days", subtitle: "Orders ship within")), FavoriteKind.text.localizedName)
    }

    func testRowDetailKeepsUnrelatedSubtitles() {
        XCTAssertEqual(Fmt.rowDetail(item(title: "Company intro, short", subtitle: "Northwind Studio designs furniture.")),
                       "Northwind Studio designs furniture.")
        XCTAssertEqual(Fmt.rowDetail(item(.link, title: "Pricing page", subtitle: "https://northwind.example/pricing")),
                       "https://northwind.example/pricing")
        // Files: the subtitle is file info, never compared with the title.
        XCTAssertEqual(Fmt.rowDetail(item(.file, title: "PDF", subtitle: "PDF · 6 pages · 2.4 MB")), "PDF · 6 pages · 2.4 MB")
    }

    func testRowDate() {
        var cal = Calendar(identifier: .gregorian)
        cal.timeZone = TimeZone(identifier: "UTC")!
        let now = cal.date(from: DateComponents(year: 2026, month: 11, day: 26, hour: 15))!
        let today = cal.date(from: DateComponents(year: 2026, month: 11, day: 26, hour: 9, minute: 5))!
        let thisYear = cal.date(from: DateComponents(year: 2026, month: 3, day: 2, hour: 9))!
        let lastYear = cal.date(from: DateComponents(year: 2025, month: 3, day: 2, hour: 9))!
        XCTAssertEqual(Fmt.rowDate(today, now: now, calendar: cal), today.formatted(date: .omitted, time: .shortened))
        XCTAssertEqual(Fmt.rowDate(thisYear, now: now, calendar: cal), thisYear.formatted(.dateTime.month(.abbreviated).day()))
        XCTAssertEqual(Fmt.rowDate(lastYear, now: now, calendar: cal), lastYear.formatted(.dateTime.year().month(.abbreviated).day()))
    }

    // MARK: Status badge

    func testBadgeOnlyWhenSomethingNeedsAttention() {
        let t = "t", s = "s"
        XCTAssertFalse(FavoriteRow.showsBadge(item(title: t, subtitle: s, delivery: .synced), showOnlyHere: true), "the normal state is silent")
        XCTAssertTrue(FavoriteRow.showsBadge(item(title: t, subtitle: s, delivery: .waiting), showOnlyHere: false))
        XCTAssertTrue(FavoriteRow.showsBadge(item(title: t, subtitle: s, delivery: .sending), showOnlyHere: false))
        XCTAssertTrue(FavoriteRow.showsBadge(item(title: t, subtitle: s, delivery: .conflict), showOnlyHere: false))
        // "Only here" on every row of a library with no other device is noise.
        XCTAssertFalse(FavoriteRow.showsBadge(item(title: t, subtitle: s, delivery: .onlyHere), showOnlyHere: false))
        XCTAssertTrue(FavoriteRow.showsBadge(item(title: t, subtitle: s, delivery: .onlyHere), showOnlyHere: true))
        // A file that is not on this Mac says so even when synced.
        XCTAssertTrue(FavoriteRow.showsBadge(item(.file, title: t, subtitle: s, delivery: .synced, local: .remote), showOnlyHere: false))
    }

    // MARK: Collections

    func testCollectionGlyph() {
        let plain = CollectionGlyph.split("sales kit")
        XCTAssertEqual(plain.glyph, "S")
        XCTAssertEqual(plain.title, "sales kit")
        XCTAssertFalse(plain.emoji)
        let emoji = CollectionGlyph.split("🍲 Recipes")
        XCTAssertEqual(emoji.glyph, "🍲")
        XCTAssertEqual(emoji.title, "Recipes")
        XCTAssertTrue(emoji.emoji)
        XCTAssertEqual(CollectionGlyph.split("团队").glyph, "团")
        XCTAssertEqual(CollectionGlyph.split("2026 trips").glyph, "2", "a digit is a letter here, not an emoji")
        XCTAssertEqual(CollectionGlyph.split("🍲").title, "🍲", "an emoji-only name keeps its name")
    }

    // MARK: Inspector width

    func testInspectorWidthStaysInBounds() {
        typealias Split = InspectorSplit<EmptyView, EmptyView>
        XCTAssertEqual(Split.clamp(340, total: 964), 340)
        XCTAssertEqual(Split.clamp(100, total: 964), Split.minWidth)
        XCTAssertEqual(Split.clamp(2000, total: 2400), Split.maxWidth)
        // A narrow window gives the list its minimum before the inspector grows.
        XCTAssertEqual(Split.clamp(500, total: 900), 900 - Split.minMain)
        XCTAssertEqual(Split.clamp(500, total: 600), Split.minWidth, "never below the minimum, even in the smallest window")
    }

    // MARK: Quick panel

    func testQuickPanelIsAsTallAsItsResults() {
        XCTAssertEqual(QuickPanelView.listHeight(rows: 1), QuickPanelView.rowHeight)
        XCTAssertEqual(QuickPanelView.listHeight(rows: 3), 3 * QuickPanelView.rowHeight + 2 * QuickPanelView.rowGap)
        XCTAssertEqual(QuickPanelView.listHeight(rows: 40), QuickPanelView.listHeight(rows: QuickPanelView.maxRows), "long lists scroll")
        XCTAssertGreaterThan(QuickPanelView.listHeight(rows: 0), QuickPanelView.rowHeight, "room for the No match note")
        // The card (search + list + hints + paddings) always fits the panel window.
        XCTAssertLessThan(QuickPanelView.listHeight(rows: 40) + 140, QuickPanelController.size.height)
    }

    // MARK: History selection

    func testHistorySelectsAVisibleClip() async {
        let core = MockCore(deviceName: "MacBook", kind: .mac)
        let h = HistoryModel(core: core, toasts: ToastCenter(), status: SyncStatusModel(core: core))
        await h.refresh()
        XCTAssertFalse(h.clips.isEmpty)
        XCTAssertEqual(h.selection, [h.visibleClips[0].id], "the side panel has something to show from the start")

        // A selection the user made is kept across refreshes.
        let second = h.visibleClips[1].id
        h.selection = [second]
        await h.refresh()
        XCTAssertEqual(h.selection, [second])

        // A filter that hides the selected clip moves the selection to a clip that is shown.
        h.kindFilter = .links
        XCTAssertEqual(h.selection.count, 1)
        XCTAssertTrue(h.visibleClips.contains { h.selection.contains($0.id) })

        // Removing the selected clip selects another one.
        let removed = h.selection.first!
        await h.remove(ids: [removed])
        XCTAssertFalse(h.selection.contains(removed))
        h.kindFilter = .all
        XCTAssertEqual(h.selection.count, 1)
    }
}
