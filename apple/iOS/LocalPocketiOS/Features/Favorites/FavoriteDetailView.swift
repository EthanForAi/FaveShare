import SwiftUI
import AVKit
import QuickLook
import UIKit
import LocalPocketKit
import LocalPocketUI

/// Detail: preview, "Not on this iPhone yet", Keep offline, conflict, info, Copy + Share.
struct FavoriteDetailView: View {
    let id: String
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var detail: FavoriteDetail?
    @State private var missing = false
    @State private var showDelete = false
    @State private var showBlockedShare = false
    @State private var showEdit = false
    @State private var quickLook: URL?
    @State private var player: PlayerItem?

    struct PlayerItem: Identifiable { let id = UUID(); let url: URL }

    var body: some View {
        Group {
            if let d = detail {
                content(d)
            } else if missing {
                ContentUnavailableView("This favorite was deleted", systemImage: "trash",
                                       description: Text("It is in Recently Deleted for 30 days."))
            } else {
                ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .background(LP.bg)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(.visible, for: .navigationBar)
        .toolbar(.hidden, for: .tabBar)
        .task(id: model.libraryVersion) { await load() }
    }

    private func load() async {
        do {
            let d = try await model.core.favorite(id: id)
            withAnimation(LP.spring) { detail = d }
        } catch {
            missing = true
            detail = nil
        }
    }

    // MARK: Layout

    @ViewBuilder
    private func content(_ d: FavoriteDetail) -> some View {
        let s = d.summary
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                PreviewBlock(detail: d, onPlay: { url in player = PlayerItem(url: url) }, onQuickLook: { quickLook = $0 })
                titleBlock(d)
                if s.localState == .remote || s.localState == .downloading || model.transfers[s.id] != nil {
                    downloadCard(d)
                }
                if let c = d.conflict { ConflictCard(conflict: c, favoriteId: s.id) }
                if !s.kind.isTextual { keepOfflineCard(d) }
                infoCard(d)
                if !d.notes.isEmpty || !d.tags.isEmpty { notesCard(d) }
            }
            .padding(16)
            .padding(.bottom, 8)
        }
        .navigationTitle(s.title)
        .keyboardDismissal()
        .toolbar {
            ToolbarItemGroup(placement: .topBarTrailing) {
                Button { Task { await model.setPinned(s.id, !s.pinned) } } label: {
                    Image(systemName: s.pinned ? "pin.fill" : "pin")
                        .foregroundStyle(s.pinned ? LP.primary : LP.ink)
                        .symbolEffect(.bounce, value: s.pinned)
                }
                .accessibilityLabel(s.pinned ? "Unpin" : "Pin to top")
                Button { showDelete = true } label: { Image(systemName: "trash").foregroundStyle(LP.danger) }
                    .accessibilityLabel("Delete")
                    .accessibilityIdentifier("detail.delete")
            }
        }
        .safeAreaInset(edge: .bottom) { actionBar(d) }
        .sheet(isPresented: $showDelete) {
            DeleteConfirmSheet(title: s.title, members: model.myOtherDevices) {
                Task {
                    await model.delete(id: s.id, title: s.title)
                    if model.favoritesPath.last == s.id { model.favoritesPath.removeLast() } else { dismiss() }
                }
            }
            .logScreen("Delete confirm sheet")
        }
        .sheet(isPresented: $showBlockedShare) { BlockedShareSheet(detail: d).logScreen("Share blocked sheet") }
        .sheet(isPresented: $showEdit) { EditFavoriteSheet(detail: d).logScreen("Edit favorite sheet") }
        .quickLookPreview($quickLook)
        .fullScreenCover(item: $player) { item in
            VideoPlayer(player: AVPlayer(url: item.url)).ignoresSafeArea()
                .overlay(alignment: .topTrailing) {
                    Button { player = nil } label: {
                        Image(systemName: "xmark").font(.headline).padding(12).background(Circle().fill(.ultraThinMaterial))
                    }
                    .padding()
                    .accessibilityLabel("Close")
                }
        }
    }

