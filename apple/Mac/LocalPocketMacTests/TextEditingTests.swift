import XCTest
import SwiftUI
import LocalPocketKit
@testable import LocalPocketMac

/// The panel as Favorites shows it: it follows the selection.
private struct PanelUnderTest: View {
    @Environment(AppEnvironment.self) private var env
    var body: some View { if let d = env.library.detail { FavoriteDetailPanel(detail: d).id(d.id) } }
}

/// Editing a saved text in the detail panel and expanded over the window: what stays, what is
/// saved, and what ends it.
@MainActor
final class TextEditingTests: XCTestCase {
    private func make() async throws -> (core: MockCore, env: AppEnvironment, first: String, second: String) {
        let core = MockCore(deviceName: "MacBook", kind: .mac, seed: false, hasGroup: false)
        let env = startedEnv(core)
        let first = try await core.createText(title: "Pie", body: "Bake at 180", kind: .text, collectionId: nil)
        let second = try await core.createText(title: "Script", body: "ls -la", kind: .code, collectionId: nil)
        await env.library.reload()
        await select(first, env)
        return (core, env, first, second)
    }

    private func select(_ id: String, _ env: AppEnvironment) async {
        env.library.selection = [id]
        await waitUntil("detail of the selected favorite") { env.library.detail?.id == id }
    }

    func test_draft_survives_selecting_another_favorite() async throws {
        // Case: edit Pie, type, select Script, edit and type there too, go back to Pie.
        // Expected: both unsaved texts are kept, each under its own favorite; nothing is saved.
        let (core, env, first, second) = try await make()
        let lib = env.library
        lib.beginEditingBody(lib.detail!)
        lib.setBodyDraft(id: first, text: "Bake at 175")
        await select(second, env)
        lib.beginEditingBody(lib.detail!)
        lib.setBodyDraft(id: second, text: "ls -l")
        await select(first, env)
        XCTAssertEqual(lib.bodyDrafts[first]?.text, "Bake at 175")
        XCTAssertEqual(lib.bodyDrafts[second]?.text, "ls -l")
        let saved = try await core.favorite(id: first).body
        XCTAssertEqual(saved, "Bake at 180")
    }

    func test_draft_survives_other_screens_and_search() async throws {
        // Case: edit Pie and type; open History; back to All; then search for "Script" so Pie leaves the list.
        // Expected: the unsaved text is still there after each step.
        let (_, env, first, second) = try await make()
        let lib = env.library
        lib.beginEditingBody(lib.detail!)
        lib.setBodyDraft(id: first, text: "Bake at 175")
        env.show(.history)
        await settle()
        XCTAssertEqual(lib.bodyDrafts[first]?.text, "Bake at 175")
        env.show(.all)
        lib.search = "Script"
        await waitUntil("only Script") { lib.items.map(\.id) == [second] && lib.selection == [second] }
        XCTAssertEqual(lib.bodyDrafts[first]?.text, "Bake at 175")
    }

    func test_unchanged_editor_closes_when_leaving() async throws {
        // Case: open the editor on Pie, change nothing, select Script and come back.
        // Expected: the editor is closed.
        let (_, env, first, second) = try await make()
        env.library.beginEditingBody(env.library.detail!)
        await select(second, env)
        await select(first, env)
        XCTAssertNil(env.library.bodyDrafts[first])
    }

    func test_save_writes_and_closes() async throws {
        // Case: edit Pie, type, Save.
        // Expected: the core and the panel have the new text, toast "Saved", the editor is closed.
        let (core, env, first, _) = try await make()
        let lib = env.library
        lib.beginEditingBody(lib.detail!)
        lib.setBodyDraft(id: first, text: "Bake at 175")
        await lib.saveBodyDraft(id: first)
        XCTAssertNil(lib.bodyDrafts[first])
        XCTAssertEqual(lib.detail?.body, "Bake at 175")
        let saved = try await core.favorite(id: first).body
        XCTAssertEqual(saved, "Bake at 175")
        XCTAssertEqual(env.toasts.current?.message, "Saved")
    }

    func test_cancel_drops_the_draft() async throws {
        // Case: edit Pie, type, Cancel, edit again.
        // Expected: nothing saved; the editor opens with the saved text.
        let (core, env, first, _) = try await make()
        let lib = env.library
        lib.beginEditingBody(lib.detail!)
        lib.setBodyDraft(id: first, text: "Bake at 175")
        lib.cancelEditingBody(id: first)
        XCTAssertNil(lib.bodyDrafts[first])
        lib.beginEditingBody(lib.detail!)
        XCTAssertEqual(lib.bodyDrafts[first]?.text, "Bake at 180")
        let saved = try await core.favorite(id: first).body
        XCTAssertEqual(saved, "Bake at 180")
    }

