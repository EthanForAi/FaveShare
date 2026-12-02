import Foundation
import LocalPocketKit
import LocalPocketCoreFFI

/// The activity log's file writer: the Rust core's `log_*` functions (lp-ffi `activity_log.rs`).
///
/// `start` must run at launch **before** the core starts, so start-up errors land in the file.
/// After it, `ActivityLog.info/ui/warn/…` (LocalPocketKit) write to `<dir>/<process>-YYYY-MM-DD.log`.
public final class RustActivityLog: ActivityLog.Backend, @unchecked Sendable {
    private init() {}

    /// Starts logging into `dir` as `process` ("app", "share") with `header` lines (see
    /// `ActivityLog.makeHeader`) and installs the writer as `ActivityLog.backend`.
    /// Failure (no folder) leaves logging off; the app keeps working.
    @discardableResult
    public static func start(dir: URL, process: String, header: [String], timeZone: TimeZone = .current) -> Bool {
        ActivityLog.setHeader(header)
        do {
            try logStart(config: FfiLogConfig(dir: dir.path, process: process,
                                              utcOffsetMinutes: Int32(timeZone.secondsFromGMT() / 60),
                                              header: header))
            ActivityLog.backend = RustActivityLog()
            return true
        } catch {
            ActivityLog.backend = nil
            return false
        }
    }

    public func write(_ level: ActivityLog.Level, area: String, message: String) {
        let l: FfiLogLevel
        switch level {
        case .debug: l = .debug
        case .info: l = .info
        case .warn: l = .warn
        case .error: l = .error
        }
        logEvent(level: l, area: area, message: message)
    }

    public func totalBytes() -> UInt64? { logInfo()?.totalBytes }

    /// The log folder and its files (oldest first).
    public static func info() -> (dir: String, files: [String], totalBytes: UInt64)? {
        logInfo().map { ($0.dir, $0.files, $0.totalBytes) }
    }

    public func export(to dir: URL, fileName: String, header: [String]) throws -> URL {
        do {
            return URL(fileURLWithPath: try logExport(destDir: dir.path, fileName: fileName, header: header))
        } catch let e as FfiError {
            throw CoreError(e)
        }
    }

    public func clear() { logClear() }
}
