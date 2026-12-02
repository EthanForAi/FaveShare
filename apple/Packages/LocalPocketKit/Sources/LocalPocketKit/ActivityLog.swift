import Foundation

/// The on-device activity log (docs/activity-log.md): what the user did and what only the app
/// knows. Core operations are logged by the core itself.
///
/// Every call is safe before or without a backend (mock runs, previews, unit tests that do not
/// install one): entries then go nowhere. The Rust-backed file writer is installed by
/// `RustActivityLog.start(dir:process:…)` in `LocalPocketRustCore`; tests can install
/// `ActivityLog.MemoryBackend`.
///
/// Never pass user content (favorite text, titles, URLs, file names, clipboard, tags, collection
/// names, search text, typed codes, passwords): log kinds, counts, sizes, short ids and error texts.
public enum ActivityLog {
    public enum Level: String, Sendable { case debug, info, warn, error }

    /// Where entries go.
    public protocol Backend: AnyObject, Sendable {
        func write(_ level: Level, area: String, message: String)
        /// Total size of the log files in bytes (nil: not started).
        func totalBytes() -> UInt64?
        /// Merges every process's files into `dir/fileName`, with `header` on top; returns the file.
        func export(to dir: URL, fileName: String, header: [String]) throws -> URL
        func clear()
    }

    private static let lock = NSLock()
    nonisolated(unsafe) private static var _backend: Backend?
    nonisolated(unsafe) private static var _header: [String] = []
    nonisolated(unsafe) private static var _subscription: String?
    nonisolated(unsafe) private static var lastState: [String: String] = [:]

    public static var backend: Backend? {
        get { lock.lock(); defer { lock.unlock() }; return _backend }
        set { lock.lock(); _backend = newValue; lastState = [:]; lock.unlock() }
    }

    /// True when entries are written somewhere.
    public static var isActive: Bool { backend != nil }

    // MARK: Writing

    public static func log(_ level: Level, _ area: String, _ message: String) {
        backend?.write(level, area: area, message: message)
    }
    public static func info(_ area: String, _ message: String) { log(.info, area, message) }
    public static func debug(_ area: String, _ message: String) { log(.debug, area, message) }
    public static func warn(_ area: String, _ message: String) { log(.warn, area, message) }
    public static func error(_ area: String, _ message: String) { log(.error, area, message) }

    /// A tap or choice by the user (`ui`).
    public static func ui(_ message: String) { info("ui", message) }
    /// A screen or sheet shown (`screen`).
    public static func screen(_ name: String) { info("screen", "Showed \(name)") }
    /// An error shown to the user (alert or toast), with its text.
    public static func shownError(_ text: String) { warn("error", "Showed: \(text)") }

    /// Logs `message` in `area` only when it differs from the last one logged under `key`
    /// (state changes reported repeatedly, such as a Bonjour state or a peer list).
    public static func change(_ area: String, key: String, _ message: String, level: Level = .info) {
        lock.lock()
        let same = lastState[key] == message
        if !same { lastState[key] = message }
        let b = _backend
        lock.unlock()
        if !same { b?.write(level, area: area, message: message) }
    }

    // MARK: Header

    /// The header lines given at start; the subscription line is appended when known.
    public static var header: [String] {
        lock.lock(); defer { lock.unlock() }
        return _header + (_subscription.map { ["Subscription: \($0)"] } ?? [])
    }

    public static func setHeader(_ lines: [String]) {
        lock.lock(); _header = lines; lock.unlock()
    }

    /// Records the subscription state for the export header and logs changes (`purchase`).
    public static func setSubscription(_ state: String) {
        lock.lock()
        let changed = _subscription != state
        _subscription = state
        lock.unlock()
        if changed { info("purchase", "Subscription: \(state)") }
    }

    /// The header lines: app version and edition, OS, device, locale and time zone.
    public static func makeHeader(appName: String = "FaveShare", bundle: Bundle = .main, edition: String,
                                  osName: String, model: String, deviceName: String,
                                  locale: Locale = .current, timeZone: TimeZone = .current) -> [String] {
        let version = bundle.infoDictionary?["CFBundleShortVersionString"] as? String ?? "?"
        let build = bundle.infoDictionary?["CFBundleVersion"] as? String ?? "?"
        let os = ProcessInfo.processInfo.operatingSystemVersion
        return [
            "\(appName) \(version) (\(build)) \(edition)",
            "\(osName) \(os.majorVersion).\(os.minorVersion).\(os.patchVersion)",
            "Device: \(model) \"\(deviceName)\"",
            "Locale: \(locale.identifier)",
            "Time zone: \(timeZone.identifier)",
        ]
    }

