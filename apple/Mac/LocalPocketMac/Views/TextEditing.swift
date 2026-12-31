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

/// Expand, or Collapse while the text fills the window.
struct ExpandTextButton: View {
    @Environment(AppEnvironment.self) private var env

    var body: some View {
        let on = env.library.textExpanded
        IconButton(symbol: on ? "arrow.down.right.and.arrow.up.left" : "arrow.up.left.and.arrow.down.right",
                   label: on ? "Collapse" : "Expand") { env.library.setTextExpanded(!on) }
            .accessibilityIdentifier("detail.expand")
    }
}

/// The open text of a favorite. Takes all the room it is given.
struct BodyEditor: View {
    @Environment(AppEnvironment.self) private var env
    let id: String
    let code: Bool
    @FocusState private var focused: Bool

    var body: some View {
        let lib = env.library
        TextEditor(text: Binding(get: { lib.bodyDrafts[id]?.text ?? "" }, set: { lib.setBodyDraft(id: id, text: $0) }))
            .font(.lpBody(code: code))
            .scrollContentBackground(.hidden)
            .focused($focused)
            .padding(8)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(LP.surface, in: RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.primary, lineWidth: 1.5))
            .accessibilityLabel(Text("Edit text"))
            .accessibilityIdentifier("detail.bodyEditor")
            .onReceive(NotificationCenter.default.publisher(for: NSTextView.didChangeSelectionNotification)) { note in
                if focused, let view = note.object as? NSTextView, view.window?.firstResponder === view {
                    lib.setBodyCursor(id: id, view.selectedRange())
                }
            }
            .task {
                // Ready to type, with the cursor where the other editor left it.
                let cursor = lib.bodyDrafts[id]?.cursor
                focused = true
                try? await Task.sleep(for: .milliseconds(50))
                guard focused, let cursor, let view = NSApp.keyWindow?.firstResponder as? NSTextView,
                      NSMaxRange(cursor) <= (view.string as NSString).length else { return }
                view.setSelectedRange(cursor)
                view.scrollRangeToVisible(cursor)
            }
    }
}

/// "Edited on both devices" stays in sight above the text: saving an edit settles the conflict, so
/// the version it would replace is the first thing here.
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

    var body: some View {
        let lib = env.library
        let code = detail.summary.kind == .code
        let editing = lib.bodyDrafts[detail.id] != nil
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Text(detail.summary.title).font(LP.display(17, .semibold)).lineLimit(1)
                Spacer(minLength: 12)
                ExpandTextButton()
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
                BodyEditor(id: detail.id, code: code).padding(20)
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
