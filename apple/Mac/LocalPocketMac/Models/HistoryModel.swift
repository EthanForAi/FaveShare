import AppKit
import Observation
import LocalPocketKit
import LocalPocketUI

/// Clipboard History on this Mac (never synced).
@MainActor
@Observable
final class HistoryModel {
    @ObservationIgnored let core: any LocalPocketCore
    @ObservationIgnored let toasts: ToastCenter
    /// Set by AppEnvironment: true when paid features may be used, else opens the subscription screen.
    @ObservationIgnored var requirePaid: () -> Bool = { true }
    @ObservationIgnored let status: SyncStatusModel
    /// Imports a file the user picks (App Store build: starring a name-only file).
    @ObservationIgnored var importFiles: (([URL]) async -> Void)?
    /// Where "Copy" puts a clip (unit tests use a private pasteboard).
    @ObservationIgnored var pasteboard: NSPasteboard = .general

    private(set) var clips: [HistoryClip] = []
    var search = "" { didSet { if oldValue != search { Task { await refresh() } } } }
    var kindFilter: KindFilter = .all { didSet { if oldValue != kindFilter { ensureSelection() } } }
    var selection: Set<String> = []
    private(set) var freshIds: Set<String> = []
    /// Counts loads of the list. A row still without a picture loads it again on each one, so a
    /// preview that reaches this Mac after its clip (the sender attaches it right after
    /// recording) shows up without waiting for the download.
    private(set) var generation = 0
    /// Ids whose star just turned on (drives the burst animation).
    private(set) var justStarred: Set<String> = []
    var confirmClear = false
    /// A Team favorite whose star was turned off: confirm before it leaves everyone's devices.
    var pendingUnfavorite: HistoryClip?
    @ObservationIgnored private var knownIds: Set<String>?

    init(core: any LocalPocketCore, toasts: ToastCenter, status: SyncStatusModel) {
        self.core = core
        self.toasts = toasts
        self.status = status
    }

    var visibleClips: [HistoryClip] {
        let filtered = clips.filter { kindFilter.matches($0.kind) }
        // Pinned clips first; otherwise newest first (as returned by the core).
        return filtered.filter(\.pinned) + filtered.filter { !$0.pinned }
    }

    func refresh() async {
        guard let list = try? await core.history(search: search) else { return }
        let ids = Set(list.map(\.id))
        if let known = knownIds, search.isEmpty {
            for id in ids.subtracting(known) { markFresh(id) }
        }
        if search.isEmpty { knownIds = ids }
        clips = list
        generation &+= 1
        ensureSelection()
    }

    /// Keeps the selection on rows that are shown, and selects the first one when nothing is
    /// selected, so the side panel shows a clip instead of a "select something" placeholder
    /// (Favorites does the same).
    private func ensureSelection() {
        let visible = visibleClips
        let kept = selection.intersection(visible.map(\.id))
        if !kept.isEmpty {
            if kept != selection { selection = kept }
        } else if let first = visible.first {
            selection = [first.id]
        } else if !selection.isEmpty {
            selection = []
        }
    }

