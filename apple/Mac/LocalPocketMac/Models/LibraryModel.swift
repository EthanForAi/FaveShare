import AppKit
import Observation
import LocalPocketKit

/// Sidebar destinations of the main window.
enum SidebarItem: Hashable {
    /// For the activity log: never a collection's name.
    var logName: String {
        switch self {
        case .collection(let id): return "collection \(ActivityLog.short(id))"
        default: return "\(self)"
        }
    }

    case all
    case unsorted
    case collection(String)
    case history
    case trash
    case devices
    case settings

    var showsFavorites: Bool {
        switch self {
        case .all, .unsorted, .collection: return true
        default: return false
        }
    }
}

/// Favorites, collections and Recently deleted for the main window.
///
/// Holds only what the visible screen needs and re-queries the core after events (architecture §11.1).
@MainActor
@Observable
final class LibraryModel {
    @ObservationIgnored let core: any LocalPocketCore
    @ObservationIgnored let toasts: ToastCenter
    /// Set by AppEnvironment: true when paid features may be used, else opens the subscription screen.
    @ObservationIgnored var requirePaid: () -> Bool = { true }
    @ObservationIgnored let status: SyncStatusModel

    static let pageSize = 200
    /// Where "Copy" puts favorites and "Save clipboard" reads from (unit tests use a private pasteboard).
    @ObservationIgnored var pasteboard: NSPasteboard = .general
    /// Opens Finder with these files selected (unit tests record the URLs instead).
    @ObservationIgnored var revealInFinder: ([URL]) -> Void = { NSWorkspace.shared.activateFileViewerSelecting($0) }

    // MARK: Navigation and list state

    var sidebar: SidebarItem = .all {
        didSet {
            guard oldValue != sidebar else { return }
            ActivityLog.screen(sidebar.logName)
            search = ""
            kindFilter = .all
            selection = []
            Task { await reload() }
        }
    }
    var search = "" { didSet { if oldValue != search { scheduleReload() } } }
    var kindFilter: KindFilter = .all { didSet { if oldValue != kindFilter { Task { await reload() } } } }

    private(set) var items: [FavoriteSummary] = []
    private(set) var hasMore = false
    private(set) var collections: [CollectionInfo] = []
    private(set) var allCount = 0
    private(set) var unsortedCount = 0
    /// collectionId → favorites in it (from `counts()`).
    private(set) var collectionCounts: [String: Int] = [:]
    private(set) var historyCount = 0
    private(set) var trash: [TrashItem] = []
    /// Ids that just arrived from another device; rows glow briefly.
    private(set) var freshIds: Set<String> = []
    /// favoriteId → 0…1 while a file transfer runs.
    private(set) var transfers: [String: Double] = [:]

    var selection: Set<String> = [] {
        didSet {
            guard oldValue != selection else { return }
            textExpanded = false
            editorWantsKeyboard = false
            // Opened but not changed: nothing to come back to.
            bodyDrafts = bodyDrafts.filter { selection.contains($0.key) || $0.value.changed || savingBodies.contains($0.key) }
            Task { await loadDetail() }
        }
    }
    private(set) var detail: FavoriteDetail?

    // MARK: Editing a text

    /// A text being edited. It stays until Save or Cancel, also while another favorite is
    /// selected, and is gone when the app quits.
    struct BodyDraft: Equatable {
        var text: String
        /// The favorite as it was shown when the edit began, or its text after the last Save.
        fileprivate(set) var start: FavoriteDetail
        var original: String { start.body ?? "" }
        var changed: Bool { text != original }
    }

    /// Where the cursor was, for the editor that takes over when the text is expanded or collapsed.
    /// Not observed: it moves before the typed text arrives, and a redraw in between put the old
    /// text back and the cursor at the end.
    @ObservationIgnored private(set) var bodyCursors: [String: NSRange] = [:]

