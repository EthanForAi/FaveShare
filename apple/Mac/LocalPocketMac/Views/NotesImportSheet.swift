import SwiftUI
import LocalPocketKit
import LocalPocketUI

/// File › Import from Apple Notes…
struct NotesImportSheet: View {
    @Environment(AppEnvironment.self) private var env

    var body: some View {
        let model = env.notesImport
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 10) {
                Image(systemName: "note.text")
                    .font(.system(size: 18, weight: .semibold))
                    .foregroundStyle(LP.primary)
                    .frame(width: 28, height: 28)
                Text("Import from Apple Notes").font(LP.display(17, .semibold))
            }
            content(model)
        }
        .padding(20)
        .frame(width: 480)
        .background(LP.surface)
        .interactiveDismissDisabled(model.phase == .importing)
        // Back from System Settings: see whether Full Disk Access was turned on (this import only).
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            if model.phase == .choose { model.refreshStorageAccess() }
        }
    }

    @ViewBuilder
    private func content(_ model: NotesImportModel) -> some View {
        switch model.phase {
        case .intro: IntroStep(model: model)
        case .connecting: WaitStep(text: String(localized: "Opening Apple Notes…"), model: model)
        case .denied: DeniedStep(model: model)
        case .notesMissing:
            MessageStep(model: model, symbol: "exclamationmark.triangle", text: String(localized: "Apple Notes isn't on this Mac."))
        case .failed(let message):
            MessageStep(model: model, symbol: "exclamationmark.triangle", text: message, retry: true)
        case .choose: ChooseStep(model: model)
        case .importing: ImportingStep(model: model)
        case .done: DoneStep(model: model)
        }
    }
}

private struct IntroStep: View {
    let model: NotesImportModel

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("FaveShare copies your notes into Favorites. Your notes stay in Apple Notes, unchanged.")
                .fixedSize(horizontal: false, vertical: true)
            point("folder", String(localized: "Each Notes folder becomes a collection."))
            point("lock", String(localized: "Imported notes are Only me. Share a collection with your Team when you want to."))
            point("arrow.clockwise", String(localized: "Import again any time: only new and changed notes come in."))
            if model.storageAvailable {
                point("photo", String(localized: "PDFs, photos and scans need Full Disk Access. You can turn it on in the next step, or leave them in Notes."))
            } else {
                point("photo", String(localized: "Apple Notes doesn't share photos, scans or drawings with other apps, so those stay in Notes."))
            }
            Text("macOS will ask you to let FaveShare read Notes.")
                .font(.system(size: 12)).foregroundStyle(LP.muted)
                .padding(.top, 4)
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

private struct WaitStep: View {
    let text: String
    let model: NotesImportModel

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 10) {
                ProgressView().controlSize(.small)
                Text(text)
            }
            HStack {
                Spacer()
                Button("Cancel") { ActivityLog.ui("Tapped Cancel"); model.close() }.buttonStyle(.ghostPill).keyboardShortcut(.cancelAction)
            }
        }
        .font(.system(size: 13))
    }
}

private struct DeniedStep: View {
    let model: NotesImportModel

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label("FaveShare isn't allowed to read Apple Notes.", systemImage: "hand.raised")
                .font(.system(size: 13, weight: .semibold))
            Text("Open System Settings › Privacy & Security › Automation, turn on Notes under FaveShare, then try again.")
                .font(.system(size: 13)).fixedSize(horizontal: false, vertical: true)
            HStack {
                Spacer()
                Button("Cancel") { ActivityLog.ui("Tapped Cancel"); model.close() }.buttonStyle(.ghostPill).keyboardShortcut(.cancelAction)
                Button("Open System Settings") { ActivityLog.ui("Tapped Open System Settings"); model.openAutomationSettings() }.buttonStyle(.ghostPill)
                Button("Try Again") { ActivityLog.ui("Tapped Try Again"); Task { await model.connect() } }.buttonStyle(.primaryPill).keyboardShortcut(.defaultAction)
            }
            .padding(.top, 6)
        }
    }
}

private struct MessageStep: View {
    let model: NotesImportModel
    let symbol: String
    let text: String
    var retry = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Label(text, systemImage: symbol).font(.system(size: 13)).fixedSize(horizontal: false, vertical: true)
            HStack {
                Spacer()
                Button("Close") { ActivityLog.ui("Tapped Close"); model.close() }.buttonStyle(.ghostPill).keyboardShortcut(.cancelAction)
                if retry {
                    Button("Try Again") { ActivityLog.ui("Tapped Try Again"); Task { await model.connect() } }.buttonStyle(.primaryPill).keyboardShortcut(.defaultAction)
                }
            }
        }
    }
}