    private func titleBlock(_ d: FavoriteDetail) -> some View {
        HStack(alignment: .top) {
            VStack(alignment: .leading, spacing: 4) {
                Text(d.summary.title).font(.lpDisplay(.title3, weight: .semibold)).foregroundStyle(LP.ink)
                    .fixedSize(horizontal: false, vertical: true)
                Text(metaLine(d)).font(.subheadline).foregroundStyle(LP.muted)
            }
            Spacer()
            Button { showEdit = true } label: {
                Image(systemName: "pencil").font(.body.weight(.medium)).foregroundStyle(LP.ink).frame(width: 40, height: 40)
                    .background(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).fill(LP.surface))
                    .overlay(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
                    .frame(width: 44, height: 44)
            }
            .accessibilityLabel("Edit")
        }
    }

    private func metaLine(_ d: FavoriteDetail) -> String {
        var parts = [d.summary.kind.label]
        if let info = d.info { parts.append(info) }
        if let b = d.summary.byteSize { parts.append(Fmt.bytes(b)) }
        return parts.joined(separator: " · ")
    }

    // MARK: Cards

    private func downloadCard(_ d: FavoriteDetail) -> some View {
        let s = d.summary
        let progress = model.transfers[s.id]
        return Card {
            HStack(spacing: 10) {
                Image(systemName: "icloud.and.arrow.down").font(.title3.weight(.semibold)).foregroundStyle(LP.primary)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Not on this iPhone yet").font(.headline).foregroundStyle(LP.ink)
                    Text("\(Fmt.bytes(s.byteSize)), stored on your \(d.originDeviceName == model.core.deviceName ? model.otherDeviceName() : d.originDeviceName).")
                        .font(.subheadline).foregroundStyle(LP.muted)
                }
            }
            if let progress {
                ProgressBar(value: progress)
                Text("Downloading from \(model.otherDeviceName())… \(Int(progress * 100))%")
                    .font(.footnote).foregroundStyle(LP.muted).monospacedDigit()
                    .accessibilityIdentifier("detail.progress")
            } else {
                if let reason = model.pausedTransfers[s.id] {
                    Label(pausedText(reason), systemImage: "pause.circle.fill")
                        .font(.footnote.weight(.semibold)).foregroundStyle(LP.tang)
                }
                Button { Task { await model.download(s.id) } } label: {
                    Label(model.coordinator.networkAllowed ? "Download · \(Fmt.bytes(s.byteSize))" : "Download on Wi-Fi",
                          systemImage: "arrow.down.circle.fill")
                }
                .buttonStyle(BigButtonStyle(kind: model.coordinator.networkAllowed ? .primary : .ghost))
                .accessibilityIdentifier("detail.download")
            }
        }
        .transition(.scale(scale: 0.95).combined(with: .opacity))
    }

    private func pausedText(_ r: TransferPauseReason) -> String {
        switch r {
        case .noSpace(let needed):
            return String(localized: "Paused. Free up \(Fmt.bytes(needed)) on this iPhone.")
        case .networkNotAllowed:
            return String(localized: "Paused until you're on Wi-Fi.")
        case .disconnected:
            return String(localized: "Paused. It continues when your \(model.otherDeviceName()) is nearby.")
        }
    }

    private func keepOfflineCard(_ d: FavoriteDetail) -> some View {
        Card {
            Toggle(isOn: Binding(get: { d.keepOffline }, set: { v in Task { await setKeepOffline(d, v) } })) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Keep offline").font(.headline)
                    Text("Stays on this iPhone even when space runs low.").font(.footnote).foregroundStyle(LP.muted)
                }
            }
            .tint(LP.primary)
            .accessibilityIdentifier("detail.keepOffline")
        }
    }

    private func setKeepOffline(_ d: FavoriteDetail, _ keep: Bool) async {
        await model.setKeepOffline(d.id, keep: keep, isRemote: d.summary.localState == .remote)
        await load()
    }

    private func infoCard(_ d: FavoriteDetail) -> some View {
        let s = d.summary
        let coll = model.collections.first { $0.id == s.collectionId }
        return Card {
            InfoRow(label: "Collection") {
                Menu {
                    MoveToItems(item: s)
                } label: {
                    HStack(spacing: 6) {
                        Circle().fill(coll.map { LP.collectionColor($0.colorIndex) } ?? LP.muted).frame(width: 8, height: 8)
                        Text(coll?.name ?? String(localized: "Unsorted")).foregroundStyle(LP.ink)
                        Image(systemName: "chevron.up.chevron.down").font(.caption2).foregroundStyle(LP.muted)
                    }
                }
                .accessibilityLabel(Text("Collection: \(coll?.name ?? String(localized: "Unsorted"))"))
            }
            Divider().overlay(LP.line)
            InfoRow(label: "Added") {
                if let who = d.addedBy {
                    Text("\(Fmt.day(d.createdAt)) by \(who)").foregroundStyle(LP.ink)
                } else {
                    Text("\(Fmt.day(d.createdAt)) on \(d.originDeviceName)").foregroundStyle(LP.ink)
                }
            }
            if model.groupState?.isTeam == true {
                Divider().overlay(LP.line)
                InfoRow(label: "Shared") {
                    Label(d.team ? String(localized: "With your team") : String(localized: "Only me"),
                          systemImage: d.team ? "person.2.fill" : "lock.fill")
                        .foregroundStyle(d.team ? LP.mint : LP.muted)
                }
            }
            Divider().overlay(LP.line)
            InfoRow(label: "Sync") { DeliveryBadge(s.delivery, localState: s.localState, byteSize: s.byteSize) }
            if d.deliveries.count > 1 {
                Divider().overlay(LP.line)
                VStack(alignment: .leading, spacing: 8) {
                    Text("Where it lives").font(.footnote.weight(.semibold)).foregroundStyle(LP.muted)
                    ForEach(d.deliveries) { dv in
                        HStack(spacing: 10) {
                            Image(systemName: dv.deviceKind.symbol).foregroundStyle(LP.muted).frame(width: 22)
                            Text(dv.deviceName).font(.subheadline.weight(.semibold))
                            Spacer()
                            Text(deliveryText(dv)).font(.footnote.weight(.semibold)).foregroundStyle(dv.ok ? LP.mint : LP.tang)
                                .multilineTextAlignment(.trailing)
                        }
                        .accessibilityElement(children: .combine)
                    }
                }
            }
        }
    }

    /// Localized wording for a "Where it lives" line; the core's English text only for `.other`.
    private func deliveryText(_ dv: DeviceDelivery) -> String {
        switch dv.code {
        case .savedHere: return String(localized: "Saved here")
        case .upToDate: return String(localized: "Up to date")
        case .sending: return String(localized: "Sending…")
        case .waitingForWiFi: return String(localized: "Waiting for Wi-Fi")
        case .offline: return String(localized: "Offline · catches up when it is back")
        case .downloadsWhenOpened: return String(localized: "Downloads when opened")
        case .downloading:
            if let p = model.transfers[id] { return String(localized: "Downloading… \(Int(p * 100))%") }
            return String(localized: "Downloading…")
        case .differentVersion: return String(localized: "Has a different version")
        case .notPaired: return String(localized: "Not paired")
        case .paused: return String(localized: "Sync paused")
        case .updateRequired: return String(localized: "Needs a FaveShare update")
        case .other: return dv.status
        }
    }

    private func notesCard(_ d: FavoriteDetail) -> some View {
        Card {
            if !d.notes.isEmpty {
                Text("Notes").font(.footnote.weight(.semibold)).foregroundStyle(LP.muted)
                Text(d.notes).font(.subheadline)
            }
            if !d.tags.isEmpty {
                HStack(spacing: 6) {
                    ForEach(d.tags, id: \.self) { t in
                        Text("#\(t)").font(.footnote.weight(.semibold)).foregroundStyle(LP.primary)
                            .padding(.horizontal, 10).padding(.vertical, 4)
                            .background(Capsule().fill(LP.primary.opacity(0.12)))
                    }
                }
            }
        }
    }

    // MARK: Actions

    private func actionBar(_ d: FavoriteDetail) -> some View {
        HStack(spacing: 10) {
            Button { ActivityLog.ui("Tapped Copy"); Task { await copy(d) } } label: { Label("Copy", systemImage: "doc.on.doc") }
                .buttonStyle(BigButtonStyle(kind: .ghost))
                .accessibilityIdentifier("detail.copy")
            Button { ActivityLog.ui("Tapped Share"); Task { await share(d) } } label: { Label("Share", systemImage: "square.and.arrow.up") }
                .buttonStyle(BigButtonStyle(kind: .primary))
                .accessibilityIdentifier("detail.share")
        }
        .padding(.horizontal, 16).padding(.top, 10).padding(.bottom, 6)
        .background(LP.surface.opacity(0.96).ignoresSafeArea(edges: .bottom))
        .overlay(alignment: .top) { Rectangle().fill(LP.line).frame(height: 1) }
    }

    private func copy(_ d: FavoriteDetail) async {
        let s = d.summary
        let pb = UIPasteboard.general
        if s.kind.isTextual {
            if s.kind == .link, let u = URL(string: d.body ?? "") { pb.url = u; pb.string = u.absoluteString } else { pb.string = d.body ?? s.title }
        } else {
            guard let url = try? await model.core.fileURL(favoriteId: s.id) else {
                model.show(String(localized: "Download it first to copy the file."), icon: "arrow.down.circle", tint: LP.tang)
                return
            }
            PasteboardFile.write(url, kind: s.kind, filename: d.filename, mime: d.mime, to: pb)
        }
        ClipboardReader.markOwnWrite()
        model.show(String(localized: "Copied. Paste it in any app."), icon: "doc.on.doc.fill")
    }

    /// TC21/TC29/TC30: the system share sheet; the user picks the chat and sends in that app.
    private func share(_ d: FavoriteDetail) async {
        if !(await Self.share(d, model: model)) { showBlockedShare = true }
    }

    /// The share sheet for a favorite (this screen and the Favorites list's row menu). Returns
    /// false when its file is not on this iPhone yet (the caller explains with
    /// `BlockedShareSheet`).
    static func share(_ d: FavoriteDetail, model: AppModel) async -> Bool {
        let s = d.summary
        if s.kind.isTextual {
            if s.kind == .link, let u = URL(string: d.body ?? "") { ShareService.present([u]) } else { ShareService.present([d.body ?? s.title]) }
            return true
        }
        guard let url = try? await model.core.fileURL(favoriteId: s.id) else { return false }
        do {
            ShareService.present([try ShareService.namedCopy(of: url, filename: d.filename)])
        } catch { model.showError(error) }
        return true
    }
}

