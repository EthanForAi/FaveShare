import AppKit
import Observation
import LocalPocketKit

/// Watches the general pasteboard and records new copies in History (architecture §9.2).
///
/// Polls `changeCount` every 500 ms (cheap, never prompts). Content is read only when the count changes,
/// History is on, the copy is not ours, not marked concealed/transient and not from an excluded app.
///
/// macOS 15.4+ can ask the user before an app reads the pasteboard. Until the user turns History on from
/// the in-app explanation (`grantConsent()`), the monitor does not read, so the system prompt only ever
/// appears right after the user asked for it.
@MainActor
@Observable
final class ClipboardMonitor {
    enum Access: Equatable {
        /// Waiting for the user to turn on History from the explanation card.
        case needsConsent
        /// Reading copies.
        case running
        /// History is off in Settings.
        case paused
        /// The user denied pasteboard access in System Settings.
        case blocked
        case stopped
    }

    private(set) var access: Access = .stopped {
        didSet { if access != oldValue { ActivityLog.info("clip", "Clipboard watching: \(access)") } }
    }

    @ObservationIgnored private let pasteboard: NSPasteboard
    /// The watched pasteboard's name (the cross-platform agent checks it is not the general one).
    var pasteboardName: String { pasteboard.name.rawValue }
    @ObservationIgnored private let record: @MainActor (NewClip) async -> Void
    @ObservationIgnored private var settings: () -> Settings
    @ObservationIgnored private var timer: Timer?
    @ObservationIgnored private var lastChangeCount: Int
    @ObservationIgnored private var lastAccessCheck = Date.distantPast
    /// Checking the change count is cheap; a short interval gets a copy to my phone sooner.
    @ObservationIgnored var interval: TimeInterval = 0.25
    /// Every change count the monitor notices except FaveShare's own writes of a batch, and the
    /// count at start: the core uses it to know when a batch of files left the clipboard
    /// (docs/batch-clipboard.md). Batch writes are left out so this never races the app's
    /// `clipboardWritten` for the same count; FaveShare's other writes (a text, a favorite) end
    /// the batch like any copy. Needs no read of the contents, so it also runs while History is
    /// paused or waiting for consent.
    @ObservationIgnored var onChange: ((Int) -> Void)?
    @ObservationIgnored var fullFileAccess = BuildFlavor.fullFileAccess
    /// When the monitor last noticed the clipboard change to something FaveShare did not write
    /// (Unix ms), whether or not History recorded it (a password manager, an excluded app). The
    /// start counts as such a change: what is there was copied before. 0 before `start()`. A
    /// phone's copy never replaces a change made here after it (`lp_store::phone_clip`).
    @ObservationIgnored private(set) var lastForeignChangeMs: Int64 = 0

    /// The last change made here: another app's copy (`lastForeignChangeMs`) or the user's copy
    /// through FaveShare (Copy, ⌘C; `PasteboardWriter.lastUserWriteMs`), whichever is later.
    /// What the phone → clipboard step passes to the core.
    var localChangeMs: Int64 { max(lastForeignChangeMs, PasteboardWriter.lastUserWriteMs(pasteboard)) }

    static let consentKey = "LPClipboardConsent"

    init(pasteboard: NSPasteboard = .general, settings: @escaping () -> Settings, record: @escaping @MainActor (NewClip) async -> Void) {
        self.pasteboard = pasteboard
        self.settings = settings
        self.record = record
        self.lastChangeCount = pasteboard.changeCount
    }

    // MARK: Pasteboard privacy

    /// Whether macOS may show its "paste from other apps" prompt when we read.
    static func systemMayPrompt(_ pb: NSPasteboard = .general) -> Bool {
        if #available(macOS 15.4, *) { return pb.accessBehavior != .alwaysAllow }
        return false
    }

    static func systemDenies(_ pb: NSPasteboard = .general) -> Bool {
        if #available(macOS 15.4, *) { return pb.accessBehavior == .alwaysDeny }
        return false
    }