private struct ChooseStep: View {
    @Bindable var model: NotesImportModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Folders").font(.system(size: 13, weight: .semibold))
                Spacer()
                Button(model.allSelected ? "Select None" : "Select All") { model.setAll(!model.allSelected) }
                    .buttonStyle(.textPill)
                    .disabled(model.rows.allSatisfy { $0.folder.noteCount == 0 })
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 2) {
                    if model.rows.isEmpty {
                        Text("No folders in Apple Notes.").foregroundStyle(LP.muted).padding(10)
                    }
                    ForEach($model.rows) { $row in
                        FolderRowView(row: $row, showsAccount: model.showsAccounts)
                    }
                }
                .padding(6)
            }
            .frame(minHeight: 120, maxHeight: 260)
            .background(LP.surface2, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(LP.line, lineWidth: 1))

            Toggle("Keep Notes folders as collections", isOn: $model.foldersAsCollections)
                .toggleStyle(.checkbox)
            if model.storageAvailable { StorageRow(model: model) }
            if !model.foldersAsCollections {
                HStack {
                    Text("Put all notes in")
                    Picker("Put all notes in", selection: $model.targetCollectionId) {
                        Text("Unsorted").tag("")
                        Divider()
                        ForEach(model.collections) { c in Text(c.name).tag(c.id) }
                    }
                    .labelsHidden()
                    .frame(maxWidth: 220)
                }
            }
            HStack {
                Text(model.selectedNoteCount == 1 ? String(localized: "1 note") : String(localized: "\(model.selectedNoteCount) notes"))
                    .font(.system(size: 12)).foregroundStyle(LP.muted)
                Spacer()
                Button("Cancel") { ActivityLog.ui("Tapped Cancel"); model.close() }.buttonStyle(.ghostPill).keyboardShortcut(.cancelAction)
                Button("Import") { ActivityLog.ui("Tapped Import"); Task { await model.startImport() } }
                    .buttonStyle(.primaryPill)
                    .keyboardShortcut(.defaultAction)
                    .disabled(model.selectedNoteCount == 0)
            }
        }
        .font(.system(size: 13))
    }
}

private struct FolderRowView: View {
    @Binding var row: NotesImportModel.FolderRow
    let showsAccount: Bool

    var body: some View {
        Toggle(isOn: $row.selected) {
            HStack(spacing: 6) {
                Image(systemName: row.folder.isRecentlyDeleted ? "trash" : "folder")
                    .foregroundStyle(LP.muted)
                    .frame(width: 18)
                Text(row.folder.name.isEmpty ? String(localized: "Notes") : row.folder.name)
                    .lineLimit(1)
                if showsAccount && row.depth == 0 {
                    Text(row.folder.accountName).font(.system(size: 11)).foregroundStyle(LP.muted).lineLimit(1)
                }
                Spacer()
                Text("\(row.folder.noteCount)").monospacedDigit().foregroundStyle(LP.muted)
            }
        }
        .toggleStyle(.checkbox)
        .disabled(row.folder.noteCount == 0)
        .padding(.leading, CGFloat(row.depth) * 18)
        .padding(.vertical, 3)
        .padding(.horizontal, 4)
    }
}

private struct ImportingStep: View {
    let model: NotesImportModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            ProgressView(value: Double(model.done), total: Double(max(model.total, 1)))
            Text("Importing \(model.done) of \(model.total) notes…")
                .font(.system(size: 13)).monospacedDigit()
            HStack {
                Spacer()
                Button("Stop") { ActivityLog.ui("Tapped Stop"); model.cancel() }.buttonStyle(.ghostPill).keyboardShortcut(.cancelAction)
            }
        }
    }
}

private struct DoneStep: View {
    @Environment(AppEnvironment.self) private var env
    let model: NotesImportModel