/// Label + value row in the info card.
struct InfoRow<Value: View>: View {
    let label: LocalizedStringKey
    @ViewBuilder var value: Value
    var body: some View {
        HStack {
            Text(label).font(.subheadline).foregroundStyle(LP.muted).frame(width: 96, alignment: .leading)
            value.font(.subheadline).frame(maxWidth: .infinity, alignment: .leading)
        }
        .frame(minHeight: 30)
    }
}

/// "Edited on both devices" card (sync conflict copies are P0).
struct ConflictCard: View {
    let conflict: ConflictInfo
    let favoriteId: String
    @Environment(AppModel.self) private var model

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label("Edited on both devices", systemImage: "exclamationmark.triangle.fill")
                .font(.headline).foregroundStyle(LP.coral)
            Text("Both versions are safe. Choose the one to keep.").font(.subheadline).foregroundStyle(LP.muted)
            version(conflict.a, .a)
            version(conflict.b, .b)
            Button("Keep both") { ActivityLog.ui("Tapped Keep both"); resolve(.keepBoth) }
                .font(.subheadline.weight(.semibold))
                .frame(minHeight: 44)
        }
        .padding(14)
        .background(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).fill(LP.coral.opacity(0.06)))
        .overlay(RoundedRectangle(cornerRadius: LP.radiusL, style: .continuous).strokeBorder(LP.coral.opacity(0.45), lineWidth: 1))
    }

    private func version(_ v: ConflictVersion, _ choice: ConflictChoice) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("\(v.deviceName) · \(Fmt.day(v.editedAt))").font(.footnote.weight(.semibold)).foregroundStyle(LP.muted)
            Text(v.text).font(.subheadline).foregroundStyle(LP.ink)
            Button("Keep this one") { ActivityLog.ui("Tapped Keep this one"); resolve(choice) }.buttonStyle(PillButtonStyle())
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(12)
        .background(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).fill(LP.surface))
        .overlay(RoundedRectangle(cornerRadius: LP.radiusM, style: .continuous).strokeBorder(LP.line))
    }

    private func resolve(_ c: ConflictChoice) {
        Task {
            do {
                try await model.core.resolveConflict(favoriteId: favoriteId, choice: c)
                model.show(c == .keepBoth ? String(localized: "Kept both versions") : String(localized: "Version kept on all your devices"))
            } catch { model.showError(error) }
        }
    }
}

