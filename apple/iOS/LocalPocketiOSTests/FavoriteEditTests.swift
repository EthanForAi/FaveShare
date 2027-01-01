import XCTest
import LocalPocketKit
@testable import LocalPocketiOS

/// The Edit sheet of a favorite while another device changes the same favorite.
@MainActor
final class FavoriteEditTests: XCTestCase {
    private func make() async throws -> (core: MockCore, id: String, edit: FavoriteEdit) {
        let core = MockCore(deviceName: "iPhone", kind: .iphone, seed: false, hasGroup: false)
        let id = try await core.createText(title: "Pie", body: "Bake at 180", kind: .text, collectionId: nil)
        return (core, id, FavoriteEdit(try await core.favorite(id: id)))
    }

    func test_save_keeps_what_another_device_wrote_meanwhile() async throws {
        // Case: the sheet is open with "Bake at 175" typed; another device changes the text to "Bake at 170"; Save.
        // Expected: neither text is lost: "Edited on both devices" with "Bake at 175" and "Bake at 170".
        var (core, id, edit) = try await make()
        edit.body = "Bake at 175"
        try await core.update(id: id, title: nil, body: "Bake at 170", notes: nil)
        try await edit.save(to: core)
        let d = try await core.favorite(id: id)
        XCTAssertEqual(d.body, "Bake at 175")
        XCTAssertEqual(d.conflict.map { [$0.a.text, $0.b.text] }, ["Bake at 175", "Bake at 170"])
    }

    func test_only_what_was_changed_is_saved() async throws {
        // Case: only the title is changed to "Apple pie"; another device changes the text and the notes; Save.
        //       Then the sheet again, nothing changed in it; another device changes the title; Save.
        // Expected: "Apple pie" with the other device's text and notes, no conflict; then the other device's title.
        var (core, id, edit) = try await make()
        edit.title = "Apple pie"
        try await core.update(id: id, title: nil, body: "Bake at 170", notes: "Use butter")
        try await edit.save(to: core)
        var d = try await core.favorite(id: id)
        XCTAssertEqual([d.summary.title, d.body, d.notes], ["Apple pie", "Bake at 170", "Use butter"])
        XCTAssertNil(d.conflict)
        let untouched = FavoriteEdit(d)
        try await core.update(id: id, title: "Plum pie", body: nil, notes: nil)
        try await untouched.save(to: core)
        d = try await core.favorite(id: id)
        XCTAssertEqual(d.summary.title, "Plum pie")
    }
}
