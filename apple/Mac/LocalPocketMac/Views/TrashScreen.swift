import SwiftUI
import LocalPocketKit
import LocalPocketUI

/// Recently deleted: 30 days on every device, Restore or Delete now.
struct TrashScreen: View {
    @Environment(AppEnvironment.self) private var env
    @State private var selection: Set<String> = []

    var body: some View {
        let lib = env.library
        VStack(alignment: .leading, spacing: 0) {
            ScreenHeader(title: String(localized: "Recently deleted"), count: lib.trash.count == 1 ? String(localized: "1 item") : String(localized: "\(lib.trash.count) items")) {
                Button { ActivityLog.ui("Tapped Empty"); lib.requestPurge(ids: lib.trash.map(\.id)) } label: { Label("Empty", systemImage: "trash.slash") }
                    .buttonStyle(.ghostPill)
                    .disabled(lib.trash.isEmpty)
            }
            if !lib.trash.isEmpty {
                // With nothing deleted the empty state below already says this.
                NoteBanner(symbol: "clock.arrow.circlepath", tint: LP.sky,
                           text: Text("Deleted favorites wait here for 30 days on all your devices, then they are removed for good."))
                    .padding(.horizontal, 20)
                    .padding(.bottom, 8)
            }
            if lib.trash.isEmpty {
                EmptyState(title: "Nothing deleted", message: "Deleted favorites wait here for 30 days on all your devices.", symbol: "trash")
                Spacer()
            } else {
                List(selection: $selection) {
                    ForEach(lib.trash) { item in
                        HStack(spacing: 12) {
                            KindTile(item.kind, size: 40)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(item.title).font(.system(size: 13.5, weight: .medium)).lineLimit(1)
                                Text(item.daysLeft == 1 ? String(localized: "1 day left") : String(localized: "\(item.daysLeft) days left"))
                                    .font(.system(size: 12)).foregroundStyle(item.daysLeft <= 3 ? LP.tang : LP.muted)
                            }
                            Spacer()
                            Button("Restore") { ActivityLog.ui("Tapped Restore"); Task { await lib.restore(ids: [item.id]) } }.buttonStyle(.ghostPill)
                            Button("Delete now") { ActivityLog.ui("Tapped Delete now"); lib.requestPurge(ids: [item.id]) }
                                .buttonStyle(.textPill)
                                .foregroundStyle(LP.danger)
                        }
                        .padding(.vertical, 4)
                        .tag(item.id)
                        .lpListRow(selected: selection.contains(item.id))
                        .accessibilityElement(children: .contain)
                    }
                }
                .listStyle(.inset)
                .scrollContentBackground(.hidden)
                .contextMenu(forSelectionType: String.self) { ids in
                    Button("Restore") { ActivityLog.ui("Tapped Restore"); Task { await lib.restore(ids: Array(ids)) } }
                    Button("Delete Now…", role: .destructive) { ActivityLog.ui("Tapped Delete Now…"); lib.requestPurge(ids: Array(ids)) }
                }
                .onDeleteCommand { lib.requestPurge(ids: Array(selection)) }
            }
        }
        .task { await lib.refreshCounts() }
    }
}
