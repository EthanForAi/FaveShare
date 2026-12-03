import SwiftUI
import LocalPocketKit
import LocalPocketUI

/// History → Favorites decisions (star on/off, "Save to collection"), kept out of the views so
/// unit tests can check them.
enum HistorySave {
    /// What tapping a clip's star does.
    enum StarAction: Equatable {
        /// Not a favorite yet: save it to Unsorted (paywalled).
        case save
        /// A favorite: turn it off. `confirm`: it is in a Team collection, so ask first.
        case unfavorite(confirm: Bool)
        /// The original is gone: say so.
        case sourceMissing
    }

    static func starAction(_ c: HistoryClip) -> StarAction {
        if c.favorited { return .unfavorite(confirm: c.favoriteTeam) }
        if c.sourceMissing { return .sourceMissing }
        return .save
    }

    /// "Save to collection" applies to clips that are here (not an image or file still on another device).
    static func canSaveToCollection(_ c: HistoryClip) -> Bool {
        c.receivedFile?.downloaded != false
    }

    /// One picker entry: `id` nil = Unsorted.
    struct Destination: Identifiable, Equatable {
        var id: String?
        var name: String
        var team: Bool
    }

    /// The picker: "Unsorted" first, then the collections in the core's order.
    static func destinations(_ collections: [CollectionInfo]) -> [Destination] {
        [Destination(id: nil, name: CoreText.unsorted, team: false)]
            + collections.map { Destination(id: $0.id, name: $0.name, team: $0.team) }
    }

    /// The device a not-downloaded clip among `ids` is still on (the first one, in list order).
    static func fromDevice(_ ids: Set<String>, in clips: [HistoryClip]) -> String? {
        clips.first { ids.contains($0.id) && $0.receivedFile?.downloaded == false }?.fromDevice
    }

    /// The selected ids in list order (what is sent to the core).
    static func ordered(_ ids: Set<String>, in clips: [HistoryClip]) -> [String] {
        clips.map(\.id).filter { ids.contains($0) }
    }
}

extension AppModel {
    /// Star turned off in History: the favorite goes to Recently Deleted; the toast offers Undo.
    /// Not paywalled (Delete in Favorites isn't). Team favorites are confirmed by the caller.
    func unfavoriteClip(_ c: HistoryClip) async {
        ActivityLog.ui("Unfavorited History clip \(ActivityLog.short(c.id))")
        do {
            guard let favId = try await core.unfavoriteClip(id: c.id) else { historyVersion += 1; return }
            historyVersion += 1
            show(SaveClipsText.removed, icon: "star.slash", tint: LP.coral, actionTitle: String(localized: "Undo")) { [weak self] in
                Task {
                    try? await self?.core.restore(ids: [favId])
                    self?.historyVersion += 1
                }
            }
        } catch { showError(error) }
    }

    /// "Save to collection" for one clip or a selection (`clips`: the list they are in, for the
    /// toast's device name). Returns false when the paywall was shown instead.
    @discardableResult
    func saveClips(_ ids: [String], to dest: HistorySave.Destination, clips: [HistoryClip]) async -> Bool {
        guard !ids.isEmpty else { return true }
        guard requirePaid() else { return false }
        ActivityLog.ui("Saved \(ids.count) History clip(s) to a collection")
        do {
            let r = try await core.saveClips(ids: ids, toCollection: dest.id)
            let t = SaveClipsText.toast(r, collection: dest.id == nil ? nil : dest.name,
                                        fromDevice: HistorySave.fromDevice(Set(ids), in: clips))
            if t.allSaved { show(t.text, icon: "star.fill", tint: LP.sun) }
            else { show(t.text, icon: "exclamationmark.triangle.fill", tint: LP.tang) }
            historyVersion += 1
            libraryVersion += 1
        } catch { showError(error) }
        return true
    }
}

/// The "Save to collection" menu (Unsorted, then collections; Team ones with the team symbol).
struct SaveToCollectionMenu<L: View>: View {
    @Environment(AppModel.self) private var model
    let pick: (HistorySave.Destination) -> Void
    @ViewBuilder let label: () -> L

    var body: some View {
        Menu {
            ForEach(HistorySave.destinations(model.collections), id: \.id) { d in
                Button { pick(d) } label: {
                    Label(d.name, systemImage: d.id == nil ? "tray" : (d.team ? "person.2.fill" : "folder"))
                }
            }
        } label: { label() }
    }
}