    /// favoriteId → its unsaved text. An entry means the editor is open for it.
    private(set) var bodyDrafts: [String: BodyDraft] = [:] {
        didSet {
            guard oldValue.keys != bodyDrafts.keys else { return }
            for id in Set(oldValue.keys).symmetricDifference(bodyDrafts.keys) { bodyOpenings[id, default: 0] += 1 }
            editorChanges += 1
        }
    }

    /// Goes up when the editor of a text opens and when it closes. Edit text right after Cancel or Save
    /// is a new editor, while the closed one can still be in the window: its number is over.
    @ObservationIgnored private(set) var bodyOpenings: [String: Int] = [:]

    /// Its text is being edited. For the views, see `editorChanges`.
    func isEditingBody(_ id: String) -> Bool {
        _ = editorChanges
        return bodyDrafts[id] != nil
    }

    @ObservationIgnored private(set) var savingBodies: Set<String> = []

    /// The selected text fills the whole window. Selecting anything else ends it.
    private(set) var textExpanded = false { didSet { editorChanges += 1 } }

    /// Goes up when an editor was opened or closed and after Expand and Collapse. SwiftUI can draw in
    /// the middle of an assignment, still with the old value, and then never hears of the new one: the
    /// text stayed collapsed or the panel empty. This changes when the new value is in place, so a view
    /// that reads it draws again. That is why views ask `isEditingBody`, `expandedDetail` and `editorPlace`.
    private(set) var editorChanges = 0

    /// Goes up with every Expand. The view of an earlier Expand stays in the window for a moment and
    /// still follows this model; by its number it knows that it is over.
    private(set) var expandedCount = 0

    /// Where the user types: 0 in the panel, else the number of the Expand.
    var editorPlace: Int { expandedDetail == nil ? 0 : expandedCount }

    /// The user types into this editor, not into one on its way out of the window. Does not read the
    /// text: the editor would be drawn again with every letter.
    func isCurrentEditor(id: String, place: Int, opening: Int) -> Bool {
        bodyOpenings[id] == opening && editorPlace == place && selection == [id]
    }

    /// The favorite whose text fills the window, if one does.
    var expandedDetail: FavoriteDetail? {
        _ = editorChanges
        guard textExpanded, let d = detail, d.summary.kind.hasTextPreview, selection == [d.id] else { return nil }
        return d
    }

    func setTextExpanded(_ on: Bool) {
        guard on != textExpanded else { return }
        ActivityLog.ui(on ? "Tapped Expand" : "Tapped Collapse")
        if on { expandedCount += 1 }
        textExpanded = on
        editorWantsKeyboard = true
    }

    /// Set by Edit text, Expand and Collapse, taken by the editor that opens. An editor that comes
    /// back with its unsaved text leaves the keyboard where it is, in the list or the search field.
    @ObservationIgnored private var editorWantsKeyboard = false

    func takeEditorWantsKeyboard(id: String, place: Int, opening: Int) -> Bool {
        guard isCurrentEditor(id: id, place: place, opening: opening) else { return false }
        defer { editorWantsKeyboard = false }
        return editorWantsKeyboard
    }

    func beginEditingBody(_ d: FavoriteDetail) {
        guard bodyDrafts[d.id] == nil else { return }
        bodyDrafts[d.id] = BodyDraft(text: d.body ?? "", start: d)
        bodyCursors[d.id] = NSRange(location: 0, length: 0)
        editorWantsKeyboard = true
    }

    func setBodyDraft(id: String, text: String) { bodyDrafts[id]?.text = text }

    func setBodyCursor(id: String, _ range: NSRange) { bodyCursors[id] = range }

    func cancelEditingBody(id: String) { bodyDrafts[id] = nil }