/// Explains why a remote file can't be shared yet, with a Download button.
struct BlockedShareSheet: View {
    let detail: FavoriteDetail
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Share “\(detail.summary.title)”").font(.lpDisplay(.title3, weight: .semibold)).lineLimit(2)
            NoteBanner(icon: "arrow.down.circle.fill",
                       text: Text("Download it first (\(Fmt.bytes(detail.summary.byteSize))) to share the full file."), tint: LP.tang)
            Text("You choose the chat and press send in that app. FaveShare never sends for you.")
                .font(.footnote).foregroundStyle(LP.muted)
            Spacer(minLength: 0)
            Button { dismiss(); Task { await model.download(detail.id) } } label: {
                Label(model.coordinator.networkAllowed ? "Download now" : "Download on Wi-Fi", systemImage: "arrow.down.circle.fill")
            }
            .buttonStyle(BigButtonStyle())
            .accessibilityIdentifier("share.blocked.download")
            Button("Not now") { ActivityLog.ui("Tapped Not now"); dismiss() }.buttonStyle(BigButtonStyle(kind: .ghost))
        }
        .padding(20)
        .presentationDetents([.height(340)])
        .presentationCornerRadius(28)
        .presentationBackground(LP.surface)
    }
}

/// What is typed in the Edit sheet, and the favorite as it was when the sheet opened.
struct FavoriteEdit {
    private let start: FavoriteDetail
    var title: String
    var body: String
    var notes: String

