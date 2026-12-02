import SwiftUI
import LocalPocketKit
import LocalPocketUI

/// "New favorite" for text and links (prototype modal).
struct NewFavoriteSheet: View {
    @Environment(AppEnvironment.self) private var env
    @Environment(\.dismiss) private var dismiss
    @State private var title = ""
    @State private var text = ""
    @State private var collectionId = ""
    @State private var error: String?
    @State private var saving = false
    @FocusState private var focus: Field?

    enum Field { case title, body }

    var body: some View {
        let lib = env.library
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 10) {
                PocketMark(size: 28)
                Text("New favorite").font(LP.display(17, .semibold))
            }
            field("Title") {
                TextField("Reply: refund policy", text: $title)
                    .textFieldStyle(.plain)
                    .focused($focus, equals: .title)
                    .onSubmit { focus = .body }
            }
            field("Text or link") {
                TextEditor(text: $text)
                    .font(.system(size: 14))
                    .scrollContentBackground(.hidden)
                    .frame(height: 120)
                    .focused($focus, equals: .body)
                    .overlay(alignment: .topLeading) {
                        if text.isEmpty {
                            Text("Write or paste what you reuse").foregroundStyle(LP.muted).padding(.leading, 5).allowsHitTesting(false)
                        }
                    }
            }
            VStack(alignment: .leading, spacing: 5) {
                Text("Collection").font(.system(size: 13, weight: .semibold))
                Picker("Collection", selection: $collectionId) {
                    Text("Unsorted").tag("")
                    Divider()
                    ForEach(lib.collections) { c in Text(c.name).tag(c.id) }
                }
                .labelsHidden()
            }
            if let error {
                Text(error).font(.system(size: 13, weight: .semibold)).foregroundStyle(LP.danger)
                    .transition(.opacity)
            }
            HStack {
                Text(kindHint).font(.system(size: 12)).foregroundStyle(LP.muted)
                Spacer()
                Button("Cancel") { ActivityLog.ui("Tapped Cancel"); dismiss() }.buttonStyle(.ghostPill).keyboardShortcut(.cancelAction)
                Button("Save to Favorites") { ActivityLog.ui("Tapped Save to Favorites"); save() }
                    .buttonStyle(.primaryPill)
                    .keyboardShortcut(.return, modifiers: .command)
                    .disabled(saving)
            }
        }
        .padding(20)
        .frame(width: 460)
        .background(LP.surface)
        .onAppear {
            collectionId = lib.currentCollectionId ?? ""
            focus = .title
        }
    }

    private var kindHint: String {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if t.isEmpty { return String(localized: "⌘↩ to save") }
        if ClipboardReader.isLink(t) { return String(localized: "Saved as a link") }
        if ClipboardReader.looksLikeCode(text) { return String(localized: "Saved as code") }
        return String(localized: "Saved as text")
    }

    private func field<C: View>(_ label: LocalizedStringKey, @ViewBuilder content: () -> C) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(label).font(.system(size: 13, weight: .semibold))
            content()
                .padding(10)
                .background(LP.surface2, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
        }
    }

    private func save() {
        guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            withAnimation { error = String(localized: "Add some text or a link first.") }
            focus = .body
            return
        }
        saving = true
        let t = title, b = text, c = collectionId.isEmpty ? nil : collectionId
        Task {
            let id = await env.library.createText(title: t, body: b, collectionId: c)
            saving = false
            if id != nil { dismiss() }
        }
    }
}