    var body: some View {
        let s = model.summary
        VStack(alignment: .leading, spacing: 8) {
            Label {
                Text(s.notesImported == 0 ? String(localized: "Nothing new to import")
                     : s.notesImported == 1 ? String(localized: "Imported 1 note") : String(localized: "Imported \(s.notesImported) notes"))
                    .font(.system(size: 14, weight: .semibold))
            } icon: {
                Image(systemName: "checkmark.circle.fill").foregroundStyle(LP.success)
            }
            VStack(alignment: .leading, spacing: 4) {
                line(s.created, String(localized: "New favorites: \(s.created)"))
                line(s.updated, String(localized: "Updated because they changed in Notes: \(s.updated)"))
                line(s.images + s.files, String(localized: "Images and files: \(s.images + s.files)"))
                line(s.collectionsCreated, String(localized: "New collections: \(s.collectionsCreated)"))
                line(s.unchanged, String(localized: "Already imported, unchanged: \(s.unchanged)"))
                line(s.deletedHere, String(localized: "Deleted in FaveShare, not brought back: \(s.deletedHere)"))
                line(s.locked, String(localized: "Locked notes skipped: \(s.locked)"))
                line(s.empty, String(localized: "Empty notes skipped: \(s.empty)"))
                line(s.alreadyHere, String(localized: "Already in FaveShare, not saved twice: \(s.alreadyHere)"))
                if s.usedStorage {
                    line(s.photosOnly, String(localized: "Notes whose attachments aren't on this Mac yet: \(s.photosOnly)"))
                    line(s.attachmentsLeft, String(localized: "Attachments not on this Mac yet (open the note in Notes, then import again): \(s.attachmentsLeft)"))
                } else {
                    line(s.photosOnly, String(localized: "Notes with only photos or scans, left in Notes: \(s.photosOnly)"))
                    line(s.attachmentsLeft, String(localized: "Attachments that stayed in Notes (photos, scans, drawings): \(s.attachmentsLeft)"))
                    if model.storageAvailable && s.photosOnly + s.attachmentsLeft > 0 {
                        Text("Turn on Full Disk Access for FaveShare to bring these in too.")
                            .font(.system(size: 12)).foregroundStyle(LP.muted)
                    }
                }
                line(s.failed, String(localized: "Couldn't import: \(s.failed)"), warn: true)
                if s.failed > 0, let e = model.lastError {
                    Text(e).font(.system(size: 12)).foregroundStyle(LP.muted).fixedSize(horizontal: false, vertical: true)
                }
                if model.done < model.total {
                    Text("Stopped before the end. Import again to bring in the rest.")
                        .font(.system(size: 12)).foregroundStyle(LP.muted)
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
                .disabled(s.favoritesAdded + s.updated == 0)
            }
            .padding(.top, 6)
        }
        .font(.system(size: 13))
    }

    @ViewBuilder
    private func line(_ n: Int, _ text: String, warn: Bool = false) -> some View {
        if n > 0 { Text(text).foregroundStyle(warn ? LP.danger : LP.ink) }
    }
}

/// Direct-download build: PDFs, photos and scans come from Notes' storage, which needs Full
/// Disk Access. Shown only in this import; System Settings opens only on a click.
private struct StorageRow: View {
    @Bindable var model: NotesImportModel

    var body: some View {
        if model.storageAccess {
            VStack(alignment: .leading, spacing: 2) {
                Toggle("Also bring in PDFs, photos and scans", isOn: $model.useStorage).toggleStyle(.checkbox)
                Text("Full Disk Access is on. FaveShare only reads Notes' files, never changes them.")
                    .font(.system(size: 12)).foregroundStyle(LP.muted).padding(.leading, 20)
            }
        } else {
            VStack(alignment: .leading, spacing: 8) {
                Label {
                    Text("PDFs, photos and scans stay in Notes unless FaveShare has Full Disk Access. Turn on FaveShare in System Settings › Privacy & Security › Full Disk Access, then come back here.")
                        .fixedSize(horizontal: false, vertical: true)
                } icon: {
                    Image(systemName: "lock.doc").foregroundStyle(LP.muted)
                }
                HStack(spacing: 8) {
                    Button("Open System Settings…") { ActivityLog.ui("Tapped Open System Settings…"); model.openFullDiskAccessSettings() }.buttonStyle(.ghostPill)
                    Button("Check Again") { ActivityLog.ui("Tapped Check Again"); model.refreshStorageAccess() }.buttonStyle(.textPill)
                }
                .padding(.leading, 24)
            }
            .padding(10)
            .background(LP.surface2, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
        }
    }
}
