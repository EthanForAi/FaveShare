import SwiftUI
import AppKit
import LocalPocketKit
import LocalPocketUI

// Reading and editing a saved text: in the detail panel, or expanded over the whole window.

extension FavoriteKind {
    /// Kinds whose text is shown, edited and expanded (a link has its own card).
    var hasTextPreview: Bool { self == .text || self == .code }
}

extension Font {
    static func lpBody(code: Bool) -> Font { code ? .system(size: 13, design: .monospaced) : .system(size: 14) }
}

/// Expand in the panel, Collapse above the text that fills the window. Fixed, not read from the model: the
/// expanded view stays for a moment after Collapse, and a second Esc there expanded the text again.
struct ExpandTextButton: View {
    @Environment(AppEnvironment.self) private var env
    let expanded: Bool

    var body: some View {
        IconButton(symbol: expanded ? "arrow.down.right.and.arrow.up.left" : "arrow.up.left.and.arrow.down.right",
                   label: expanded ? "Collapse" : "Expand") { env.library.setTextExpanded(!expanded) }
            .accessibilityIdentifier("detail.expand")
    }
}

/// The open text of a favorite. Takes all the room it is given.
struct BodyEditor: View {
    @Environment(AppEnvironment.self) private var env
    let id: String
    let code: Bool
    /// See `LibraryModel.editorPlace` and `bodyOpenings`.
    let place: Int
    let opening: Int

    var body: some View {
        let lib = env.library
        let active = lib.isCurrentEditor(id: id, place: place, opening: opening)
        TextEditor(text: Binding(get: { lib.bodyDrafts[id]?.text ?? "" }, set: { lib.setBodyDraft(id: id, text: $0) }))
            .font(.lpBody(code: code))
            .scrollContentBackground(.hidden)
            .padding(8)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(LP.surface, in: RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.primary, lineWidth: 1.5))
            .accessibilityLabel(Text("Edit text"))
            .accessibilityIdentifier("detail.bodyEditor")
            .accessibilityHidden(!active)
            .background(EditorKeyboard(active: active, draft: { lib.bodyDrafts[id].map { ($0.text, lib.bodyCursors[id] ?? NSRange(location: 0, length: 0)) } }, wanted: { lib.takeEditorWantsKeyboard(id: id, place: place, opening: opening) }, moved: { if lib.isCurrentEditor(id: id, place: place, opening: opening) { lib.setBodyCursor(id: id, $0) } }))
    }
}

/// Puts the keyboard into the editor around it (when it was asked for), with the cursor where the other editor left it.
///
/// Not `@FocusState`: when the pencil button goes away SwiftUI gives the keyboard to the first field
/// of the panel, the title, a moment later, and typing replaced the title.
private struct EditorKeyboard: NSViewRepresentable {
    let active: Bool
    let draft: () -> (text: String, cursor: NSRange)?
    let wanted: () -> Bool
    let moved: (NSRange) -> Void

    func makeNSView(context: Context) -> Anchor { Anchor(draft: draft, wanted: wanted, moved: moved) }
    func updateNSView(_ view: Anchor, context: Context) { view.active = active }

    final class Anchor: NSView {
        private let draft: () -> (text: String, cursor: NSRange)?
        private let wanted: () -> Bool
        private let moved: (NSRange) -> Void
        private weak var editor: NSTextView?
        private var work: Task<Void, Never>?
        private var placed = false
        /// Asked for and not settled yet. Kept when this starts again in between.
        private var keyboard = false
        /// Two editors can be in the window, and one that was closed stays there for a moment. Only the
        /// one that became active last may ask for the keyboard.
        private static weak var latest: Anchor?

        var active = false {
            didSet { if active != oldValue { start() } }
        }

