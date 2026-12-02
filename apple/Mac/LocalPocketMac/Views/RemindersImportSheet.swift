import SwiftUI
import LocalPocketKit
import LocalPocketUI
import LocalPocketPlatform

/// File › Import from Reminders…
struct RemindersImportSheet: View {
    @Environment(AppEnvironment.self) private var env

    var body: some View {
        let model = env.remindersImport
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 10) {
                Image(systemName: "checklist")
                    .font(.system(size: 18, weight: .semibold))
                    .foregroundStyle(LP.primary)
                    .frame(width: 28, height: 28)
                Text("Import from Reminders").font(LP.display(17, .semibold))
            }
            content(model)
        }
        .padding(20)
        .frame(width: 480)
        .background(LP.surface)
        .interactiveDismissDisabled(model.phase == .importing)
    }

    @ViewBuilder
    private func content(_ model: RemindersImportModel) -> some View {
        switch model.phase {
        case .intro: RemindersIntro(model: model)
        case .connecting:
            VStack(alignment: .leading, spacing: 14) {
                HStack(spacing: 10) { ProgressView().controlSize(.small); Text("Opening Reminders…") }
                HStack { Spacer(); Button("Cancel") { ActivityLog.ui("Tapped Cancel"); model.close() }.buttonStyle(.ghostPill).keyboardShortcut(.cancelAction) }
            }
            .font(.system(size: 13))
        case .denied:
            RemindersMessage(model: model, symbol: "hand.raised",
                             text: String(localized: "FaveShare isn't allowed to read Reminders. Open System Settings › Privacy & Security › Reminders, turn on FaveShare, then try again."),
                             settings: true)
        case .restricted:
            RemindersMessage(model: model, symbol: "lock", text: String(localized: "Reminders can't be read on this Mac (Screen Time or a device profile)."))
        case .failed(let message):
            RemindersMessage(model: model, symbol: "exclamationmark.triangle", text: message, retry: true)
        case .choose: RemindersChoose(model: model)
        case .importing:
            VStack(alignment: .leading, spacing: 12) {
                ProgressView(value: Double(model.done), total: Double(max(model.total, 1)))
                Text("Importing \(model.done) of \(model.total) reminders…").font(.system(size: 13)).monospacedDigit()
                HStack { Spacer(); Button("Stop") { ActivityLog.ui("Tapped Stop"); model.cancel() }.buttonStyle(.ghostPill).keyboardShortcut(.cancelAction) }
            }
        case .done: RemindersDone(model: model)
        }
    }
}

private struct RemindersIntro: View {
    let model: RemindersImportModel

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("FaveShare copies your reminders into Favorites. Your reminders stay in Reminders, unchanged.")
                .fixedSize(horizontal: false, vertical: true)
            point("list.bullet", String(localized: "Each list becomes a collection."))
            point("text.alignleft", String(localized: "Each reminder becomes a favorite with its notes, link and due date."))
            point("lock", String(localized: "Imported reminders are Only me. Share a collection with your Team when you want to."))
            point("arrow.clockwise", String(localized: "Import again any time: only new and changed reminders come in."))
            Text("macOS will ask you to let FaveShare read Reminders.")
                .font(.system(size: 12)).foregroundStyle(LP.muted).padding(.top, 4)
            HStack {
                Spacer()
                Button("Cancel") { ActivityLog.ui("Tapped Cancel"); model.close() }.buttonStyle(.ghostPill).keyboardShortcut(.cancelAction)
                Button("Continue") { ActivityLog.ui("Tapped Continue"); Task { await model.connect() } }.buttonStyle(.primaryPill).keyboardShortcut(.defaultAction)
            }
            .padding(.top, 6)
        }
        .font(.system(size: 13))
    }

    private func point(_ symbol: String, _ text: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: symbol).foregroundStyle(LP.muted).frame(width: 16)
            Text(text).fixedSize(horizontal: false, vertical: true)
        }
    }
}

private struct RemindersMessage: View {
    let model: RemindersImportModel
    let symbol: String
    let text: String
    var settings = false
    var retry = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Label(text, systemImage: symbol).font(.system(size: 13)).fixedSize(horizontal: false, vertical: true)
            HStack {
                Spacer()
                Button("Close") { ActivityLog.ui("Tapped Close"); model.close() }.buttonStyle(.ghostPill).keyboardShortcut(.cancelAction)
                if settings {
                    Button("Open System Settings") { ActivityLog.ui("Tapped Open System Settings");
                        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Reminders") { NSWorkspace.shared.open(url) }
                    }
                    .buttonStyle(.ghostPill)
                }
                if settings || retry {
                    Button("Try Again") { ActivityLog.ui("Tapped Try Again"); Task { await model.connect() } }.buttonStyle(.primaryPill).keyboardShortcut(.defaultAction)
                }
            }
        }
    }
}

