import AppKit
import Observation
import LocalPocketKit

/// Clipboard History on this Mac (never synced).
@MainActor
@Observable
final class HistoryModel {
    @ObservationIgnored let core: any LocalPocketCore
    @ObservationIgnored let toasts: ToastCenter
    @ObservationIgnored let status: SyncStatusModel
    /// Imports a file the user picks (App Store build: starring a name-only file).
    @ObservationIgnored var importFiles: (([URL]) async -> Void)?
    @ObservationIgnored var fullFileAccess = BuildFlavor.fullFileAccess

    private(set) var clips: [HistoryClip] = []
    var search = "" { didSet { if oldValue != search { Task { await refresh() } } } }
    var kindFilter: KindFilter = .all
    var selection: Set<String> = []
    private(set) var freshIds: Set<String> = []
    /// Ids whose star just turned on (drives the burst animation).
    private(set) var justStarred: Set<String> = []
    var confirmClear = false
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
        selection.formIntersection(ids)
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
        do { try await core.recordClip(clip) } catch { /* never log clipboard content */ }
    }

    /// Whether starring needs the user to pick the file (App Store build keeps only the name, TC44).
    /// TODO(mac-app): use `HistoryClip.nameOnly` once the contract has it.
    func needsFilePick(_ clip: HistoryClip) -> Bool {
        guard !fullFileAccess else { return false }
        switch clip.kind {
        case .file, .video: return true
        case .image: return clip.text.contains(".") && clip.storedAs.localizedCaseInsensitiveContains("name")
        default: return false
        }
    }

    /// Star = save as a favorite (runs the commit flow in the core).
    func star(_ clip: HistoryClip) async {
        if clip.favorited { toasts.show(String(localized: "Already in Favorites")); return }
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

    private func pickAndSave(_ clip: HistoryClip) async {
        let panel = NSOpenPanel()
        panel.allowsMultipleSelection = false
        panel.canChooseDirectories = false
        panel.message = String(localized: "Choose “\(clip.text)” to save it. The App Store version of LocalPocket can only read files you pick or drag in.")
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
        } catch { toasts.show(error: error) }
    }

    /// Clears History; pinned clips stay.
    func clear() async {
        do {
            try await core.clearHistory()
            toasts.show(String(localized: "History cleared. Pinned items stay."))
        } catch { toasts.show(error: error) }
    }

    /// Copies a text clip again. File clips can't be re-copied until the core exposes their reference.
    func copy(_ clip: HistoryClip) {
        guard clip.kind.isTextual else {
            toasts.show(String(localized: "Star it first to copy the file."), style: .warning); return
        }
        PasteboardWriter.write([clip.kind == .link ? .link(clip.text) : .text(clip.text)])
        toasts.show(String(localized: "Copied. Paste it anywhere."), style: .success)
    }

    /// Second line of a row: "2 min ago · Safari · Reference only · 0 bytes copied".
    static func subtitle(_ clip: HistoryClip, now: Date = Date()) -> String {
        if clip.sourceMissing { return String(localized: "Original file is missing") }
        var parts = [Fmt.relative(clip.copiedAt, now: now)]
        if let app = clip.sourceApp, !app.isEmpty { parts.append(app) }
        if !clip.kind.isTextual { parts.append(clip.storedAs) }
        return parts.joined(separator: " · ")
    }
}