    private func markFresh(_ id: String) {
        freshIds.insert(id)
        Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(1400))
            self?.freshIds.remove(id)
        }
    }

    /// Records a clip from the monitor.
    func record(_ clip: NewClip) async {
        do {
            // Images and files get a small preview for History on my other devices.
            if let id = try await core.recordClip(clip) { await ClipThumbnails.attach(clipId: id, core: core) }
        } catch { /* never log clipboard content */ }
    }

    /// Whether starring needs the user to pick the file: the clip kept only the file name (App
    /// Store build, TC44: no bookmark could be made when it was copied). Every other file clip
    /// carries a bookmark the core resolves, in both builds.
    func needsFilePick(_ clip: HistoryClip) -> Bool {
        clip.nameOnly
    }

    /// Star = save as a favorite (runs the commit flow in the core); on a favorite it turns the
    /// star off (Team favorites ask first; not paywalled, like Delete in Favorites).
    func star(_ clip: HistoryClip) async {
        if clip.favorited {
            if clip.favoriteTeam { pendingUnfavorite = clip } else { await unfavorite(clip) }
            return
        }
        guard requirePaid() else { return }
        if clip.sourceMissing {
            toasts.show(CoreError.sourceMissing.errorDescription ?? "", style: .error)
            return
        }
        if needsFilePick(clip) {
            await pickAndSave(clip)
            return
        }
        do {
            let result = try await core.favoriteFromHistory(clipId: clip.id)
            justStarred.insert(clip.id)
            Task { [weak self] in try? await Task.sleep(for: .milliseconds(700)); self?.justStarred.remove(clip.id) }
            if let dup = result.alreadyIn {
                toasts.show(String(localized: "Saved. Already saved in “\(dup)”."), style: .success)
            } else {
                toasts.show(status.savedMessage, style: .success)
            }
        } catch {
            toasts.show(error: error)
        }
    }

    /// The star turned off: the favorite goes to Recently Deleted; the toast offers Undo.
    func unfavorite(_ clip: HistoryClip) async {
        pendingUnfavorite = nil
        do {
            guard let favId = try await core.unfavoriteClip(id: clip.id) else { await refresh(); return }
            await refresh()
            toasts.show(SaveClipsText.removed, undo: { [weak self] in
                guard let self else { return }
                do {
                    try await self.core.restore(ids: [favId])
                    await self.refresh()
                } catch { self.toasts.show(error: error) }
            })
        } catch { toasts.show(error: error) }
    }

    /// "Save to collection" applies to clips that are here (not an image or file still on another device).
    static func canSaveToCollection(_ clip: HistoryClip) -> Bool {
        clip.receivedFile?.downloaded != false
    }

    /// "Save to collection" for one clip or a selection (`collection` nil = Unsorted). Paywalled
    /// like the star. Ids are sent in list order.
    func saveClips(ids: Set<String>, to collection: CollectionInfo?) async {
        guard !ids.isEmpty, requirePaid() else { return }
        let ordered = clips.map(\.id).filter { ids.contains($0) }
        let from = clips.first { ids.contains($0.id) && $0.receivedFile?.downloaded == false }?.fromDevice
        do {
            let r = try await core.saveClips(ids: ordered.isEmpty ? Array(ids) : ordered, toCollection: collection?.id)
            let t = SaveClipsText.toast(r, collection: collection?.name, fromDevice: from)
            toasts.show(t.text, style: t.allSaved ? .success : .warning)
            await refresh()
        } catch { toasts.show(error: error) }
    }

    private func pickAndSave(_ clip: HistoryClip) async {
        let panel = NSOpenPanel()
        panel.allowsMultipleSelection = false
        panel.canChooseDirectories = false
        panel.message = String(localized: "Choose “\(clip.text)” to save it. The App Store version of FaveShare can only read files you pick or drag in.")
        panel.prompt = String(localized: "Save to Favorites")
        guard panel.runModal() == .OK else { return }
        await importFiles?(panel.urls)
    }

    func togglePin(_ clip: HistoryClip) async {
        do {
            try await core.setClipPinned(id: clip.id, pinned: !clip.pinned)
            toasts.show(clip.pinned ? String(localized: "Unpinned") : String(localized: "Pinned. It stays until you remove it."))
        } catch { toasts.show(error: error) }
    }

    func remove(ids: [String]) async {
        guard !ids.isEmpty else { return }
        do {
            try await core.removeClips(ids: ids)
            selection.subtract(ids)
            await refresh()
        } catch { toasts.show(error: error) }
    }

    /// Clears History; pinned clips stay.
    func clear() async {
        do {
            try await core.clearHistory()
            toasts.show(String(localized: "History cleared. Pinned items stay."))
        } catch { toasts.show(error: error) }
    }

    /// "Copy link" on the Get FaveShare step.
    func copyAppLink() {
        ActivityLog.ui("Tapped Copy link")
        PasteboardWriter.write([.link(GetApp.url.absoluteString)], to: pasteboard)
        toasts.show(String(localized: "Copied. Paste it anywhere."), style: .success)
    }

    /// Copies a clip again: text and links directly, files and images through the core's
    /// `clipContent` (original via its bookmark, or the cached copy).
    func copy(_ clip: HistoryClip) async {
        if let r = clip.receivedFile, !r.downloaded {
            toasts.show(String(localized: "Download it first: it's still on \(clip.fromDevice ?? String(localized: "your other device"))."), style: .warning)
            return
        }
        if clip.kind.isTextual {
            PasteboardWriter.write([clip.kind == .link ? .link(clip.text) : .text(clip.text)], to: pasteboard)
            toasts.show(String(localized: "Copied. Paste it anywhere."), style: .success)
            return
        }
        if clip.nameOnly {
            toasts.show(String(localized: "Only the file name was kept. Copy the file in Finder again."), style: .warning)
            return
        }
        if clip.fromDevice != nil, clip.receivedFile?.downloaded ?? true {
            // From another device (sent here or downloaded): its own batch under its real name,
            // kept while it is on the clipboard (docs/batch-clipboard.md).
            do {
                guard let f = try await core.filesForClipboard(ids: [clip.id]).first else {
                    toasts.show(String(localized: "The original is gone, so it can't be copied again."), style: .warning)
                    await refresh()
                    return
                }
                PasteboardWriter.write([.file(f.url, kind: clip.kind)], to: pasteboard, batch: true)
                await core.clipboardWritten(change: pasteboard.changeCount)
                toasts.show(String(localized: "Copied “\(Fmt.short(f.url.lastPathComponent, 26))”. Paste it anywhere."), style: .success)
            } catch {
                toasts.show(error: error)
            }
            return
        }
        do {
            switch try await core.clipContent(id: clip.id) {
            case .text(let t):
                PasteboardWriter.write([clip.kind == .link ? .link(t) : .text(t)], to: pasteboard)
                toasts.show(String(localized: "Copied. Paste it anywhere."), style: .success)
            case .file(let url):
                PasteboardWriter.write([.file(url, kind: clip.kind)], to: pasteboard)
                toasts.show(String(localized: "Copied “\(Fmt.short(url.lastPathComponent, 26))”. Paste it anywhere."), style: .success)
            case .unavailable:
                toasts.show(String(localized: "The original is gone, so it can't be copied again."), style: .warning)
                await refresh()
            }
        } catch {
            toasts.show(error: error)
        }
    }

    /// ⌘C, Edit › Copy and Copy on the selection. One clip: `copy(_:)`. Several, in list order,
    /// by `ClipCopyPlan`: texts joined one per line, or the files that are here as one file list
    /// (files from my other devices through the core's clipboard batch, under their real names);
    /// the toast is `ClipCopyText`'s. Marked as FaveShare's own write, so History doesn't record it.
    func copy(ids: Set<String>) async {
        let selected = visibleClips.filter { ids.contains($0.id) }
        guard selected.count > 1 else {
            if let c = selected.first { await copy(c) }
            return
        }
        let plan = ClipCopyPlan.make(selected.map(ClipCopyPlan.item))
        var copied = 0
        if let text = plan.text {
            if PasteboardWriter.write([plan.link ? .link(text) : .text(text)], to: pasteboard) { copied = plan.textIds.count }
        } else if !plan.fileIds.isEmpty {
            let byId = Dictionary(selected.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
            let received = plan.fileIds.filter { byId[$0]?.fromDevice != nil }
            var batch: [String: URL] = [:]
            if !received.isEmpty {
                do {
                    for f in try await core.filesForClipboard(ids: received) { batch[f.clipId] = f.url }
                } catch { toasts.show(error: error); return }
            }
            var contents: [PasteboardWriter.Content] = []
            for id in plan.fileIds {
                guard let c = byId[id] else { continue }
                if c.fromDevice != nil {
                    if let url = batch[id] { contents.append(.file(url, kind: c.kind)) }
                } else if case .file(let url)? = try? await core.clipContent(id: id), FileManager.default.fileExists(atPath: url.path) {
                    contents.append(.file(url, kind: c.kind))
                }
            }
            if PasteboardWriter.write(contents, to: pasteboard, imageData: plan.imageData, batch: !batch.isEmpty) {
                if !batch.isEmpty { await core.clipboardWritten(change: pasteboard.changeCount) }
                copied = contents.count
            }
        }
        ActivityLog.info("clip", "Copied \(copied) of \(plan.total) History items (\(plan.fileIds.isEmpty ? "text" : "files"))")
        let t = ClipCopyText.toast(plan, copied: copied)
        toasts.show(t.text, style: t.success ? .success : .warning)
        if copied < plan.textIds.count + plan.fileIds.count { await refresh() }
    }

    /// Items another of my devices sent here ("Send to …", docs/protocol-send.md §8): refresh,
    /// put them on the clipboard when `toClipboard` (the same marked write as Copy, so the
    /// clipboard monitor doesn't record them again), and say so. Returns whether it copied.
    @discardableResult
    func sentItemsArrived(clipIds: [String], fromName: String, toClipboard: Bool) async -> Bool {
        await refresh()
        let all = (try? await core.history(search: "")) ?? clips
        let arrived = SentClipboardPlan.clips(clipIds, in: all)
        var kinds = arrived.isEmpty ? [FavoriteKind](repeating: .file, count: max(clipIds.count, 1)) : arrived.map(\.kind)
        var copied = false
        if toClipboard {
            var batch: [HistoryClip]?
            switch SentClipboardPlan.make(arrived) {
            case .text(let t, let link):
                copied = PasteboardWriter.write([link ? .link(t) : .text(t)], to: pasteboard, user: false)
            case .picture(let id):
                // One picture: its image data and its file (files only when it joined earlier ones).
                batch = await writeBatch([id], in: all, imageData: true, sent: true)
            case .files(let ids):
                // Several items: all the files in one batch, files only (docs/batch-clipboard.md).
                batch = await writeBatch(ids, in: all, imageData: false, sent: true)
            case .nothing: break
            }
            if let batch {
                copied = true
                // Joined items sent a moment ago: the toast counts everything on the clipboard now.
                if batch.count > arrived.filter({ !$0.kind.isTextual }).count { kinds = batch.map(\.kind) }
            }
        }
        toasts.show(SendText.arrivalToast(kinds: kinds, from: fromName, copied: copied), style: .success)
        return copied
    }

    /// Text, a link or code just copied on one of my phones (the core decides: the newest copy,
    /// recent, never over a copy made here after it, `lp_store::phone_clip`): put it on the
    /// clipboard as FaveShare's own write, so History doesn't record it again and it never goes
    /// back to the phone, and say so. `localChangeMs`: the monitor's last clipboard change here
    /// that FaveShare did not write. Returns whether it wrote.
    @discardableResult
    func applyPhoneClip(localChangeMs: Int64) async -> Bool {
        guard let c = await core.takePhoneClipForClipboard(localChangeMs: localChangeMs), c.kind.isTextual else { return false }
        // Already there (the same text pasted over by another route): leave it as it is.
        if pasteboard.string(forType: .string) == c.text {
            ActivityLog.info("clip", "Clip from my phone already on the clipboard (\(c.kind.rawValue), \(ActivityLog.short(c.id)))")
            return false
        }
        guard PasteboardWriter.write([c.kind == .link ? .link(c.text) : .text(c.text)], to: pasteboard, user: false) else {
            ActivityLog.info("clip", "Clip from my phone could not be put on the clipboard (\(c.kind.rawValue), \(ActivityLog.short(c.id)))")
            return false
        }
        ActivityLog.info("clip", "Put a clip from my phone on the clipboard (\(c.kind.rawValue), \(ActivityLog.short(c.id)))")
        let name = c.fromDevice ?? String(localized: "your other device")
        toasts.show(SendText.arrivalToast(kinds: [c.kind], from: name, copied: true), style: .success)
        return true
    }

    /// Puts the files of `ids` on the clipboard as one batch (the core names them and keeps them
    /// while they are there), then tells the core which clipboard change is ours. `sent`: items
    /// that were just sent here, which join the batch of a send a moment ago (the result is then
    /// the whole batch). Returns the clips now on the clipboard, nil when nothing was written.
    private func writeBatch(_ ids: [String], in clips: [HistoryClip], imageData: Bool, sent: Bool) async -> [HistoryClip]? {
        let files = (try? await (sent ? core.filesForSentClipboard(ids: ids) : core.filesForClipboard(ids: ids))) ?? []
        var written: [HistoryClip] = []
        var contents: [PasteboardWriter.Content] = []
        for f in files {
            let clip = clips.first(where: { $0.id == f.clipId })
            contents.append(.file(f.url, kind: clip?.kind ?? .file))
            if let clip { written.append(clip) }
        }
        // Image data only for a single picture: with several files, apps would take one picture.
        guard PasteboardWriter.write(contents, to: pasteboard, imageData: imageData && contents.count == 1, batch: true, user: !sent) else { return nil }
        await core.clipboardWritten(change: pasteboard.changeCount)
        ActivityLog.info("send", "Clipboard batch: \(contents.count) file(s) for \(ids.count) sent")
        return written
    }

    /// Reveals the clip's file in Finder: the original for references, or FaveShare's
    /// temporary copy for cached images.
    func showInFinder(_ clip: HistoryClip) async {
        guard let url = await fileOnThisMac(clip) else { return }
        NSWorkspace.shared.activateFileViewerSelecting([url])
    }

    /// Opens the clip's file in its app (Preview, QuickTime Player…): the original for
    /// references, or FaveShare's temporary copy.
    func open(_ clip: HistoryClip) async {
        guard let url = await fileOnThisMac(clip) else { return }
        openFile(url)
    }

    /// Double-click and Return on a row: pictures, videos and other files open in their app,
    /// text and links are copied. A file that can't be opened (name only, gone, not downloaded)
    /// goes through Copy, which says why.
    func primaryAction(_ clip: HistoryClip) async {
        if Self.canShowInFinder(clip) { await open(clip) } else { await copy(clip) }
    }

    /// Where the opener goes (tests replace it).
    @ObservationIgnored var openFile: (URL) -> Void = { NSWorkspace.shared.open($0) }

    /// The clip's file if it is on this Mac; otherwise says why and returns nil.
    private func fileOnThisMac(_ clip: HistoryClip) async -> URL? {
        if clip.nameOnly {
            toasts.show(String(localized: "Only the file name was kept. Copy the file in Finder again."), style: .warning)
            return nil
        }
        if let r = clip.receivedFile, !r.downloaded {
            toasts.show(String(localized: "Download it first: it's still on \(clip.fromDevice ?? String(localized: "your other device"))."), style: .warning)
            return nil
        }
        do {
            switch try await core.clipContent(id: clip.id) {
            case .file(let url) where FileManager.default.fileExists(atPath: url.path):
                return url
            case .text:
                return nil
            case .file, .unavailable:
                toasts.show(String(localized: "The original is gone, so it can't be shown."), style: .warning)
                await refresh()
                return nil
            }
        } catch {
            toasts.show(error: error)
            return nil
        }
    }

    /// Whether "Show in Finder" applies to a clip.
    static func canShowInFinder(_ clip: HistoryClip) -> Bool {
        !clip.kind.isTextual && !clip.nameOnly && !clip.sourceMissing && (clip.receivedFile?.downloaded ?? true)
    }

    /// Download an image or file copied on another of your devices.
    func download(_ clip: HistoryClip) async {
        do {
            try await core.downloadClip(id: clip.id)
            toasts.show(String(localized: "Downloading “\(Fmt.short(clip.text, 26))” from \(clip.fromDevice ?? String(localized: "your other device"))…"))
            await refresh()
        } catch { toasts.show(error: error) }
    }

    /// How the clip is kept, under the picture tile in the side panel. Files from my other devices
    /// say until when they can be downloaded or stay here: the core reports them as an expired
    /// temporary copy (they live in the shared file store, not the History cache).
    static func storageLine(_ clip: HistoryClip) -> String {
        // Sent here on purpose ("Send to …"): kept like any History item, no expiry.
        if clip.sent, !clip.kind.isTextual { return clip.byteSize.map { ByteCountFormatter.string(fromByteCount: $0, countStyle: .file) } ?? "" }
        guard let r = clip.receivedFile else { return clip.storedAs }
        let until = r.expiresAt.formatted(date: .omitted, time: .shortened)
        return r.downloaded ? String(localized: "Here until \(until)") : String(localized: "Download until \(until)")
    }

    /// Second line of a row: "2 min ago · Safari · Reference only · 0 bytes copied".
    static func subtitle(_ clip: HistoryClip, now: Date = Date()) -> String {
        if clip.sourceMissing { return String(localized: "Original file is missing") }
        var parts = [Fmt.relative(clip.copiedAt, now: now)]
        if let from = clip.fromDevice { parts.append(String(localized: "From \(from)")) }
        if let app = clip.sourceApp, !app.isEmpty { parts.append(app) }
        if clip.sent {
            // "Send to …": already here, no expiry line.
            if !clip.kind.isTextual, let n = clip.byteSize { parts.append(ByteCountFormatter.string(fromByteCount: n, countStyle: .file)) }
        } else if let r = clip.receivedFile {
            let until = r.expiresAt.formatted(date: .omitted, time: .shortened)
            if let n = clip.byteSize { parts.append(ByteCountFormatter.string(fromByteCount: n, countStyle: .file)) }
            parts.append(r.downloaded ? String(localized: "Here until \(until)") : String(localized: "Download until \(until)"))
        } else if !clip.kind.isTextual {
            // `storedAs` arrives localized from the core (CoreText, app catalog).
            parts.append(clip.storedAs)
        }
        return parts.joined(separator: " · ")
    }
}
