import SwiftUI
import LocalPocketKit
import LocalPocketUI
import LocalPocketPlatform

/// Add › Reminders: pick lists and copy their reminders into Favorites.
struct RemindersImportView: View {
    let onDone: () -> Void
    @Environment(AppModel.self) private var app
    @Environment(\.openURL) private var openURL

    var body: some View {
        let model = app.remindersImport
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                content(model)
            }
            .padding(20)
        }
        .background(LP.surface)
        .navigationTitle("Import from Reminders")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(.visible, for: .navigationBar)
        .navigationBarBackButtonHidden(model.phase == .importing)
        .onDisappear { if model.phase == .importing { model.cancel() } }
    }

    @ViewBuilder
    private func content(_ model: RemindersImportModel) -> some View {
        switch model.phase {
        case .intro: intro(model)
        case .connecting:
            HStack(spacing: 10) { ProgressView(); Text("Opening Reminders…") }
        case .denied:
            message("hand.raised", String(localized: "FaveShare isn't allowed to read Reminders. Open Settings, tap Reminders and choose Full Access, then try again."))
            Button("Open Settings") { ActivityLog.ui("Tapped Open Settings"); if let u = URL(string: UIApplication.openSettingsURLString) { openURL(u) } }
                .buttonStyle(BigButtonStyle())
            Button("Try Again") { ActivityLog.ui("Tapped Try Again"); Task { await model.connect() } }.buttonStyle(BigButtonStyle(kind: .ghost))
        case .restricted:
            message("lock", String(localized: "Reminders can't be read on this iPhone (Screen Time or a device profile)."))
        case .failed(let text):
            message("exclamationmark.triangle", text)
            Button("Try Again") { ActivityLog.ui("Tapped Try Again"); Task { await model.connect() } }.buttonStyle(BigButtonStyle(kind: .ghost))
        case .choose: ChooseLists(model: model)
        case .importing:
            ProgressView(value: Double(model.done), total: Double(max(model.total, 1)))
            Text("Importing \(model.done) of \(model.total) reminders…").monospacedDigit()
            Button("Stop") { ActivityLog.ui("Tapped Stop"); model.cancel() }.buttonStyle(BigButtonStyle(kind: .ghost))
        case .done: done(model)
        }
    }

    private func intro(_ model: RemindersImportModel) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("FaveShare copies your reminders into Favorites. Your reminders stay in Reminders, unchanged.")
            point("list.bullet", String(localized: "Each list becomes a collection."))
            point("text.alignleft", String(localized: "Each reminder becomes a favorite with its notes, link and due date."))
            point("lock", String(localized: "Imported reminders are Only me. Share a collection with your Team when you want to."))
            point("arrow.clockwise", String(localized: "Import again any time: only new and changed reminders come in."))
            Text("iOS will ask you to let FaveShare read Reminders.").font(.footnote).foregroundStyle(LP.muted)
            Button("Continue") { ActivityLog.ui("Tapped Continue"); Task { await model.connect() } }
                .buttonStyle(BigButtonStyle())
                .accessibilityIdentifier("reminders.continue")
        }
    }

    private func point(_ symbol: String, _ text: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Image(systemName: symbol).foregroundStyle(LP.muted).frame(width: 20)
            Text(text).fixedSize(horizontal: false, vertical: true)
        }
    }

    private func message(_ symbol: String, _ text: String) -> some View {
        Label(text, systemImage: symbol).fixedSize(horizontal: false, vertical: true)
    }

    private func done(_ model: RemindersImportModel) -> some View {
        let s = model.summary
        return VStack(alignment: .leading, spacing: 10) {
            Label {
                Text(s.imported == 0 ? String(localized: "Nothing new to import")
                     : s.imported == 1 ? String(localized: "Imported 1 reminder") : String(localized: "Imported \(s.imported) reminders"))
                    .font(.headline)
            } icon: {
                Image(systemName: "checkmark.circle.fill").foregroundStyle(LP.mint)
            }
            ForEach(s.lines, id: \.self) { Text($0).foregroundStyle(LP.muted) }
            if s.failed > 0 {
                Text("Couldn't import: \(s.failed)").foregroundStyle(LP.danger)
                if let e = model.lastError { Text(e).font(.footnote).foregroundStyle(LP.muted) }
            }
            if model.done < model.total {
                Text("Stopped before the end. Import again to bring in the rest.").font(.footnote).foregroundStyle(LP.muted)
            }
            Button("Show Favorites") { ActivityLog.ui("Tapped Show Favorites");
                onDone()
                app.tab = .favorites
            }
            .buttonStyle(BigButtonStyle())
            .padding(.top, 6)
            .accessibilityIdentifier("reminders.done")
        }
    }
}

private struct ChooseLists: View {
    @Bindable var model: RemindersImportModel
    @Environment(AppModel.self) private var app

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Text("Lists").font(.subheadline.weight(.semibold))
                Spacer()
                Button(model.allSelected ? "Select None" : "Select All") { model.setAll(!model.allSelected) }
                    .font(.subheadline.weight(.semibold))
                    .disabled(model.rows.isEmpty)
            }
            VStack(spacing: 0) {
                if model.rows.isEmpty {
                    Text("No lists in Reminders.").foregroundStyle(LP.muted).padding(14)
                }
                ForEach($model.rows) { $row in
                    Toggle(isOn: $row.selected) {
                        HStack {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(row.list.title).lineLimit(1)
                                if model.showsAccounts { Text(row.list.accountTitle).font(.caption).foregroundStyle(LP.muted) }
                            }
                            Spacer()
                            Text("\(model.count(row.list))").monospacedDigit().foregroundStyle(LP.muted)
                        }
                    }
                    .tint(LP.primary)
                    .padding(.horizontal, 14).padding(.vertical, 10)
                    if row.id != model.rows.last?.id { Divider().padding(.leading, 14) }
                }
            }
            .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(LP.surface2))
            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(LP.line, lineWidth: 1))

            Toggle("Include completed reminders", isOn: $model.includeCompleted).tint(LP.primary)
            Toggle("Keep lists as collections", isOn: $model.listsAsCollections).tint(LP.primary)
            if !model.listsAsCollections {
                VStack(alignment: .leading, spacing: 8) {
                    Text("Put all reminders in").font(.subheadline.weight(.semibold))
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            Chip(title: String(localized: "Unsorted"), selected: model.targetCollectionId.isEmpty) { model.targetCollectionId = "" }
                            ForEach(model.collections) { c in
                                Chip(title: c.name, color: LP.collectionColor(c.colorIndex), selected: model.targetCollectionId == c.id) {
                                    model.targetCollectionId = c.id
                                }
                            }
                        }
                        .padding(.vertical, 2)
                    }
                }
            }
            Button {
                Task { await model.startImport() }
            } label: {
                Text(model.selectedCount == 1 ? String(localized: "Import 1 reminder") : String(localized: "Import \(model.selectedCount) reminders"))
            }
            .buttonStyle(BigButtonStyle())
            .disabled(model.selectedCount == 0)
            .accessibilityIdentifier("reminders.import")
        }
    }
}