    /// Human-readable state of the macOS setting, for Settings.
    static func systemAccessDescription(_ pb: NSPasteboard = .general) -> String {
        if #available(macOS 15.4, *) {
            switch pb.accessBehavior {
            case .alwaysAllow: return String(localized: "Allowed")
            case .alwaysDeny: return String(localized: "Blocked in System Settings")
            case .ask: return String(localized: "macOS asks each time")
            default: return String(localized: "Not asked yet")
            }
        }
        return String(localized: "Allowed")
    }

    /// Debug self-test: behave as if the user turned History on, without saving that choice.
    @ObservationIgnored var assumeConsent = false

    var hasConsent: Bool {
        get { assumeConsent || UserDefaults.standard.bool(forKey: Self.consentKey) }
        set { UserDefaults.standard.set(newValue, forKey: Self.consentKey) }
    }

    // MARK: Lifecycle

    func start() {
        guard timer == nil else { return }
        lastChangeCount = pasteboard.changeCount
        lastForeignChangeMs = Self.nowMs()
        onChange?(lastChangeCount)
        updateAccess()
        let t = Timer(timeInterval: interval, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.poll() }
        }
        t.tolerance = 0.05
        RunLoop.main.add(t, forMode: .common)
        timer = t
    }

    func stop() {
        timer?.invalidate()
        timer = nil
        access = .stopped
    }

    /// The user turned History on from the explanation card: read the current copy now so any
    /// system prompt appears while they are looking at the explanation.
    func grantConsent() {
        hasConsent = true
        updateAccess()
        if access == .running { capture(force: true) }
    }

    /// Re-evaluates consent, the History setting and the system setting.
    func updateAccess() {
        lastAccessCheck = Date()
        if !settings().historyEnabled { access = .paused; return }
        if Self.systemDenies(pasteboard) { access = .blocked; return }
        if Self.systemMayPrompt(pasteboard) && !hasConsent { access = .needsConsent; return }
        access = .running
    }

    /// Checks the pasteboard now instead of waiting for the timer (before a phone's copy is put
    /// on the clipboard, so a copy made here a moment ago counts). Does nothing before `start()`.
    func checkNow() {
        guard timer != nil else { return }
        poll()
    }

    static func nowMs() -> Int64 { Int64((Date().timeIntervalSince1970 * 1000).rounded()) }

    private func poll() {
        if Date().timeIntervalSince(lastAccessCheck) > 5 { updateAccess() }
        let count = pasteboard.changeCount
        guard count != lastChangeCount else { return }
        lastChangeCount = count
        if !PasteboardWriter.holdsOwnWrite(pasteboard) { lastForeignChangeMs = Self.nowMs() }
        if !PasteboardWriter.holdsOwnBatchWrite(pasteboard) { onChange?(count) }
        guard access == .running else { return }
        capture(force: false)
    }

    /// Reads and records the current pasteboard contents if they qualify.
    private func capture(force: Bool) {
        let s = settings()
        guard s.historyEnabled else { return }
        if PasteboardWriter.holdsOwnWrite(pasteboard) { return }
        let types = pasteboard.types ?? []
        if ClipboardReader.skipReason(types: types, skipConcealed: s.skipConcealed) != nil { return }
        let front = NSWorkspace.shared.frontmostApplication
        if let id = front?.bundleIdentifier, s.excludedApps.contains(id) { return }
        guard let captured = ClipboardReader.read(pasteboard) else { return }
        var sourceApp = front?.localizedName
        var pasteboardImage: (data: Data, mime: String)?
        if case .files(let urls) = captured {
            // Chat apps copy pictures as a file in their own temp/container folder, often with the
            // image data alongside. Read that data now (the pasteboard may change before the
            // background step); it is used if the file can't be read.
            if urls.count == 1, TemporaryImages.isTemporaryImage(urls[0]) {
                pasteboardImage = ClipboardReader.pasteboardImage(pasteboard)
            }
            // Finder (or FaveShare) in front while the file sits in another app's folder:
            // name that app instead ("WeChat", not "Finder").
            if TemporaryImages.shouldAttributeToOwner(frontmostBundleId: front?.bundleIdentifier),
               let owner = urls.lazy.filter(TemporaryImages.isTemporary).compactMap({ TemporaryImages.owningAppName(for: $0) }).first {
                sourceApp = owner
            }
        }
        let full = fullFileAccess
        let source = sourceApp
        let image = pasteboardImage
        Task {
            // Temporary images are read from disk (≤ 50 MB each): keep that off the main thread.
            let clips = await Task.detached(priority: .userInitiated) {
                ClipboardReader.clips(from: captured, sourceApp: source, fullFileAccess: full, pasteboardImage: image)
            }.value
            for clip in clips {
                ActivityLog.info("clip", "Clip recorded: \(clip.logSummary)")
                await record(clip)
            }
        }
    }
}