        init(draft: @escaping () -> (text: String, cursor: NSRange)?, wanted: @escaping () -> Bool, moved: @escaping (NSRange) -> Void) {
            self.draft = draft
            self.wanted = wanted
            self.moved = moved
            super.init(frame: .zero)
            NotificationCenter.default.addObserver(self, selector: #selector(selectionChanged), name: NSTextView.didChangeSelectionNotification, object: nil)
        }

        @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

        override func hitTest(_ point: NSPoint) -> NSView? { nil }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            start()
        }

        private func start() {
            work?.cancel()
            placed = false
            guard active else { keyboard = false; return }
            guard window != nil else { return }
            Self.latest = self
            work = Task { [weak self] in
                // Long enough to outlast SwiftUI's own move, short enough not to fight a click.
                for _ in 0..<20 {
                    guard let self, !Task.isCancelled, Self.latest === self else { return }
                    // Asked now, not when this view was drawn: the model knows which editor is meant.
                    if self.wanted() { self.keyboard = true }
                    self.take()
                    try? await Task.sleep(for: .milliseconds(25))
                }
                if !Task.isCancelled { self?.keyboard = false }
            }
        }

        private func take() {
            guard let window, let draft = draft(), let found = editor.flatMap({ $0.window === window ? $0 : nil }) ?? ownEditor() else { return }
            editor = found
            if keyboard, window.firstResponder !== found { window.makeFirstResponder(found) }
            // The text arrives after the view; a cursor set before that would be lost.
            guard !placed, found.string == draft.text else { return }
            placed = true
            // It is stored before the typed text arrives, so it can lie behind the end.
            guard NSMaxRange(draft.cursor) <= (draft.text as NSString).length else { return }
            found.setSelectedRange(draft.cursor)
            found.scrollRangeToVisible(draft.cursor)
        }

        /// The editor that lies exactly where this view is. The one it replaces can still be in the window.
        private func ownEditor() -> NSTextView? {
            guard let root = window?.contentView, bounds.width > 0 else { return nil }
            let mine = convert(bounds, to: nil).insetBy(dx: -1, dy: -1)
            func find(_ v: NSView) -> NSTextView? {
                if let t = v as? NSTextView {
                    let box: NSView = t.enclosingScrollView ?? t
                    let there = box.convert(box.bounds, to: nil)
                    let fits = mine.contains(there) && there.width > mine.width - 40 && there.height > mine.height - 40
                    return t.isEditable && !t.isFieldEditor && fits ? t : nil
                }
                for s in v.subviews { if let t = find(s) { return t } }
                return nil
            }
            return find(root)
        }

        @objc private func selectionChanged(_ note: Notification) {
            guard active, placed, let editor, note.object as? NSTextView === editor, window?.firstResponder === editor else { return }
            moved(editor.selectedRange())
        }
    }
}

/// Holds the keyboard while a text is only read over the whole window. A disabled list keeps it
/// otherwise, and Delete asked about deleting the favorite. After Collapse, Save and Cancel the
/// list has it; left alone, SwiftUI gives it to the title, and the next letter replaces that.
/// Always in the window: SwiftUI takes a removed view away too late to give anything back.
struct ReaderKeyboard: NSViewRepresentable {
    /// The selected favorite, whether its text fills the window and whether it is being edited.
    struct Shown: Equatable {
        var id: String?
        var expanded = false
        var editing = false
        var reading: Bool { expanded && !editing }
    }
    let shown: Shown

    func makeNSView(context: Context) -> Holder { Holder() }
    func updateNSView(_ view: Holder, context: Context) { view.show(shown) }

    final class Holder: NSView {
        private var shown = Shown()
        private var work: Task<Void, Never>?

        override var acceptsFirstResponder: Bool { shown.reading }
        override var canBecomeKeyView: Bool { false }
        override func hitTest(_ point: NSPoint) -> NSView? { nil }
        /// Tab and Esc go on to the buttons. Other keys have no meaning here: dropped, without a beep.
        override func keyDown(with event: NSEvent) {
            if [48, 53].contains(event.keyCode) { super.keyDown(with: event) }
        }