    func test_failed_save_keeps_the_draft() async throws {
        // Case: save an empty text; then type again and save after the favorite was deleted for good elsewhere.
        // Expected: "Write something first." and the editor stays open; the second time an error shows and the text is still there.
        let (core, env, first, _) = try await make()
        let lib = env.library
        lib.beginEditingBody(lib.detail!)
        lib.setBodyDraft(id: first, text: " \n ")
        await lib.saveBodyDraft(id: first)
        XCTAssertEqual(env.toasts.current?.message, "Write something first.")
        XCTAssertEqual(lib.bodyDrafts[first]?.text, " \n ")
        lib.setBodyDraft(id: first, text: "Bake at 175")
        try await core.delete(ids: [first])
        try await core.purge(ids: [first])
        await lib.saveBodyDraft(id: first)
        XCTAssertNotEqual(env.toasts.current?.message, "Saved")
        XCTAssertEqual(lib.bodyDrafts[first]?.text, "Bake at 175")
    }

    func test_save_without_typing_writes_nothing() async throws {
        // Case: open the editor on Pie; another device changes Pie to "Bake at 170"; Save without typing.
        // Expected: the editor closes and "Bake at 170" stays.
        let (core, env, first, _) = try await make()
        let lib = env.library
        lib.beginEditingBody(lib.detail!)
        try await core.update(id: first, title: nil, body: "Bake at 170", notes: nil)
        await lib.saveBodyDraft(id: first)
        XCTAssertNil(lib.bodyDrafts[first])
        let saved = try await core.favorite(id: first).body
        XCTAssertEqual(saved, "Bake at 170")
    }

    func test_text_typed_during_a_save_is_kept() async throws {
        // Case: type "Bake at 175", Save, and before it is done type the old "Bake at 180" again and Save again; select Script.
        // Expected: "Bake at 175" is saved and "Bake at 180" is kept as unsaved text.
        let (core, env, first, second) = try await make()
        let lib = env.library
        lib.beginEditingBody(lib.detail!)
        lib.setBodyDraft(id: first, text: "Bake at 175")
        async let saving: Void = lib.saveBodyDraft(id: first)
        await Task.yield()
        lib.setBodyDraft(id: first, text: "Bake at 180")
        await lib.saveBodyDraft(id: first)
        await saving
        await select(second, env)
        let saved = try await core.favorite(id: first).body
        XCTAssertEqual(saved, "Bake at 175")
        XCTAssertEqual(lib.bodyDrafts[first]?.text, "Bake at 180")
    }