private struct RemindersChoose: View {
    @Bindable var model: RemindersImportModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Lists").font(.system(size: 13, weight: .semibold))
                Spacer()
                Button(model.allSelected ? "Select None" : "Select All") { model.setAll(!model.allSelected) }
                    .buttonStyle(.textPill)
                    .disabled(model.rows.isEmpty)
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 2) {
                    if model.rows.isEmpty { Text("No lists in Reminders.").foregroundStyle(LP.muted).padding(10) }
                    ForEach($model.rows) { $row in
                        Toggle(isOn: $row.selected) {
                            HStack(spacing: 6) {
                                Image(systemName: "list.bullet").foregroundStyle(LP.muted).frame(width: 18)
                                Text(row.list.title).lineLimit(1)
                                if model.showsAccounts {
                                    Text(row.list.accountTitle).font(.system(size: 11)).foregroundStyle(LP.muted).lineLimit(1)
                                }
                                Spacer()
                                Text("\(model.count(row.list))").monospacedDigit().foregroundStyle(LP.muted)
                            }
                        }
                        .toggleStyle(.checkbox)
                        .padding(.vertical, 3).padding(.horizontal, 4)
                    }
                }
                .padding(6)
            }
            .frame(minHeight: 110, maxHeight: 240)
            .background(LP.surface2, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(LP.line, lineWidth: 1))

            Toggle("Include completed reminders", isOn: $model.includeCompleted).toggleStyle(.checkbox)
            Toggle("Keep lists as collections", isOn: $model.listsAsCollections).toggleStyle(.checkbox)
            if !model.listsAsCollections {
                HStack {
                    Text("Put all reminders in")
                    Picker("Put all reminders in", selection: $model.targetCollectionId) {
                        Text("Unsorted").tag("")
                        Divider()
                        ForEach(model.collections) { c in Text(c.name).tag(c.id) }
                    }
                    .labelsHidden()
                    .frame(maxWidth: 220)
                }
            }
            HStack {
                Text(model.selectedCount == 1 ? String(localized: "1 reminder") : String(localized: "\(model.selectedCount) reminders"))
                    .font(.system(size: 12)).foregroundStyle(LP.muted)
                Spacer()
                Button("Cancel") { ActivityLog.ui("Tapped Cancel"); model.close() }.buttonStyle(.ghostPill).keyboardShortcut(.cancelAction)
                Button("Import") { ActivityLog.ui("Tapped Import"); Task { await model.startImport() } }
                    .buttonStyle(.primaryPill)
                    .keyboardShortcut(.defaultAction)
                    .disabled(model.selectedCount == 0)
            }
        }
        .font(.system(size: 13))
    }
}

private struct RemindersDone: View {
    @Environment(AppEnvironment.self) private var env
    let model: RemindersImportModel

    var body: some View {
        let s = model.summary
        VStack(alignment: .leading, spacing: 8) {
            Label {
                Text(s.imported == 0 ? String(localized: "Nothing new to import")
                     : s.imported == 1 ? String(localized: "Imported 1 reminder") : String(localized: "Imported \(s.imported) reminders"))
                    .font(.system(size: 14, weight: .semibold))
            } icon: {
                Image(systemName: "checkmark.circle.fill").foregroundStyle(LP.success)
            }
            VStack(alignment: .leading, spacing: 4) {
                ForEach(s.lines, id: \.self) { Text($0) }
                if s.failed > 0 {
                    Text("Couldn't import: \(s.failed)").foregroundStyle(LP.danger)
                    if let e = model.lastError { Text(e).font(.system(size: 12)).foregroundStyle(LP.muted) }
                }
                if model.done < model.total {
                    Text("Stopped before the end. Import again to bring in the rest.").font(.system(size: 12)).foregroundStyle(LP.muted)
                }
            }
            .padding(.leading, 26)
            HStack {
                Spacer()
                Button("Done") { ActivityLog.ui("Tapped Done"); model.close() }.buttonStyle(.ghostPill).keyboardShortcut(.cancelAction)
                Button("Show Favorites") { ActivityLog.ui("Tapped Show Favorites");
                    model.close()
                    env.show(model.resultCollectionId.map { .collection($0) } ?? .all)
                }
                .buttonStyle(.primaryPill)
                .keyboardShortcut(.defaultAction)
                .disabled(s.created + s.updated == 0)
            }
            .padding(.top, 6)
        }
        .font(.system(size: 13))
    }
}