    init(_ d: FavoriteDetail) {
        start = d
        title = d.summary.title
        body = d.body ?? ""
        notes = d.notes
    }

    /// Saves only what was changed here; what another device wrote meanwhile is kept.
    func save(to core: any LocalPocketCore) async throws {
        try await core.saveEdit(from: start, title: title == start.summary.title ? nil : title,
                                body: start.summary.kind.isTextual && body != start.body ? body : nil,
                                notes: notes == start.notes ? nil : notes)
    }
}

/// Edit title (and text for textual items).
struct EditFavoriteSheet: View {
    private let detail: FavoriteDetail
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var edit: FavoriteEdit

    init(detail: FavoriteDetail) {
        self.detail = detail
        // The first one stays while the sheet is open; `detail` follows the library.
        _edit = State(initialValue: FavoriteEdit(detail))
    }

    var body: some View {
        NavigationStack {
            Form {
                Section("Title") { TextField("Title", text: $edit.title) }
                if detail.summary.kind.isTextual {
                    Section(detail.summary.kind == .link ? "Link" : "Text") {
                        TextEditor(text: $edit.body).frame(minHeight: 140)
                            .font(detail.summary.kind == .code ? .body.monospaced() : .body)
                    }
                }
                Section("Notes") { TextField("Optional", text: $edit.notes, axis: .vertical) }
            }
            .scrollContentBackground(.hidden)
            .background(LP.bg)
            .navigationTitle("Edit")
            .keyboardDismissal()
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { ActivityLog.ui("Tapped Cancel"); dismiss() } }
                ToolbarItem(placement: .confirmationAction) { Button("Save") { ActivityLog.ui("Tapped Save"); save() }.bold() }
            }
        }
    }

    private func save() {
        Task {
            do {
                try await edit.save(to: model.core)
                dismiss()
                model.show(model.onMyDevices(String(localized: "Saved on all your devices"), alone: String(localized: "Saved")))
            } catch { model.showError(error) }
        }
    }
}
