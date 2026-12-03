import Foundation
import LocalPocketKit

/// Keeps a copy of the activity log folder (`<App Group>/logs`, written by the app and the Share
/// Extension) in this app's own container, `Library/Caches/DeviceLogs`, so a Mac can read it over USB
/// or Wi-Fi with `scripts/device-logs.sh` without exporting anything on the phone.
///
/// Why a copy: `devicectl` can read an app's data container (development-signed builds only) but not
/// its App Group container. Files are cloned (APFS, same volume), so a copy is cheap; only files
/// whose size or date changed are copied, and files the log pruned or cleared are removed here too.
///
/// Runs only on development-signed device builds (`get-task-allow` in the embedded profile): App
/// Store, TestFlight and ad hoc builds never copy anything.
final class DeviceLogMirror: @unchecked Sendable {
    static let shared = DeviceLogMirror()

    /// `Library/Caches/DeviceLogs` in the app's data container (read by `scripts/device-logs.sh`).
    static var destination: URL { URL.cachesDirectory.appendingPathComponent("DeviceLogs", isDirectory: true) }

    /// True on development-signed device builds.
    static let isEnabled: Bool = {
        if LaunchOptions.isUnitTesting { return false }
        #if targetEnvironment(simulator)
        return false   // the simulator's containers are plain folders on the Mac already
        #else
        return isDevelopmentSigned(profileURL: Bundle.main.url(forResource: "embedded", withExtension: "mobileprovision"))
        #endif
    }()

    /// Whether the provisioning profile at `profileURL` grants `get-task-allow` (a development
    /// profile). The profile is a CMS-signed plist whose XML is readable as text.
    static func isDevelopmentSigned(profileURL: URL?) -> Bool {
        guard let profileURL, let data = try? Data(contentsOf: profileURL),
              let text = String(data: data, encoding: .isoLatin1),
              let key = text.range(of: "<key>get-task-allow</key>") else { return false }
        return text[key.upperBound...].drop(while: \.isWhitespace).hasPrefix("<true/>")
    }

    private let queue = DispatchQueue(label: "com.localpocket.ios.device-log-mirror", qos: .utility)
    // Touched only on `queue`.
    private var timer: DispatchSourceTimer?
    private var source: URL?
    private var copied: [String: Stamp] = [:]
    private var lastHeader: String?

    private struct Stamp: Equatable {
        var size: Int
        var modified: Date
    }

    /// Starts copying `source` every `interval` seconds while the app runs (the timer pauses while
    /// the app is suspended). No-op unless `isEnabled`, and when already started.
    func start(source: URL, interval: TimeInterval = 3) {
        guard Self.isEnabled else { return }
        queue.async { [self] in
            guard timer == nil else { return }
            self.source = source
            let t = DispatchSource.makeTimerSource(queue: queue)
            t.schedule(deadline: .now(), repeating: interval, leeway: .seconds(1))
            t.setEventHandler { [weak self] in self?.copyChanged() }
            timer = t
            t.resume()
            ActivityLog.info("log", "Device log copy on (development build): Library/Caches/DeviceLogs")
        }
    }

    /// Copies what changed now (before the app is suspended).
    func flush() {
        guard Self.isEnabled else { return }
        queue.async { [self] in copyChanged() }
    }

    private func copyChanged() {
        guard let source else { return }
        let fm = FileManager.default
        let dest = Self.destination
        try? fm.createDirectory(at: dest, withIntermediateDirectories: true)
        let keys: Set<URLResourceKey> = [.fileSizeKey, .contentModificationDateKey]
        let files = (try? fm.contentsOfDirectory(at: source, includingPropertiesForKeys: Array(keys))) ?? []
        var present = Set<String>()
        for file in files where file.pathExtension == "log" {
            let name = file.lastPathComponent
            present.insert(name)
            let values = try? file.resourceValues(forKeys: keys)
            let stamp = Stamp(size: values?.fileSize ?? 0, modified: values?.contentModificationDate ?? .distantPast)
            if copied[name] == stamp { continue }
            if replace(dest.appendingPathComponent(name), with: file) { copied[name] = stamp }
        }
        // Files the log pruned (14 days / 20 MB) or the user cleared go here too.
        for name in (try? fm.contentsOfDirectory(atPath: dest.path)) ?? [] where name.hasSuffix(".log") && !present.contains(name) {
            try? fm.removeItem(at: dest.appendingPathComponent(name))
            copied[name] = nil
        }
        // App version, device, locale and time zone, as at the top of an exported log.
        let header = ActivityLog.header.joined(separator: "\n") + "\n"
        if header != lastHeader, (try? header.write(to: dest.appendingPathComponent("header.txt"), atomically: true, encoding: .utf8)) != nil {
            lastHeader = header
        }
    }

    /// Copies `file` over `target` via a temporary file, so a reader never sees a half-written copy.
    private func replace(_ target: URL, with file: URL) -> Bool {
        let fm = FileManager.default
        let tmp = target.deletingLastPathComponent().appendingPathComponent(".\(target.lastPathComponent).tmp")
        try? fm.removeItem(at: tmp)
        do {
            try fm.copyItem(at: file, to: tmp)
            if fm.fileExists(atPath: target.path) {
                _ = try fm.replaceItemAt(target, withItemAt: tmp)
            } else {
                try fm.moveItem(at: tmp, to: target)
            }
            return true
        } catch {
            try? fm.removeItem(at: tmp)
            return false
        }
    }
}
