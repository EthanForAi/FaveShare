import SwiftUI
import LocalPocketKit
import LocalPocketUI

/// "Move to" decisions, kept out of the views so unit tests can check them.
enum MoveTo {
    /// One menu entry. `current`: the favorite is already in it (shown with a checkmark, can't be picked).
    struct Entry: Identifiable, Equatable {
        var destination: HistorySave.Destination
        var current: Bool
        var id: String? { destination.id }
    }

    /// "Unsorted" first, then the collections in the core's order. Empty when there is nowhere
    /// else to go (an unsorted favorite and no collections): the row menu then leaves "Move to" out.
    static func entries(_ collections: [CollectionInfo], current: String?) -> [Entry] {
        let all = HistorySave.destinations(collections).map { Entry(destination: $0, current: $0.id == current) }
        return all.contains { !$0.current } ? all : []
    }
}

extension AppModel {
    /// Moves a favorite to another collection (`dest.id` nil = Unsorted) and says where it went.
    func moveFavorite(_ id: String, to dest: HistorySave.Destination) async {
        ActivityLog.ui("Moved favorite \(ActivityLog.short(id)) to \(dest.id.map { ActivityLog.short($0) } ?? "Unsorted")")
        do {
            try await core.move(ids: [id], toCollection: dest.id)
            show(String(localized: "Moved to “\(dest.name)”"), icon: "folder.fill", tint: LP.primary)
        } catch { showError(error) }
    }
}

/// The entries of a "Move to" menu for one favorite (row menu and the favorite's Collection row).
struct MoveToItems: View {
    @Environment(AppModel.self) private var model
    let item: FavoriteSummary

    var body: some View {
        ForEach(MoveTo.entries(model.collections, current: item.collectionId)) { e in
            let d = e.destination
            Button { Task { await model.moveFavorite(item.id, to: d) } } label: {
                Label(d.name, systemImage: e.current ? "checkmark" : d.id == nil ? "tray" : d.team ? "person.2.fill" : "folder")
            }
            .disabled(e.current)
        }
    }
}