        func show(_ now: Shown) {
            guard now != shown else { return }
            let old = shown
            shown = now
            work?.cancel()
            if now.reading {
                // After this update: the list below is disabled by it.
                work = Task { [weak self] in
                    guard let self, !Task.isCancelled else { return }
                    self.window?.makeFirstResponder(self)
                }
            } else if !now.expanded, !now.editing, old.expanded || (old.editing && old.id == now.id), !typingInField {
                work = Task { [weak self] in
                    // As long as the editor insists when it opens, for the same reason.
                    for _ in 0..<20 {
                        guard let self, !Task.isCancelled, let window = self.window else { return }
                        if let list = self.list(in: window), window.firstResponder !== list { window.makeFirstResponder(list) }
                        try? await Task.sleep(for: .milliseconds(25))
                    }
                }
            }
        }

        /// The user is in the search field or another field: it keeps the keyboard.
        private var typingInField: Bool { (window?.firstResponder as? NSTextView)?.isFieldEditor ?? false }

        /// The favorites: the larger of the two lists, the other one is the sidebar.
        private func list(in window: NSWindow) -> NSTableView? {
            func all(_ v: NSView) -> [NSTableView] { ((v as? NSTableView).map { [$0] } ?? []) + v.subviews.flatMap(all) }
            return window.contentView.map(all)?.max { $0.visibleRect.width < $1.visibleRect.width }
        }
    }
}

/// "Edited on both devices" stays in sight above the text: saving an edit settles a conflict that
/// was there when it began, so the version it would replace is the first thing here.
struct ConflictAboveText: View {
    let detail: FavoriteDetail

    var body: some View {
        if let c = detail.conflict {
            ScrollView { ConflictCard(conflict: c, favoriteId: detail.id, otherFirst: true) }
                .frame(maxHeight: 200)
                .fixedSize(horizontal: false, vertical: true)
        }
    }
}

struct BodyEditorButtons: View {
    @Environment(AppEnvironment.self) private var env
    let id: String

    var body: some View {
        let lib = env.library
        HStack(spacing: 8) {
            Button("Cancel") { ActivityLog.ui("Tapped Cancel"); lib.cancelEditingBody(id: id) }
                .buttonStyle(.ghostPill)
            Button("Save") { ActivityLog.ui("Tapped Save"); Task { await lib.saveBodyDraft(id: id) } }
                .buttonStyle(.primaryPill)
                .keyboardShortcut(.return, modifiers: .command)
        }
    }
}

/// A text over the whole window: title and buttons on top, the rest is the text.
struct ExpandedTextView: View {
    @Environment(AppEnvironment.self) private var env
    let detail: FavoriteDetail
    let place: Int

    var body: some View {
        let lib = env.library
        let code = detail.summary.kind == .code
        let editing = lib.isEditingBody(detail.id)
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Text(detail.summary.title).font(LP.display(17, .semibold)).lineLimit(1)
                Spacer(minLength: 12)
                ExpandTextButton(expanded: true)
                    // While typing, Esc first belongs to the input method (see onExitCommand).
                    .keyboardShortcut(editing ? nil : .cancelAction)
                if editing {
                    BodyEditorButtons(id: detail.id)
                } else {
                    IconButton(symbol: "pencil", label: "Edit text") { lib.beginEditingBody(detail) }
                }
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 12)
            Divider().overlay(LP.line)
            if detail.conflict != nil { ConflictAboveText(detail: detail).padding([.horizontal, .top], 20) }
            if editing {
                BodyEditor(id: detail.id, code: code, place: place, opening: lib.bodyOpenings[detail.id] ?? 0)
                    .id(lib.bodyOpenings[detail.id])
                    .padding(20)
            } else {
                ScrollView {
                    Text(detail.body ?? "")
                        .font(.lpBody(code: code))
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(20)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(LP.surface.ignoresSafeArea())
        .contentShape(Rectangle())
        .onExitCommand { lib.setTextExpanded(false) }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("detail.expanded")
    }
}
