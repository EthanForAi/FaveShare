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

    func test_save_keeps_what_another_device_wrote_meanwhile() async throws {
        // Case: edit Pie ("Bake at 180") and type "Bake at 175"; another device changes Pie to "Bake at 170"; Save.
        // Expected: neither text is lost: the panel shows "Edited on both devices" with "Bake at 175" and "Bake at 170".
        let (core, env, first, _) = try await make()
        let lib = env.library
        lib.beginEditingBody(lib.detail!)
        lib.setBodyDraft(id: first, text: "Bake at 175")
        try await core.update(id: first, title: nil, body: "Bake at 170", notes: nil)
        await waitUntil("the other text is here") { lib.detail?.body == "Bake at 170" }
        await lib.saveBodyDraft(id: first)
        let d = try await core.favorite(id: first)
        XCTAssertEqual(d.body, "Bake at 175")
        XCTAssertEqual(d.conflict.map { [$0.a.text, $0.b.text] }, ["Bake at 175", "Bake at 170"])
    }

    func test_a_choice_made_while_editing_is_not_asked_again() async throws {
        // Case: edit Pie and type; "Bake at 160" and "Bake at 170" arrive as a conflict; Keep "Bake at 170"; Save.
        // Expected: the typed text is saved and there is no conflict: both were seen.
        let (core, env, first, _) = try await make()
        let lib = env.library
        let start = lib.detail!
        lib.beginEditingBody(start)
        lib.setBodyDraft(id: first, text: "Bake at 175")
        try await core.update(id: first, title: nil, body: "Bake at 170", notes: nil)
        try await core.saveEdit(from: start, title: nil, body: "Bake at 160", notes: nil)
        await waitUntil("the conflict is on screen") { lib.detail?.conflict != nil }
        await lib.resolveConflict(id: first, choice: .b)
        await waitUntil("the chosen text") { lib.detail?.body == "Bake at 170" && lib.detail?.conflict == nil }
        await lib.saveBodyDraft(id: first)
        let d = try await core.favorite(id: first)
        XCTAssertEqual(d.body, "Bake at 175")
        XCTAssertNil(d.conflict)
    }

    func test_keep_both_while_editing_loses_neither() async throws {
        // Case: edit Pie and type; "Bake at 160" and "Bake at 170" arrive as a conflict; Keep both; Save.
        // Expected: "Bake at 170" is a favorite of its own; Pie has the typed text and "Edited on both devices" with "Bake at 160".
        let (core, env, first, _) = try await make()
        let lib = env.library
        let start = lib.detail!
        lib.beginEditingBody(start)
        lib.setBodyDraft(id: first, text: "Bake at 175")
        try await core.update(id: first, title: nil, body: "Bake at 170", notes: nil)
        try await core.saveEdit(from: start, title: nil, body: "Bake at 160", notes: nil)
        await waitUntil("the conflict is on screen") { lib.detail?.conflict != nil }
        await lib.resolveConflict(id: first, choice: .keepBoth)
        await waitUntil("the copy") { lib.items.contains { $0.subtitle == "Bake at 170" } && lib.detail?.conflict == nil }
        await lib.saveBodyDraft(id: first)
        let d = try await core.favorite(id: first)
        XCTAssertEqual(d.conflict.map { [$0.a.text, $0.b.text] }, ["Bake at 175", "Bake at 160"])
    }

    func test_text_typed_during_a_save_is_kept() async throws {
        // Case: type "Bake at 175", Save, and before it is done type the old "Bake at 180" again and Save again; select Script.
        // Expected: "Bake at 175" is saved and "Bake at 180" is kept as unsaved text.
        let (core, env, first, second) = try await make()
        let lib = env.library
        lib.beginEditingBody(lib.detail!)
        lib.setBodyDraft(id: first, text: "Bake at 175")
        let saving = Task { await lib.saveBodyDraft(id: first) }
        while !lib.savingBodies.contains(first) { await Task.yield() }
        lib.setBodyDraft(id: first, text: "Bake at 180")
        await lib.saveBodyDraft(id: first)
        await saving.value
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

    // MARK: Title and notes

    /// The panel in a window, its title and notes fields, and the keyboard in one of them.
    @MainActor private final class Panel {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 340, height: 700), styleMask: [.titled], backing: .buffered, defer: false)

        init(_ env: AppEnvironment) async {
            window.isReleasedWhenClosed = false
            window.contentView = NSHostingView(rootView: PanelUnderTest().environment(env).frame(width: 340, height: 700))
            await settle(300)
        }

        private var fields: [NSTextField] {
            func all(_ v: NSView) -> [NSTextField] { ((v as? NSTextField).map { [$0] } ?? []) + v.subviews.flatMap(all) }
            return all(window.contentView!).filter(\.isEditable)
        }
        var title: NSTextField { get throws { try XCTUnwrap(fields.first, "no title field") } }
        var notes: NSTextField { get throws { try XCTUnwrap(fields.last, "no notes field") } }

        func click(_ field: NSTextField) async {
            XCTAssertTrue(window.makeFirstResponder(field))
            await settle(150)
        }
        func type(_ text: String, into field: NSTextField) async throws {
            await click(field)
            let editor = try XCTUnwrap(field.currentEditor() as? NSTextView)
            editor.selectAll(nil)
            editor.insertText(text, replacementRange: NSRange(location: NSNotFound, length: 0))
            await settle(100)
        }
        func leave() async {
            window.makeFirstResponder(nil)
            await settle(300)
        }
    }

    private func conflict(_ d: FavoriteDetail) -> [String]? { d.conflict.map { [$0.field, $0.a.text, $0.b.text] } }

    func test_clicking_into_title_or_notes_writes_nothing() async throws {
        // Case: click into the title, type nothing; "Apple pie" arrives from another device; click away. The same with the notes and "Two eggs".
        // Expected: both stay as the other device wrote them, without a conflict, and the fields show them.
        let (core, env, first, _) = try await make()
        let panel = await Panel(env)
        await panel.click(try panel.title)
        try await core.update(id: first, title: "Apple pie", body: nil, notes: nil)
        await waitUntil("the new title") { env.library.detail?.summary.title == "Apple pie" }
        await panel.leave()
        var d = try await core.favorite(id: first)
        XCTAssertEqual(d.summary.title, "Apple pie")
        XCTAssertNil(conflict(d))
        XCTAssertEqual(try panel.title.stringValue, "Apple pie")

        await panel.click(try panel.notes)
        try await core.update(id: first, title: nil, body: nil, notes: "Two eggs")
        await waitUntil("the new notes") { env.library.detail?.notes == "Two eggs" }
        await panel.leave()
        d = try await core.favorite(id: first)
        XCTAssertEqual(d.notes, "Two eggs")
        XCTAssertEqual(try panel.notes.stringValue, "Two eggs")
        panel.window.contentView = nil
    }

    func test_notes_without_typing_are_not_written_when_the_editor_opens() async throws {
        // Case: click into the notes, type nothing; "Two eggs" arrives; Edit text; Cancel.
        // Expected: the notes stay "Two eggs", and the field shows them.
        let (core, env, first, _) = try await make()
        let lib = env.library
        let panel = await Panel(env)
        await panel.click(try panel.notes)
        try await core.update(id: first, title: nil, body: nil, notes: "Two eggs")
        await waitUntil("the new notes") { lib.detail?.notes == "Two eggs" }
        lib.beginEditingBody(lib.detail!)
        await settle(300)
        lib.cancelEditingBody(id: first)
        await settle(300)
        let d = try await core.favorite(id: first)
        XCTAssertEqual(d.notes, "Two eggs")
        XCTAssertEqual(try panel.notes.stringValue, "Two eggs")
        panel.window.contentView = nil
    }

    func test_a_typed_title_keeps_what_another_device_wrote_meanwhile() async throws {
        // Case: type the title "Cherry pie"; "Apple pie" arrives from another device; click away.
        // Expected: neither is lost: "Edited on both devices" with the titles "Cherry pie" and "Apple pie".
        let (core, env, first, _) = try await make()
        let panel = await Panel(env)
        try await panel.type("Cherry pie", into: try panel.title)
        try await core.update(id: first, title: "Apple pie", body: nil, notes: nil)
        await waitUntil("the new title") { env.library.detail?.summary.title == "Apple pie" }
        await panel.leave()
        let d = try await core.favorite(id: first)
        XCTAssertEqual(d.summary.title, "Cherry pie")
        XCTAssertEqual(conflict(d), ["title", "Cherry pie", "Apple pie"])
        panel.window.contentView = nil
    }

    func test_a_title_saved_with_return_is_not_written_again() async throws {
        // Case: type "Cherry pie" and press Return; then "Apple pie" arrives from another device; click away.
        // Expected: Return saves "Cherry pie" without a conflict; clicking away leaves "Apple pie", also without one.
        let (core, env, first, _) = try await make()
        let panel = await Panel(env)
        try await panel.type("Cherry pie", into: try panel.title)
        (panel.window.firstResponder as? NSTextView)?.insertNewline(nil)
        await waitUntil("saved") { try await core.favorite(id: first).summary.title == "Cherry pie" }
        await waitUntil("on screen") { env.library.detail?.summary.title == "Cherry pie" }
        XCTAssertNil(conflict(env.library.detail!))
        try await core.update(id: first, title: "Apple pie", body: nil, notes: nil)
        await waitUntil("the new title") { env.library.detail?.summary.title == "Apple pie" }
        await panel.leave()
        let d = try await core.favorite(id: first)
        XCTAssertEqual(d.summary.title, "Apple pie")
        XCTAssertNil(conflict(d))
        XCTAssertEqual(try panel.title.stringValue, "Apple pie")
        panel.window.contentView = nil
    }

    func test_a_failed_save_of_title_or_notes_is_tried_again() async throws {
        // Case: type a title, click away while the disk is full; click into it and away again once there is room. The same with a note.
        // Expected: the first time an error shows and nothing is saved; the second time it is saved, without a conflict.
        let (core, env, first, _) = try await make()
        let panel = await Panel(env)
        core.failEdits = true
        try await panel.type("Cherry pie", into: try panel.title)
        await panel.leave()
        XCTAssertEqual(env.toasts.current?.message, "disk full")
        core.failEdits = false
        await panel.click(try panel.title)
        await panel.leave()
        var d = try await core.favorite(id: first)
        XCTAssertEqual(d.summary.title, "Cherry pie")
        XCTAssertNil(conflict(d))

        core.failEdits = true
        try await panel.type("Blue bag", into: try panel.notes)
        await panel.leave()
        d = try await core.favorite(id: first)
        XCTAssertEqual(d.notes, "")
        core.failEdits = false
        await panel.click(try panel.notes)
        await panel.leave()
        d = try await core.favorite(id: first)
        XCTAssertEqual(d.notes, "Blue bag")
        panel.window.contentView = nil
    }

    func test_typed_notes_replace_what_another_device_wrote() async throws {
        // Case: type the note "Blue bag"; "Red bag" arrives from another device; click away.
        // Expected: the last one written wins: "Blue bag", no conflict.
        let (core, env, first, _) = try await make()
        let panel = await Panel(env)
        try await panel.type("Blue bag", into: try panel.notes)
        try await core.update(id: first, title: nil, body: nil, notes: "Red bag")
        await waitUntil("the other note") { env.library.detail?.notes == "Red bag" }
        await panel.leave()
        let d = try await core.favorite(id: first)
        XCTAssertEqual(d.notes, "Blue bag")
        XCTAssertNil(conflict(d))
        panel.window.contentView = nil
    }

    /// The real main window with the list holding the keyboard, as after a click on a row.
    private func mainWindow(_ env: AppEnvironment) async throws -> (window: NSWindow, list: NSTableView) {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1180, height: 740), styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: MainWindow().environment(env))
        await settle(500)
        func tables(_ v: NSView) -> [NSTableView] { ((v as? NSTableView).map { [$0] } ?? []) + v.subviews.flatMap(tables) }
        let list = try XCTUnwrap(tables(window.contentView!).max { $0.frame.width < $1.frame.width }, "no list")
        XCTAssertTrue(window.makeFirstResponder(list))
        return (window, list)
    }

    private func press(_ character: String, _ keyCode: UInt16, in window: NSWindow) {
        for type in [NSEvent.EventType.keyDown, .keyUp] {
            window.sendEvent(NSEvent.keyEvent(with: type, location: .zero, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                              windowNumber: window.windowNumber, context: nil, characters: character,
                                              charactersIgnoringModifiers: character, isARepeat: false, keyCode: keyCode)!)
        }
    }

    /// The editor of the panel, or the one over the whole window, has the keyboard. On a busy Mac it
    /// can take more than a second until SwiftUI has built it.
    private func editorHasKeyboard(_ window: NSWindow, expanded: Bool) async {
        await waitUntil("the \(expanded ? "expanded" : "panel's") editor has the keyboard") {
            guard let t = window.firstResponder as? NSTextView, t.isEditable, !t.isFieldEditor else { return false }
            return (t.frame.width > 900) == expanded
        }
        await settle(100)   // the cursor is set with the next turn
    }

    func test_the_editor_takes_the_keyboard() async throws {
        // Case: the title has the keyboard, and takes it again just after the editor opens (as SwiftUI does when the pencil button goes away); type "A"; Expand, type "B"; Collapse, type "C".
        // Expected: "ABC" stands before "Bake at 180", the title stays "Pie", each editor continues at the cursor of the last one.
        let (core, env, first, _) = try await make()
        let lib = env.library
        let (window, _) = try await mainWindow(env)
        func fields(_ v: NSView) -> [NSTextField] { ((v as? NSTextField).map { [$0] } ?? []) + v.subviews.flatMap(fields) }
        let title = try XCTUnwrap(fields(window.contentView!).first { $0.isEditable && $0.stringValue == "Pie" }, "no title field")
        XCTAssertTrue(window.makeFirstResponder(title))
        func type(_ text: String) throws {
            let editor = try XCTUnwrap(window.firstResponder as? NSTextView, "the keyboard is in \(String(describing: window.firstResponder))")
            XCTAssertFalse(editor.isFieldEditor, "the title has the keyboard")
            editor.insertText(text, replacementRange: NSRange(location: NSNotFound, length: 0))
        }
        lib.beginEditingBody(lib.detail!)
        await settle(150)
        window.makeFirstResponder(title)
        await settle(600)
        try type("A")
        await waitUntil("A") { lib.bodyDrafts[first]?.text == "ABake at 180" }
        lib.setTextExpanded(true)
        await editorHasKeyboard(window, expanded: true)
        try type("B")
        await waitUntil("B after A") { lib.bodyDrafts[first]?.text == "ABBake at 180" }
        lib.setTextExpanded(false)
        await editorHasKeyboard(window, expanded: false)
        try type("C")
        await waitUntil("C after B") { lib.bodyDrafts[first]?.text == "ABCBake at 180" }
        let saved = try await core.favorite(id: first).summary.title
        XCTAssertEqual(saved, "Pie")
        window.contentView = nil
    }

    func test_expanding_at_once_leaves_the_keyboard_with_the_new_editor() async throws {
        // Case: Edit text and Expand 100 ms later; then type "A".
        // Expected: "A" stands before the text, typed into the expanded editor.
        let (_, env, first, _) = try await make()
        let lib = env.library
        let (window, _) = try await mainWindow(env)
        lib.beginEditingBody(lib.detail!)
        await settle(100)
        lib.setTextExpanded(true)
        await settle(700)
        let editor = try XCTUnwrap(window.firstResponder as? NSTextView)
        XCTAssertGreaterThan(editor.frame.width, 900)
        editor.insertText("A", replacementRange: NSRange(location: NSNotFound, length: 0))
        await waitUntil("A") { lib.bodyDrafts[first]?.text == "ABake at 180" }
        window.contentView = nil
    }

    func test_expanding_and_collapsing_quickly_keeps_one_working_editor() async throws {
        // Case: Edit text, then Expand and Collapse in turn, 30, 90 and 170 ms apart, ending collapsed and then expanded; type each time.
        // Expected: the editor that shows is there, has the keyboard and takes the letters in order; "AB" stands before the text.
        let (_, env, first, _) = try await make()
        let lib = env.library
        let (window, _) = try await mainWindow(env)
        lib.beginEditingBody(lib.detail!)
        await editorHasKeyboard(window, expanded: false)
        for pause in [30, 90, 170] {
            lib.setTextExpanded(true)
            await settle(pause)
            lib.setTextExpanded(false)
            await settle(pause)
        }
        await editorHasKeyboard(window, expanded: false)
        (window.firstResponder as? NSTextView)?.insertText("A", replacementRange: NSRange(location: NSNotFound, length: 0))
        await waitUntil("A") { lib.bodyDrafts[first]?.text == "ABake at 180" }
        lib.setTextExpanded(true)
        await editorHasKeyboard(window, expanded: true)
        (window.firstResponder as? NSTextView)?.insertText("B", replacementRange: NSRange(location: NSNotFound, length: 0))
        await waitUntil("B") { lib.bodyDrafts[first]?.text == "ABBake at 180" }
        window.contentView = nil
    }

    func test_a_view_that_draws_during_the_change_still_gets_the_new_state() async throws {
        // Case: a view that redraws the moment a value is about to change, still with the old value (SwiftUI does it now and then). Edit text, Expand, Collapse, Cancel; Edit text, Expand, Save.
        // Expected: after each step it shows the new state.
        final class Drawn: @unchecked Sendable { var state = "" }
        let (_, env, first, _) = try await make()
        let lib = env.library
        let drawn = Drawn()
        @MainActor func draw() {
            withObservationTracking {
                drawn.state = "\(lib.isEditingBody(first) ? "editing" : "reading") \(lib.expandedDetail == nil ? "panel" : "window") \(lib.editorPlace)"
            } onChange: { MainActor.assumeIsolated { draw() } }
        }
        draw()
        XCTAssertEqual(drawn.state, "reading panel 0")
        lib.beginEditingBody(lib.detail!)
        XCTAssertEqual(drawn.state, "editing panel 0")
        lib.setTextExpanded(true)
        XCTAssertEqual(drawn.state, "editing window 1")
        lib.setTextExpanded(false)
        XCTAssertEqual(drawn.state, "editing panel 0")
        lib.cancelEditingBody(id: first)
        XCTAssertEqual(drawn.state, "reading panel 0")
        lib.beginEditingBody(lib.detail!)
        lib.setTextExpanded(true)
        XCTAssertEqual(drawn.state, "editing window 2")
        await lib.saveBodyDraft(id: first)
        XCTAssertEqual(drawn.state, "reading window 2")
    }

    func test_only_the_current_editor_gets_the_keyboard() async throws {
        // Case: unsaved text in Pie, then Script is selected and Edit text clicked; Expand, Collapse, Expand. The editors of before ask first.
        // Expected: none of them gets it; the editor of Script in the current place does, once.
        let (_, env, first, second) = try await make()
        let lib = env.library
        lib.beginEditingBody(lib.detail!)
        lib.setBodyDraft(id: first, text: "unsaved")
        await select(second, env)
        lib.beginEditingBody(lib.detail!)
        XCTAssertFalse(lib.takeEditorWantsKeyboard(id: first, place: 0, opening: 1))
        XCTAssertTrue(lib.takeEditorWantsKeyboard(id: second, place: 0, opening: 1))
        XCTAssertFalse(lib.takeEditorWantsKeyboard(id: second, place: 0, opening: 1))
        lib.setTextExpanded(true)
        lib.setTextExpanded(false)
        XCTAssertFalse(lib.takeEditorWantsKeyboard(id: second, place: 1, opening: 1))
        lib.setTextExpanded(true)
        XCTAssertFalse(lib.takeEditorWantsKeyboard(id: second, place: 0, opening: 1))
        XCTAssertFalse(lib.takeEditorWantsKeyboard(id: second, place: 1, opening: 1))
        XCTAssertTrue(lib.takeEditorWantsKeyboard(id: second, place: 2, opening: 1))
        // Cancel and Edit text at once: the closed editor is over, the new one gets it.
        lib.cancelEditingBody(id: second)
        XCTAssertFalse(lib.isCurrentEditor(id: second, place: 2, opening: 1))
        lib.beginEditingBody(lib.detail!)
        XCTAssertFalse(lib.takeEditorWantsKeyboard(id: second, place: 2, opening: 1))
        XCTAssertTrue(lib.takeEditorWantsKeyboard(id: second, place: 2, opening: 3))
    }

    func test_edit_text_right_after_cancel_or_save_has_the_keyboard() async throws {
        // Case: Edit text, type "A"; Cancel and Edit text at once, then 30 and 90 ms apart; type "B", Save and Edit text at once.
        // Expected: every time the open editor has the keyboard with the saved text and the cursor at its start: letters typed there come first.
        let (_, env, first, _) = try await make()
        let lib = env.library
        let (window, _) = try await mainWindow(env)
        func type(_ letter: String) throws {
            try XCTUnwrap(window.firstResponder as? NSTextView).insertText(letter, replacementRange: NSRange(location: NSNotFound, length: 0))
        }
        lib.beginEditingBody(lib.detail!)
        for pause in [0, 30, 90] {
            await editorHasKeyboard(window, expanded: false)
            try type("A")
            await waitUntil("A") { lib.bodyDrafts[first]?.text == "ABake at 180" }
            lib.cancelEditingBody(id: first)
            if pause > 0 { await settle(pause) }
            lib.beginEditingBody(lib.detail!)
            await settle(700)   // longer than the closed editor could insist
            XCTAssertEqual((window.firstResponder as? NSTextView)?.string, "Bake at 180")
        }
        await editorHasKeyboard(window, expanded: false)
        try type("B")
        await waitUntil("B") { lib.bodyDrafts[first]?.text == "BBake at 180" }
        await lib.saveBodyDraft(id: first)
        lib.beginEditingBody(lib.detail!)
        await settle(700)
        await editorHasKeyboard(window, expanded: false)
        try type("C")
        await waitUntil("C before B") { lib.bodyDrafts[first]?.text == "CBBake at 180" }
        window.contentView = nil
    }

    func test_undo_after_collapse() async throws {
        // Case: type " now" at the end in the panel; Expand, replace everything by "Hi"; Collapse; undo three times.
        // Expected: no crash; the text stays "Hi" in the editor and as the unsaved text (each editor undoes only its own typing).
        let (_, env, first, _) = try await make()
        let lib = env.library
        let (window, _) = try await mainWindow(env)
        lib.beginEditingBody(lib.detail!)
        await editorHasKeyboard(window, expanded: false)
        var editor = try XCTUnwrap(window.firstResponder as? NSTextView)
        editor.insertText(" now", replacementRange: NSRange(location: 11, length: 0))
        await waitUntil("now") { lib.bodyDrafts[first]?.text == "Bake at 180 now" }
        lib.setTextExpanded(true)
        await editorHasKeyboard(window, expanded: true)
        editor = try XCTUnwrap(window.firstResponder as? NSTextView)
        editor.insertText("Hi", replacementRange: NSRange(location: 0, length: 15))
        await waitUntil("Hi") { lib.bodyDrafts[first]?.text == "Hi" }
        lib.setTextExpanded(false)
        await editorHasKeyboard(window, expanded: false)
        editor = try XCTUnwrap(window.firstResponder as? NSTextView)
        await waitUntil("Hi in the panel") { editor.string == "Hi" }
        for _ in 0..<3 {
            if editor.undoManager?.canUndo ?? false { editor.undoManager?.undo() }
            await settle(60)
            XCTAssertEqual(editor.string, "Hi", "a step from another editor must not change this text")
            XCTAssertEqual(lib.bodyDrafts[first]?.text, "Hi")
        }
        window.contentView = nil
    }

    func test_coming_back_to_unsaved_text_leaves_the_keyboard_alone() async throws {
        // Case: unsaved text in Pie, Script selected, the list has the keyboard; then Pie is selected again (arrow key or search hit).
        // Expected: Pie's editor is open with the unsaved text, the keyboard stays in the list.
        let (_, env, first, second) = try await make()
        let lib = env.library
        lib.beginEditingBody(lib.detail!)
        lib.setBodyDraft(id: first, text: "Bake at 175")
        await select(second, env)
        let (window, list) = try await mainWindow(env)
        await select(first, env)
        await settle(700)
        XCTAssertEqual(lib.bodyDrafts[first]?.text, "Bake at 175")
        XCTAssertTrue(window.firstResponder === list, "the keyboard is in \(String(describing: window.firstResponder))")
        window.contentView = nil
    }

    func test_the_list_has_the_keyboard_after_saving_expanded() async throws {
        // Case: Edit text, Expand, type, Save, Collapse; then Expand, click into the text, Collapse.
        // Expected: the list has the keyboard both times.
        let (_, env, first, _) = try await make()
        let lib = env.library
        let (window, list) = try await mainWindow(env)
        lib.beginEditingBody(lib.detail!)
        await settle(600)
        lib.setTextExpanded(true)
        await settle(600)
        lib.setBodyDraft(id: first, text: "Bake at 175")
        await lib.saveBodyDraft(id: first)
        await settle(200)
        lib.setTextExpanded(false)
        await waitUntil("the list has the keyboard") { window.firstResponder === list }
        lib.setTextExpanded(true)
        await settle(300)
        func reading(_ v: NSView) -> NSTextView? {
            if let t = v as? NSTextView, !t.isEditable { return t }
            return v.subviews.lazy.compactMap(reading).first
        }
        window.makeFirstResponder(reading(window.contentView!) ?? window.contentView)
        lib.setTextExpanded(false)
        await waitUntil("the list has the keyboard again") { window.firstResponder === list }
        window.contentView = nil
    }

    func test_the_list_has_the_keyboard_after_the_editor_closes() async throws {
        // Case: Edit text in the panel, Save; Edit text, Cancel. Each time the title takes the keyboard 100 ms later (as SwiftUI does when the view that had it goes away).
        // Expected: the list has the keyboard both times, so the next letter cannot replace the title.
        let (_, env, first, _) = try await make()
        let lib = env.library
        let (window, list) = try await mainWindow(env)
        func fields(_ v: NSView) -> [NSTextField] { ((v as? NSTextField).map { [$0] } ?? []) + v.subviews.flatMap(fields) }
        let title = try XCTUnwrap(fields(window.contentView!).first { $0.isEditable && $0.stringValue == "Pie" }, "no title field")
        for save in [true, false] {
            lib.beginEditingBody(lib.detail!)
            await settle(700)
            if save {
                lib.setBodyDraft(id: first, text: "Bake at 175")
                await lib.saveBodyDraft(id: first)
            } else {
                lib.cancelEditingBody(id: first)
            }
            await settle(100)
            window.makeFirstResponder(title)
            await settle(700)
            XCTAssertTrue(window.firstResponder === list, "after \(save ? "Save" : "Cancel") the keyboard is in \(String(describing: window.firstResponder))")
        }
        window.contentView = nil
    }

    func test_a_cursor_outside_the_text_is_ignored() async throws {
        // Case: the stored cursor lies behind the end (text of an input method, not confirmed yet), then Expand.
        // Expected: the expanded editor opens with the whole text and takes typing.
        let (_, env, first, _) = try await make()
        let lib = env.library
        let (window, _) = try await mainWindow(env)
        lib.beginEditingBody(lib.detail!)
        await settle(600)
        lib.setBodyCursor(id: first, NSRange(location: 500, length: 3))
        lib.setTextExpanded(true)
        await settle(700)
        let editor = try XCTUnwrap(window.firstResponder as? NSTextView)
        XCTAssertEqual(editor.string, "Bake at 180")
        XCTAssertLessThanOrEqual(NSMaxRange(editor.selectedRange()), 11)
        window.contentView = nil
    }

    func test_keys_stay_out_of_the_covered_list() async throws {
        // Case: the list has the keyboard; Expand, press Delete and Down; Collapse.
        // Expected: no question about deleting, Pie still selected and expanded; after Collapse the list has the keyboard again.
        let (_, env, first, _) = try await make()
        let lib = env.library
        let (window, list) = try await mainWindow(env)
        lib.setTextExpanded(true)
        await settle(400)
        press("\u{7F}", 51, in: window)
        press("\u{F701}", 125, in: window)
        await settle(200)
        XCTAssertNil(lib.pendingDelete)
        XCTAssertEqual(lib.selection, [first])
        XCTAssertTrue(lib.textExpanded)
        lib.setTextExpanded(false)
        await waitUntil("the list has the keyboard again") { window.firstResponder === list }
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
        let expanded = try await editorHeight(ExpandedTextView(detail: detail, place: 1), env, NSSize(width: 1180, height: 740))
        XCTAssertGreaterThan(expanded, 600)
    }

    func test_text_height_in_the_panel() {
        // Case: panels 200, 310 and 900 points high.
        // Expected: at most 200, 200 and 790 points of text: never less than before, and a strip of the rest stays visible.
        XCTAssertEqual([200, 310, 900].map { PreviewBox.textHeight(panel: $0) }, [200, 200, 790])
    }
}