    /// Saves the open text. It stays open when it could not be saved, so nothing typed is lost.
    func saveBodyDraft(id: String) async {
        // A second Save while one is running does nothing: what was typed since stays open.
        guard let draft = bodyDrafts[id], savingBodies.insert(id).inserted else { return }
        defer { savingBodies.remove(id) }
        // Nothing typed, nothing written: it could only replace what another device changed meanwhile.
        guard draft.changed else { bodyDrafts[id] = nil; return }
        guard await updateBody(id: id, body: draft.text, from: draft.start) else { return }
        // The saved text is read back first; otherwise the old one shows for a moment.
        if selection == [id] { await loadDetail() }
        // Typed on while it was being saved: that part is not saved yet.
        if bodyDrafts[id]?.text == draft.text { bodyDrafts[id] = nil } else {
            // Not from the detail: a version kept by this Save counts as not seen yet.
            bodyDrafts[id]?.start.body = draft.text
            bodyDrafts[id]?.start.conflict = nil
        }
    }

    // MARK: Sheets and dialogs

    var showNewFavorite = false { didSet { if showNewFavorite && !oldValue { ActivityLog.screen("New favorite sheet") } } }
    var pendingDelete: [String]?
    var pendingPurge: [String]?
    var collectionEditor: CollectionEditor?
    var collectionToDelete: CollectionInfo?

    struct CollectionEditor: Identifiable {
        let id = UUID()
        var collectionId: String?
        var name: String
    }

    @ObservationIgnored private var reloadTask: Task<Void, Never>?
    /// Local file URLs for drag-out, filled as rows appear.
    @ObservationIgnored private(set) var fileURLs: [String: URL] = [:]
    @ObservationIgnored private var filePrefetch: Set<String> = []

    init(core: any LocalPocketCore, toasts: ToastCenter, status: SyncStatusModel) {
        self.core = core
        self.toasts = toasts
        self.status = status
    }

    // MARK: Queries

    var title: String {
        switch sidebar {
        case .unsorted: return String(localized: "Unsorted")
        case .collection(let id): return collections.first { $0.id == id }?.name ?? String(localized: "Collection")
        default: return String(localized: "All favorites")
        }
    }

    /// Collection to preselect when creating from this screen.
    var currentCollectionId: String? {
        if case .collection(let id) = sidebar { return id }
        return nil
    }

    func collectionName(_ id: String?) -> String {
        guard let id else { return String(localized: "Unsorted") }
        return collections.first { $0.id == id }?.name ?? String(localized: "Unsorted")
    }

    func query(offset: Int, limit: Int) -> FavoriteQuery {
        FavoriteQuery(text: search, collectionId: currentCollectionId, kind: kindFilter, offset: offset, limit: limit,
                      unsortedOnly: sidebar == .unsorted)
    }

    /// Count shown next to a collection in the sidebar.
    func count(of c: CollectionInfo) -> Int { collectionCounts[c.id] ?? c.count }

    /// Reloads the first page (or as many rows as are loaded, to keep the scroll position).
    func reload(keepLoaded: Bool = false) async {
        guard sidebar.showsFavorites else { await refreshCounts(); return }
        let limit = keepLoaded ? max(Self.pageSize, items.count) : Self.pageSize
        let requested = query(offset: 0, limit: limit)
        let requestedSidebar = sidebar
        do {
            let page = try await core.favorites(requested)
            // Drop the result only if the user changed what is shown meanwhile.
            guard requestedSidebar == sidebar, requested.text == search, requested.kind == kindFilter else { return }
            items = page
            hasMore = page.count == limit
            let ids = Set(items.map(\.id))
            let kept = selection.intersection(ids)
            if kept != selection { selection = kept }
            if selection.isEmpty, let first = items.first { selection = [first.id] }
            await loadDetail()
        } catch {
            toasts.show(error: error)
        }
        await refreshCounts()
    }

    /// Appends the next page when the last row appears.
    func loadMore() async {
        guard hasMore, sidebar.showsFavorites else { return }
        let requested = query(offset: items.count, limit: Self.pageSize)
        do {
            let page = try await core.favorites(requested)
            guard requested == query(offset: requested.offset, limit: requested.limit) else { return }
            let known = Set(items.map(\.id))
            items.append(contentsOf: page.filter { !known.contains($0.id) })
            hasMore = page.count == Self.pageSize
        } catch {
            toasts.show(error: error)
        }
    }