    func test_note_typed_before_editing_is_saved() async throws {
        // Case: the panel on screen, "Blue bag" typed in Notes, then the editor opens (and, second round, the text expands) at once.
        // Expected: the note is saved both times.
        let (core, env, first, _) = try await make()
        let lib = env.library
        let host = NSHostingView(rootView: PanelUnderTest().environment(env).frame(width: 340, height: 700))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 340, height: 700), styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        await settle(300)
        func fields(_ v: NSView) -> [NSTextField] { ((v as? NSTextField).map { [$0] } ?? []) + v.subviews.flatMap(fields) }
        func type(_ text: String) async throws {
            let field = try XCTUnwrap(fields(host).last { $0.isEditable }, "no notes field")
            window.makeFirstResponder(field)
            let editor = try XCTUnwrap(field.currentEditor())
            editor.selectAll(nil)
            (editor as? NSTextView)?.insertText(text, replacementRange: NSRange(location: NSNotFound, length: 0))
            await settle(100)
        }
        try await type("Blue bag")
        lib.beginEditingBody(lib.detail!)
        await waitUntil("the note is saved") { try await core.favorite(id: first).notes == "Blue bag" }
        lib.cancelEditingBody(id: first)
        await settle(300)
        try await type("Red bag")
        lib.setTextExpanded(true)
        await waitUntil("the second note is saved") { try await core.favorite(id: first).notes == "Red bag" }
        window.contentView = nil
    }

    func test_expand_and_collapse_keep_the_draft() async throws {
        // Case: edit Pie, type, Expand, type more, Collapse.
        // Expected: expanded shows Pie; the text typed in both places is there after collapsing; nothing saved.
        let (core, env, first, _) = try await make()
        let lib = env.library
        lib.beginEditingBody(lib.detail!)
        lib.setBodyDraft(id: first, text: "Bake at 175")
        lib.setTextExpanded(true)
        XCTAssertEqual(lib.expandedDetail?.id, first)
        lib.setBodyDraft(id: first, text: "Bake at 175 for 50 minutes")
        lib.setTextExpanded(false)
        XCTAssertNil(lib.expandedDetail)
        XCTAssertEqual(lib.bodyDrafts[first]?.text, "Bake at 175 for 50 minutes")
        let saved = try await core.favorite(id: first).body
        XCTAssertEqual(saved, "Bake at 180")
    }

    func test_save_while_expanded_stays_expanded() async throws {
        // Case: Expand, edit, Save.
        // Expected: still expanded, showing the new text.
        let (_, env, first, _) = try await make()
        let lib = env.library
        lib.setTextExpanded(true)
        lib.beginEditingBody(lib.detail!)
        lib.setBodyDraft(id: first, text: "Bake at 175")
        await lib.saveBodyDraft(id: first)
        await settle()
        XCTAssertEqual(lib.expandedDetail?.body, "Bake at 175")
        XCTAssertNil(lib.bodyDrafts[first])
    }

    func test_what_ends_expanded() async throws {
        // Case: expanded, then another favorite selected; expanded, then History; expanded, then several selected.
        // Expected: not expanded each time, and not again on coming back.
        let (_, env, first, second) = try await make()
        let lib = env.library
        lib.setTextExpanded(true)
        await select(second, env)
        XCTAssertNil(lib.expandedDetail)
        await select(first, env)
        XCTAssertNil(lib.expandedDetail)
        lib.setTextExpanded(true)
        env.show(.history)
        XCTAssertNil(lib.expandedDetail)
        env.show(.all)
        await settle()
        XCTAssertNil(lib.expandedDetail)
        await select(first, env)
        lib.setTextExpanded(true)
        lib.selection = [first, second]
        XCTAssertNil(lib.expandedDetail)
    }

    func test_expanded_ends_when_deleted_elsewhere() async throws {
        // Case: Pie is expanded with unsaved text; it is deleted on another device, then restored.
        // Expected: the window shows the list again; the unsaved text is there after restoring.
        let (core, env, first, second) = try await make()
        let lib = env.library
        lib.beginEditingBody(lib.detail!)
        lib.setBodyDraft(id: first, text: "Bake at 175")
        lib.setTextExpanded(true)
        try await core.delete(ids: [first])
        await waitUntil("the next favorite selected") { lib.selection == [second] }
        XCTAssertNil(lib.expandedDetail)
        try await core.restore(ids: [first])
        await waitUntil("Pie is back") { lib.items.contains { $0.id == first } }
        XCTAssertEqual(lib.bodyDrafts[first]?.text, "Bake at 175")
    }

    func test_only_text_and_code_expand() async throws {
        // Case: every kind.
        // Expected: text and code can be expanded, a link, image, video or file cannot.
        XCTAssertEqual([FavoriteKind.text, .code, .link, .image, .video, .file].map(\.hasTextPreview), [true, true, false, false, false, false])
        let (core, env, _, _) = try await make()
        let link = try await core.createText(title: "Menu", body: "https://school.example/menu", kind: .link, collectionId: nil)
        await env.library.reload()
        await select(link, env)
        env.library.setTextExpanded(true)
        XCTAssertNil(env.library.expandedDetail)
    }

    // MARK: Sizes on screen

    private func editorHeight(_ view: some View, _ env: AppEnvironment, _ size: NSSize) async throws -> CGFloat {
        let host = NSHostingView(rootView: view.environment(env).frame(width: size.width, height: size.height))
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size), styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        await settle(300)
        host.layoutSubtreeIfNeeded()
        func editors(_ v: NSView) -> [NSTextView] {
            ((v as? NSTextView).map { $0.isEditable && !$0.isFieldEditor ? [$0] : [] } ?? []) + v.subviews.flatMap(editors)
        }
        return try XCTUnwrap(editors(host).first?.enclosingScrollView, "no editor on screen").frame.height
    }

    func test_editor_fills_the_panel_and_the_window() async throws {
        // Case: the editor in a panel 340 × 700 and 340 × 1000, then expanded in 1180 × 740.
        // Expected: it grows with the panel (300 points more), is taller than the old limit of 240, and expanded gets at least 600.
        let (_, env, _, _) = try await make()
        let lib = env.library
        lib.beginEditingBody(lib.detail!)
        let detail = lib.detail!
        let small = try await editorHeight(FavoriteDetailPanel(detail: detail), env, NSSize(width: 340, height: 700))
        let large = try await editorHeight(FavoriteDetailPanel(detail: detail), env, NSSize(width: 340, height: 1000))
        XCTAssertGreaterThan(small, 400)
        XCTAssertEqual(large - small, 300, accuracy: 1)
        lib.setTextExpanded(true)
        let expanded = try await editorHeight(ExpandedTextView(detail: detail), env, NSSize(width: 1180, height: 740))
        XCTAssertGreaterThan(expanded, 600)
    }

    func test_text_height_in_the_panel() {
        // Case: panels 200, 310 and 900 points high.
        // Expected: at most 200, 200 and 790 points of text: never less than before, and a strip of the rest stays visible.
        XCTAssertEqual([200, 310, 900].map { PreviewBox.textHeight(panel: $0) }, [200, 200, 790])
    }
}