    /// "App Store", "TestFlight" or "Debug" from the app's receipt and build configuration.
    public static func appleEdition(bundle: Bundle = .main) -> String {
        #if DEBUG
        return "Debug"
        #else
        if bundle.appStoreReceiptURL?.lastPathComponent == "sandboxReceipt" { return "TestFlight" }
        return "App Store"
        #endif
    }

    /// `FaveShare-log-<device>-<YYYY-MM-DD-HHmm>.txt` (characters unsafe in file names replaced).
    public static func exportFileName(deviceName: String, date: Date = Date(), timeZone: TimeZone = .current) -> String {
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_US_POSIX")
        f.timeZone = timeZone
        f.dateFormat = "yyyy-MM-dd-HHmm"
        let bad = CharacterSet(charactersIn: "/\\:*?\"<>|").union(.newlines).union(.controlCharacters)
        let device = deviceName.unicodeScalars.map { bad.contains($0) ? "-" : String($0) }.joined()
            .trimmingCharacters(in: .whitespaces)
        return "FaveShare-log-\(device.isEmpty ? "device" : device)-\(f.string(from: date)).txt"
    }

    // MARK: Files

    /// Current size of the log in bytes (0 when not started).
    public static var totalBytes: UInt64 { backend?.totalBytes() ?? 0 }

    /// Writes the merged log into a fresh temporary folder and returns the file.
    public static func exportToTemporaryFile(deviceName: String) throws -> URL {
        guard let b = backend else { throw ExportError.notStarted }
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("activity-log-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return try b.export(to: dir, fileName: exportFileName(deviceName: deviceName), header: header)
    }

    /// Deletes the log files.
    public static func clear() {
        backend?.clear()
        lock.lock(); lastState = [:]; lock.unlock()
    }

    public enum ExportError: LocalizedError {
        case notStarted
        public var errorDescription: String? { "The activity log is not available." }
    }

    // MARK: Helpers for entries

    /// A short id for the log (first 8 characters).
    public static func short(_ id: String) -> String { String(id.prefix(8)) }

    /// An in-memory backend for tests and previews.
    public final class MemoryBackend: Backend, @unchecked Sendable {
        private let lock = NSLock()
        private var _lines: [String] = []
        public init() {}
        public var lines: [String] { lock.lock(); defer { lock.unlock() }; return _lines }
        public var text: String { lines.joined(separator: "\n") }
        public func write(_ level: Level, area: String, message: String) {
            lock.lock(); _lines.append("\(level.rawValue.uppercased()) \(area) \(message)"); lock.unlock()
        }
        public func totalBytes() -> UInt64? { UInt64(text.utf8.count) }
        public func export(to dir: URL, fileName: String, header: [String]) throws -> URL {
            let url = dir.appendingPathComponent(fileName)
            try (header + lines).joined(separator: "\n").write(to: url, atomically: true, encoding: .utf8)
            return url
        }
        public func clear() { lock.lock(); _lines = []; lock.unlock() }
    }
}

// MARK: Log descriptions without content

extension NewClip {
    /// "text 42 B", "image 1.2 MB", "file" — kind and size only, never the content or a name.
    public var logSummary: String {
        switch content {
        case .text(let t): return "text \(t.utf8.count) B"
        case .link(let t): return "link \(t.utf8.count) B"
        case .code(let t): return "code \(t.utf8.count) B"
        case .imageData(let d, let mime): return "image \(mime) \(d.count) B"
        case .file(_, _, let nameOnly): return nameOnly ? "file (name only)" : "file"
        }
    }
}

extension Settings {
    /// The settings that differ ("historyEnabled: true → false"); lists are shown by count.
    public static func logDiff(_ old: Settings, _ new: Settings) -> String {
        let a = Mirror(reflecting: old).children, b = Array(Mirror(reflecting: new).children)
        var out: [String] = []
        for (i, ca) in a.enumerated() where i < b.count {
            let va = Self.logValue(ca.value), vb = Self.logValue(b[i].value)
            if va != vb { out.append("\(ca.label ?? "?"): \(va) → \(vb)") }
        }
        return out.isEmpty ? "no change" : out.joined(separator: ", ")
    }

    private static func logValue(_ v: Any) -> String {
        switch v {
        case let x as Bool: return String(x)
        case let x as Int: return String(x)
        case let x as [Any]: return "\(x.count) items"
        default: return String(describing: type(of: v))   // never the value of a string
        }
    }
}