    private func scheduleReload() {
        reloadTask?.cancel()
        reloadTask = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(120))
            guard !Task.isCancelled else { return }
            await self?.reload()
        }
    }

    /// Coalesces bursts of `.libraryChanged` events into one re-query.
    func libraryChanged() {
        reloadTask?.cancel()
        reloadTask = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(40))
            guard !Task.isCancelled else { return }
            await self?.reload(keepLoaded: true)
        }
    }

    func refreshCounts() async {
        if let c = try? await core.collections() { collections = c }
        if let t = try? await core.trash() { trash = t }
        // Counted by the core (contract v1.1), no rows listed.
        if let c = try? await core.counts() {
            allCount = c.all
            unsortedCount = c.unsorted
            collectionCounts = c.byCollection
            historyCount = c.history
        }
    }

    func loadDetail() async {
        guard selection.count == 1, let id = selection.first else { detail = nil; return }
        do {
            let d = try await core.favorite(id: id)
            guard selection == [id] else { return }
            detail = d
            if let url = d.fileURL { fileURLs[id] = url }
        } catch {
            if selection == [id] { detail = nil }
        }
    }

    // MARK: Events

    /// Highlights a favorite that arrived from another device.
    func markArrived(_ id: String) {
        freshIds.insert(id)
        Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(1600))
            self?.freshIds.remove(id)
        }
    }

    func transferProgress(favoriteId: String?, done: Int64, total: Int64) {
        guard let favoriteId, total > 0 else { return }
        pausedTransfers.removeValue(forKey: favoriteId)
        transfers[favoriteId] = min(1, Double(done) / Double(total))
    }

    /// Favorites whose download stopped and will resume later (the partial file is kept).
    private(set) var pausedTransfers: [String: TransferPauseReason] = [:]

    /// A download paused (peer went away, sync paused, or no space): the spinner stops, the detail
    /// explains why, and progress resumes on the next `transferProgress`.
    func transferPaused(favoriteId: String?, reason: TransferPauseReason) {
        guard let favoriteId else { return }
        transfers.removeValue(forKey: favoriteId)
        pausedTransfers[favoriteId] = reason
    }

    func transferFinished(favoriteId: String?, ok: Bool) {
        guard let favoriteId else { return }
        transfers.removeValue(forKey: favoriteId)
        pausedTransfers.removeValue(forKey: favoriteId)
        if !ok { toasts.show(String(localized: "A file didn't pass its check. It will be downloaded again."), style: .warning) }
    }

    // MARK: Drag-out

    /// Looks up the local file of a file favorite ahead of a drag (drags need it synchronously).
    func prefetchFile(_ item: FavoriteSummary) {
        guard !item.kind.isTextual, item.localState == .local, fileURLs[item.id] == nil, !filePrefetch.contains(item.id) else { return }
        filePrefetch.insert(item.id)
        Task {
            if let url = try? await core.fileURL(favoriteId: item.id) { fileURLs[item.id] = url }
            filePrefetch.remove(item.id)
        }
    }

    func dragProvider(for item: FavoriteSummary) -> NSItemProvider {
        if item.kind.isTextual {
            let text = (detail?.id == item.id ? detail?.body : nil) ?? item.subtitle
            return DragOut.provider(kind: item.kind, text: text, fileURL: nil, filename: nil) ?? NSItemProvider()
        }
        let filename = detail?.id == item.id ? detail?.filename : nil
        return DragOut.provider(kind: item.kind, text: nil, fileURL: fileURLs[item.id], filename: filename ?? item.title) ?? NSItemProvider()
    }

    // MARK: Actions on favorites

    /// Copies favorites to the pasteboard (text, link or file). Returns false if nothing was copied.
    /// Several favorites go by `ClipCopyPlan` in list order (texts one per line, or the files
    /// that are here as one file list; ⌘C and Edit › Copy come here too).
    @discardableResult
    func copy(ids: [String]) async -> Bool {
        // List order (the selection is a set); ids not in the list (the detail) keep theirs.
        let listed = items.map(\.id).filter { ids.contains($0) }
        let ordered = listed + ids.filter { !listed.contains($0) }
        var details: [FavoriteDetail] = []
        for id in ordered { if let d = try? await core.favorite(id: id) { details.append(d) } }
        if details.count > 1 { return copySeveral(details) }
        var contents: [PasteboardWriter.Content] = []
        var title = ""
        for d in details {
            if let c = PasteboardWriter.content(for: d) { contents.append(c); title = d.summary.title }
        }
        guard PasteboardWriter.write(contents, to: pasteboard) else {
            toasts.show(String(localized: "This file isn't on this Mac yet."), style: .warning)
            return false
        }
        if contents.count == 1 {
            toasts.show(String(localized: "Copied “\(Fmt.short(title, 26))”. Paste it anywhere."), style: .success)
        } else {
            toasts.show(String(localized: "Copied \(contents.count) items."), style: .success)
        }
        return true
    }

    /// Several favorites (`ClipCopyPlan`); the toast is `ClipCopyText`'s.
    private func copySeveral(_ details: [FavoriteDetail]) -> Bool {
        func fileHere(_ d: FavoriteDetail) -> URL? {
            guard let url = d.fileURL, FileManager.default.fileExists(atPath: url.path) else { return nil }
            return url
        }
        let plan = ClipCopyPlan.make(details.map { d in
            ClipCopyPlan.Item(id: d.id, kind: d.summary.kind, text: d.body ?? d.summary.title,
                              here: d.summary.kind.isTextual || fileHere(d) != nil)
        })
        var copied = 0
        if let text = plan.text {
            if PasteboardWriter.write([plan.link ? .link(text) : .text(text)], to: pasteboard) { copied = plan.textIds.count }
        } else {
            let contents: [PasteboardWriter.Content] = plan.fileIds.compactMap { id in
                guard let d = details.first(where: { $0.id == id }), let url = fileHere(d) else { return nil }
                return .file(url, kind: d.summary.kind)
            }
            if PasteboardWriter.write(contents, to: pasteboard, imageData: plan.imageData) { copied = contents.count }
        }
        let t = ClipCopyText.toast(plan, copied: copied)
        toasts.show(t.text, style: t.success ? .success : .warning)
        return copied > 0
    }

    /// Opens a favorite's file in its app (Preview, QuickTime Player…).
    func open(id: String) async {
        guard let url = try? await core.fileURL(favoriteId: id), FileManager.default.fileExists(atPath: url.path) else {
            toasts.show(String(localized: "This file isn't on this Mac yet."), style: .warning)
            return
        }
        openFile(url)
    }

    /// Double-click and Return in the list: one picture, video or other file opens in its app;
    /// text, links and several items at once are copied.
    func primaryAction(ids: [String]) async {
        if ids.count == 1, let item = items.first(where: { $0.id == ids[0] }), !item.kind.isTextual {
            await open(id: item.id)
        } else {
            _ = await copy(ids: ids)
        }
    }

    /// Where the opener goes (tests replace it).
    @ObservationIgnored var openFile: (URL) -> Void = { NSWorkspace.shared.open($0) }

    /// Selects the favorites' files in Finder (each under its own name in FaveShare's data
    /// folder). Text, links and files not on this Mac yet are skipped.
    func showInFinder(ids: [String]) async {
        var urls: [URL] = []
        for id in ids {
            guard let item = items.first(where: { $0.id == id }) ?? (detail?.id == id ? detail?.summary : nil),
                  !item.kind.isTextual else { continue }
            if let url = try? await core.fileURL(favoriteId: id), FileManager.default.fileExists(atPath: url.path) {
                urls.append(url)
            }
        }
        guard !urls.isEmpty else {
            toasts.show(String(localized: "This file isn't on this Mac yet."), style: .warning)
            return
        }
        revealInFinder(urls)
    }

    func share(ids: [String], from view: NSView?) async {
        var items: [Any] = []
        for id in ids {
            if let d = try? await core.favorite(id: id) { items += SharePresenter.items(for: d) }
        }
        if items.isEmpty { toasts.show(String(localized: "Nothing to share yet."), style: .warning); return }
        SharePresenter.share(items, from: view)
    }

    func togglePin(id: String) async {
        let pinned = items.first { $0.id == id }?.pinned ?? detail?.summary.pinned ?? false
        do {
            try await core.setPinned(id: id, pinned: !pinned)
            toasts.show(!pinned ? String(localized: "Pinned to the top on all devices") : String(localized: "Unpinned"))
        } catch { toasts.show(error: error) }
    }

    /// False when it could not be saved. `start`: what the title was typed over; a title another
    /// device wrote since is kept, and "Edited on both devices" shows both.
    @discardableResult
    func rename(from start: FavoriteDetail, title: String) async -> Bool {
        let t = title.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !t.isEmpty, t != start.summary.title else { return true }
        do { try await core.saveEdit(from: start, title: t, body: nil, notes: nil); return true }
        catch { toasts.show(error: error); return false }
    }

    /// True when the text was saved. `start`: what the edit began with; a text another device wrote
    /// since is kept, and "Edited on both devices" shows both.
    @discardableResult
    func updateBody(id: String, body: String, from start: FavoriteDetail? = nil) async -> Bool {
        guard !body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            toasts.show(String(localized: "Write something first."), style: .warning); return false
        }
        do {
            if let start { try await core.saveEdit(from: start, title: nil, body: body, notes: nil) }
            else { try await core.update(id: id, title: nil, body: body, notes: nil) }
            toasts.show(String(localized: "Saved"), style: .success)
            return true
        } catch { toasts.show(error: error); return false }
    }

    /// False when they could not be saved.
    @discardableResult
    func updateNotes(id: String, notes: String) async -> Bool {
        do { try await core.update(id: id, title: nil, body: nil, notes: notes); return true }
        catch { toasts.show(error: error); return false }
    }

    func setTags(id: String, tags: [String]) async {
        var seen = Set<String>()
        let clean = tags.map { $0.trimmingCharacters(in: .whitespacesAndNewlines).trimmingCharacters(in: CharacterSet(charactersIn: "#")) }
            .filter { !$0.isEmpty && seen.insert($0.lowercased()).inserted }
        do { try await core.setTags(id: id, tags: clean) } catch { toasts.show(error: error) }
    }

    func move(ids: [String], to collectionId: String?) async {
        guard !ids.isEmpty else { return }
        do {
            try await core.move(ids: ids, toCollection: collectionId)
            toasts.show(String(localized: "Moved to “\(collectionName(collectionId))”"))
        } catch { toasts.show(error: error) }
    }

    /// Asks for confirmation first (the delete reaches every group device).
    func requestDelete(ids: [String]) {
        guard !ids.isEmpty else { return }
        pendingDelete = ids
    }

    var pendingDeleteTitle: String {
        guard let ids = pendingDelete else { return "" }
        if ids.count == 1, let t = (items.first { $0.id == ids[0] }?.title ?? detail?.summary.title) {
            return String(localized: "Delete “\(Fmt.short(t, 30))”?")
        }
        return String(localized: "Delete \(ids.count) favorites?")
    }

    /// Moves to Recently deleted everywhere; the toast offers Undo.
    // `shown`: what the sheet/alert showed. Its button runs this in a Task, and closing the
    // sheet/alert clears the model's copy first, so the button passes it in.
    func confirmDelete(_ shown: [String]? = nil) async {
        guard let ids = shown ?? pendingDelete else { return }
        pendingDelete = nil
        do {
            try await core.delete(ids: ids)
            selection.subtract(ids)
            toasts.show(status.deletedToast, undo: { [weak self] in
                guard let self else { return }
                do {
                    try await self.core.restore(ids: ids)
                    self.selection = Set(ids.prefix(1))
                } catch { self.toasts.show(error: error) }
            })
        } catch { toasts.show(error: error) }
    }

    func restore(ids: [String]) async {
        do {
            try await core.restore(ids: ids)
            toasts.show(status.restoredToast, style: .success)
        } catch { toasts.show(error: error) }
    }

    func requestPurge(ids: [String]) { if !ids.isEmpty { pendingPurge = ids } }

    // `shown`: what the sheet/alert showed. Its button runs this in a Task, and closing the
    // sheet/alert clears the model's copy first, so the button passes it in.
    func confirmPurge(_ shown: [String]? = nil) async {
        guard let ids = shown ?? pendingPurge else { return }
        pendingPurge = nil
        do {
            try await core.purge(ids: ids)
            toasts.show(ids.count == 1 ? String(localized: "Deleted permanently") : String(localized: "Deleted \(ids.count) items permanently"))
        } catch { toasts.show(error: error) }
    }

    func resolveConflict(id: String, choice: ConflictChoice) async {
        let conflict = detail?.conflict
        do {
            try await core.resolveConflict(favoriteId: id, choice: choice)
            // Saving a text that is still open does not bring back what was decided here. After Keep
            // both this favorite still holds one of the two: that one must not be replaced.
            if choice != .keepBoth, let conflict, conflict.field == "body" { bodyDrafts[id]?.start.conflict = conflict }
            switch choice {
            case .a: toasts.show(String(localized: "Kept the \(conflict?.a.deviceName ?? "") version on all devices"), style: .success)
            case .b: toasts.show(String(localized: "Kept the \(conflict?.b.deviceName ?? "") version on all devices"), style: .success)
            case .keepBoth: toasts.show(String(localized: "Kept both versions"), style: .success)
            }
        } catch { toasts.show(error: error) }
    }

    // MARK: Creating

    /// New text or link favorite. Returns the new id.
    @discardableResult
    func createText(title: String, body: String, collectionId: String?) async -> String? {
        guard requirePaid() else { return nil }
        let trimmed = body.trimmingCharacters(in: .whitespacesAndNewlines)
        let kind: FavoriteKind = ClipboardReader.isLink(trimmed) ? .link : (ClipboardReader.looksLikeCode(body) ? .code : .text)
        do {
            let id = try await core.createText(title: title.isEmpty ? nil : title, body: body, kind: kind, collectionId: collectionId)
            if !sidebar.showsFavorites || (currentCollectionId != nil && currentCollectionId != collectionId) || sidebar == .unsorted && collectionId != nil {
                sidebar = .all
            }
            search = ""
            kindFilter = .all
            await reload()
            selection = [id]
            toasts.show(status.savedMessage, style: .success)
            return id
        } catch {
            toasts.show(error: error)
            return nil
        }
    }

    /// Imports files (drop or picker). Shows "Already saved in X" without blocking the save (PRD §4.5).
    func importFiles(_ urls: [URL], collectionId: String? = nil) async {
        guard requirePaid() else { return }
        let files = urls.filter { !DragOut.isOurs($0) }
        if files.isEmpty, !urls.isEmpty { toasts.show(String(localized: "That's already in your favorites.")); return }
        var saved: [SaveResult] = []
        var lastName = ""
        for url in files {
            let scoped = url.startAccessingSecurityScopedResource()
            defer { if scoped { url.stopAccessingSecurityScopedResource() } }
            var isDir: ObjCBool = false
            if FileManager.default.fileExists(atPath: url.path, isDirectory: &isDir), isDir.boolValue {
                toasts.show(String(localized: "Folders can't be saved yet. Drop the files inside it."), style: .warning)
                continue
            }
            do {
                saved.append(try await core.importFile(at: url, title: nil, collectionId: collectionId ?? currentCollectionId))
                lastName = url.lastPathComponent
            } catch { toasts.show(error: error) }
        }
        guard let last = saved.last else { return }
        await reload()
        selection = [last.favoriteId]
        if saved.count == 1, let dup = last.alreadyIn {
            toasts.show(String(localized: "Saved “\(Fmt.short(lastName, 24))”. Already saved in “\(dup)”."), style: .info)
        } else if saved.count == 1 {
            toasts.show(status.savedMessage, style: .success)
        } else {
            toasts.show(String(localized: "Saved \(saved.count) files"), style: .success)
        }
    }

    /// Opens the file picker and imports the chosen files.
    func importWithPicker(message: String? = nil) async {
        guard requirePaid() else { return }
        let panel = NSOpenPanel()
        panel.allowsMultipleSelection = true
        panel.canChooseDirectories = false
        panel.canChooseFiles = true
        panel.prompt = String(localized: "Save to Favorites")
        if let message { panel.message = message }
        guard panel.runModal() == .OK else { return }
        await importFiles(panel.urls)
    }

    /// Saves whatever is on the clipboard now as a favorite (a user action, so no privacy prompt).
    func saveClipboard() async {
        guard requirePaid() else { return }
        guard let captured = ClipboardReader.read(pasteboard) else {
            toasts.show(String(localized: "The clipboard is empty."), style: .warning); return
        }
        switch captured {
        case .text(let s), .code(let s), .link(let s):
            await createText(title: "", body: s, collectionId: currentCollectionId)
        case .files(let urls):
            await importFiles(urls)
        case .image(let data, let mime):
            let ext = mime == "image/jpeg" ? "jpg" : (mime == "image/tiff" ? "tiff" : "png")
            let name = String(localized: "Pasted image") + " \(Fmt.fileStamp(Date())).\(ext)"
            let url = FileManager.default.temporaryDirectory.appendingPathComponent(name)
            do {
                try data.write(to: url)
                await importFiles([url])
                try? FileManager.default.removeItem(at: url)
            } catch { toasts.show(error: error) }
        }
    }

    // MARK: Collections

    func beginCreateCollection() { collectionEditor = CollectionEditor(collectionId: nil, name: "") }

    func beginRename(_ c: CollectionInfo) { collectionEditor = CollectionEditor(collectionId: c.id, name: c.name) }

    func commitCollectionEditor() async {
        guard let e = collectionEditor else { return }
        collectionEditor = nil
        let name = e.name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty else { return }
        do {
            if let id = e.collectionId {
                try await core.renameCollection(id: id, name: name)
            } else {
                let id = try await core.createCollection(name: name, parentId: nil)
                await refreshCounts()
                sidebar = .collection(id)
                toasts.show(String(localized: "Collection “\(name)” created"), style: .success)
            }
        } catch { toasts.show(error: error) }
    }

    /// Making a Team collection "Only me" withdraws it from teammates: confirm first.
    var collectionToUnshare: CollectionInfo?

    /// Share with the whole team, or ask before making it "Only me" again.
    func toggleTeam(_ c: CollectionInfo) async {
        if c.team { collectionToUnshare = c; return }
        await setTeam(c, team: true)
    }

    func setTeam(_ c: CollectionInfo, team: Bool) async {
        collectionToUnshare = nil
        do {
            try await core.setCollectionTeam(id: c.id, team: team)
            toasts.show(team ? String(localized: "“\(c.name)” is shared with your team") : String(localized: "“\(c.name)” is Only me now"),
                        style: .success)
            await refreshCounts()
        } catch { toasts.show(error: error) }
    }

    /// Deleting asks what happens to the contents: move to Unsorted, or delete them too.
    func requestDeleteCollection(_ c: CollectionInfo) { collectionToDelete = c }

    func deleteCollection(_ c: CollectionInfo, deleteContents: Bool) async {
        collectionToDelete = nil
        do {
            try await core.deleteCollection(id: c.id, deleteContents: deleteContents)
            if sidebar == .collection(c.id) { sidebar = .all }
            if c.count == 0 {
                toasts.show(String(localized: "Collection deleted"))
            } else if deleteContents {
                toasts.show(String(localized: "Collection deleted. Its favorites are in Recently deleted."))
            } else {
                toasts.show(String(localized: "Collection deleted. Its favorites moved to Unsorted."))
            }
            await refreshCounts()
        } catch { toasts.show(error: error) }
    }
}
