import XCTest
@testable import LocalPocketKit

/// Copy of several selected items (⌘C on the Mac, Ctrl+C on Windows): `ClipCopyPlan` and its toast.
final class ClipCopyPlanTests: XCTestCase {
    private func item(_ id: String, _ kind: FavoriteKind, _ text: String = "", here: Bool = true) -> ClipCopyPlan.Item {
        ClipCopyPlan.Item(id: id, kind: kind, text: text, here: here)
    }

    func test_texts_links_and_code_are_joined_one_per_line_in_order() {
        // Case: link "https://a.example", text "milk", code "git pull" (list order).
        // Expected: text exactly "https://a.example\nmilk\ngit pull"; not a link (3 items); textIds in order;
        // no files, nothing left out, total 3; toast "Copied 3 items." (success).
        let p = ClipCopyPlan.make([item("l", .link, "https://a.example"), item("t", .text, "milk"), item("c", .code, "git pull")])
        XCTAssertEqual(p, ClipCopyPlan(text: "https://a.example\nmilk\ngit pull", link: false, textIds: ["l", "t", "c"], total: 3))
        let t = ClipCopyText.toast(p, copied: 3)
        XCTAssertEqual(t.text, "Copied 3 items.")
        XCTAssertTrue(t.success)
    }

    func test_a_single_link_is_flagged_as_a_link_and_code_is_not() {
        // Case: (1) one link; (2) one code item; (3) one link plus a not-downloaded photo.
        // Expected: (1) link true; (2) link false, text "git pull"; (3) link true, the photo skipped.
        XCTAssertTrue(ClipCopyPlan.make([item("l", .link, "https://a.example")]).link)
        let code = ClipCopyPlan.make([item("c", .code, "git pull")])
        XCTAssertFalse(code.link)
        XCTAssertEqual(code.text, "git pull")
        let p = ClipCopyPlan.make([item("l", .link, "https://a.example"), item("p", .image, here: false)])
        XCTAssertTrue(p.link)
        XCTAssertEqual(p.skipped, ["p"])
    }

    func test_one_picture_keeps_its_image_data_several_files_do_not() {
        // Case: (1) one picture; (2) picture + PDF; (3) one video; (4) two pictures, one not here.
        // Expected: imageData (1) true, (2) false, (3) false, (4) true (one picture is copied); files in order.
        XCTAssertTrue(ClipCopyPlan.make([item("p", .image)]).imageData)
        let two = ClipCopyPlan.make([item("p", .image), item("f", .file)])
        XCTAssertFalse(two.imageData)
        XCTAssertEqual(two.fileIds, ["p", "f"])
        XCTAssertFalse(ClipCopyPlan.make([item("v", .video)]).imageData)
        let four = ClipCopyPlan.make([item("a", .image, here: false), item("b", .image)])
        XCTAssertTrue(four.imageData)
        XCTAssertEqual(four.fileIds, ["b"])
        XCTAssertEqual(four.skipped, ["a"])
    }

    func test_mixed_text_and_files_copies_files_only() {
        // Case: text, picture, link, file (list order).
        // Expected: no text; files ["p", "f"]; textLeftOut 2; toast "Copied the files. Text isn't copied with them:
        // copy it on its own." (not success).
        let p = ClipCopyPlan.make([item("t", .text, "a"), item("p", .image), item("l", .link, "b"), item("f", .file)])
        XCTAssertNil(p.text)
        XCTAssertEqual(p.fileIds, ["p", "f"])
        XCTAssertEqual(p.textLeftOut, 2)
        XCTAssertFalse(p.imageData)
        let t = ClipCopyText.toast(p, copied: 2)
        XCTAssertEqual(t.text, "Copied the files. Text isn't copied with them: copy it on its own.")
        XCTAssertFalse(t.success)
    }

    func test_text_with_only_files_not_here_copies_the_text() {
        // Case: text "a", a not-downloaded picture, text "b".
        // Expected: text "a\nb"; skipped ["p"]; textLeftOut 0; toast for 2 copied of 3:
        // "Copied 2 of 3. The others aren't on this Mac."
        let p = ClipCopyPlan.make([item("a", .text, "a"), item("p", .image, here: false), item("b", .text, "b")])
        XCTAssertEqual(p.text, "a\nb")
        XCTAssertEqual(p.skipped, ["p"])
        XCTAssertEqual(p.textLeftOut, 0)
        XCTAssertEqual(ClipCopyText.toast(p, copied: 2).text, "Copied 2 of 3. The others aren't on this Mac.")
    }

    func test_nothing_here() {
        // Case: two files, neither here.
        // Expected: empty plan (no text, no files), both skipped; toast "None of these are on this Mac." (not success).
        let p = ClipCopyPlan.make([item("a", .file, here: false), item("b", .video, here: false)])
        XCTAssertEqual(p, ClipCopyPlan(skipped: ["a", "b"], total: 2))
        let t = ClipCopyText.toast(p, copied: 0)
        XCTAssertEqual(t.text, "None of these are on this Mac.")
        XCTAssertFalse(t.success)
    }

    func test_a_file_that_vanished_at_write_time_counts_as_not_copied() {
        // Case: plan for three files; only two could be written.
        // Expected: "Copied 2 of 3. The others aren't on this Mac."
        let p = ClipCopyPlan.make([item("a", .file), item("b", .file), item("c", .file)])
        XCTAssertEqual(ClipCopyText.toast(p, copied: 2).text, "Copied 2 of 3. The others aren't on this Mac.")
    }

    func test_history_clip_items() {
        // Case: History clips: text; own file; received picture downloaded; received picture not downloaded;
        // name-only file; file whose original is missing.
        // Expected: here = true, true, true, false, false, false.
        let exp = Date().addingTimeInterval(3600)
        func c(_ kind: FavoriteKind, missing: Bool = false, nameOnly: Bool = false, received: ReceivedFile? = nil) -> HistoryClip {
            HistoryClip(id: "x", kind: kind, text: "t", sourceApp: nil, copiedAt: Date(), byteSize: 1, storedAs: "", pinned: false,
                        sourceMissing: missing, favorited: false, nameOnly: nameOnly, fromDevice: received == nil ? nil : "iPhone",
                        receivedFile: received)
        }
        let clips = [c(.text), c(.file), c(.image, received: ReceivedFile(requested: true, downloaded: true, expiresAt: exp)),
                     c(.image, received: ReceivedFile(requested: false, downloaded: false, expiresAt: exp)),
                     c(.file, nameOnly: true), c(.file, missing: true)]
        XCTAssertEqual(clips.map { ClipCopyPlan.item($0).here }, [true, true, true, false, false, false])
    }
}
