import Foundation
import LocalPocketKit

/// Small formatting helpers (localized through Foundation formatters).
enum Fmt {
    /// Shortens to `n` characters with an ellipsis.
    static func short(_ s: String, _ n: Int = 34) -> String {
        s.count > n ? String(s.prefix(n)) + "…" : s
    }

    static func bytes(_ n: Int64) -> String { ByteCountFormatter.string(fromByteCount: n, countStyle: .file) }

    /// "2 min ago", "yesterday".
    static func relative(_ date: Date, now: Date = Date()) -> String {
        if now.timeIntervalSince(date) < 45 { return String(localized: "Just now") }
        let f = RelativeDateTimeFormatter()
        f.unitsStyle = .short
        return f.localizedString(for: date, relativeTo: now)
    }

    /// "Today at 10:02" / "Nov 12 at 10:02".
    static func dayTime(_ date: Date) -> String {
        let f = DateFormatter()
        f.doesRelativeDateFormatting = true
        f.dateStyle = .medium
        f.timeStyle = .short
        return f.string(from: date)
    }

    /// "Today" / "Nov 12".
    static func day(_ date: Date) -> String {
        if Calendar.current.isDateInToday(date) { return String(localized: "today") }
        if Calendar.current.isDateInYesterday(date) { return String(localized: "yesterday") }
        return date.formatted(.dateTime.month(.abbreviated).day())
    }

    static func fileStamp(_ date: Date) -> String {
        let f = DateFormatter()
        f.dateFormat = "yyyy-MM-dd HH.mm.ss"
        return f.string(from: date)
    }

    /// Localized "Where it lives" line from the machine-readable `DeliveryCode` (the core's
    /// `status` text is English and is used only for `.other`).
    static func deliveryLine(_ d: DeviceDelivery) -> String {
        switch d.code {
        case .savedHere: return String(localized: "Saved here")
        case .upToDate: return String(localized: "Up to date")
        case .sending: return String(localized: "Sending…")
        case .waitingForWiFi: return String(localized: "Waiting for Wi-Fi")
        case .offline: return String(localized: "Offline · catches up when it is back")
        case .downloadsWhenOpened: return String(localized: "Downloads when opened")
        case .downloading:
            if let pct = Int(d.status.filter(\.isNumber)) { return String(localized: "Downloading… \(pct)%") }
            return String(localized: "Downloading…")
        case .differentVersion: return String(localized: "Has a different version")
        case .notPaired: return String(localized: "Not paired")
        case .paused: return String(localized: "Sync paused")
        case .updateRequired: return String(localized: "Needs a LocalPocket update")
        case .other: return d.status
        }
    }

    /// Localized member line (Devices) from `DeviceInfo.statusCode`; the core's English text only
    /// when no code is known.
    static func memberLine(_ m: DeviceInfo) -> String {
        switch m.statusCode {
        case .upToDate?: return m.online ? String(localized: "Nearby · up to date") : String(localized: "Up to date")
        case .sending?:
            return m.pendingChanges > 0 ? String(localized: "Nearby · sending \(m.pendingChanges) changes") : String(localized: "Nearby · sending…")
        case .waitingForNetwork?: return String(localized: "Off Wi-Fi · catches up when it is back")
        case .paused?: return String(localized: "Sync paused")
        case .offline?: return String(localized: "Not nearby · catches up when it is back")
        case .updateRequired?: return String(localized: "Needs a LocalPocket update")
        case .receiving?: return String(localized: "Receiving…")
        case .connected?: return String(localized: "Nearby")
        case .thisDevice?, nil: return m.status
        }
    }

    /// Why a download is paused (detail panel).
    static func pauseReason(_ r: TransferPauseReason) -> String {
        switch r {
        case .noSpace(let n): return String(localized: "Not enough space on this Mac. Free up \(bytes(n)) and it continues.")
        case .networkNotAllowed: return String(localized: "Sync is paused or this Mac is off the network. It continues by itself.")
        case .disconnected: return String(localized: "The other device went away. It continues when it is back.")
        }
    }

    /// Localized "stored as" text of a History clip. The core returns English wording; the known
    /// forms are mapped here (contract request: a machine-readable storage kind on `HistoryClip`).
    static func storedAs(_ clip: HistoryClip) -> String {
        if clip.nameOnly { return String(localized: "File name only · drag it in to save") }
        let s = clip.storedAs
        if s.hasPrefix("Reference only") { return String(localized: "Reference only · 0 bytes copied") }
        if s.hasPrefix("Reference —") { return String(localized: "Reference · source missing") }
        if s.hasPrefix("Temporary copy expired") { return String(localized: "Temporary copy expired") }
        if s.hasPrefix("Temporary copy"), let size = clip.byteSize { return String(localized: "Temporary copy · \(bytes(size))") }
        return s
    }

    /// "Size" row of the detail panel.
    static func size(of detail: FavoriteDetail) -> String {
        if let b = detail.summary.byteSize { return bytes(b) }
        let count = (detail.body ?? "").count
        return String(localized: "\(count) characters")
    }
}

extension KindFilter {
    var title: String {
        switch self {
        case .all: return String(localized: "All")
        case .text: return String(localized: "Text")
        case .links: return String(localized: "Links")
        case .images: return String(localized: "Images")
        case .files: return String(localized: "Files")
        }
    }
}

extension FavoriteKind {
    /// Localized type name (the shared `label` is English-only).
    var localizedName: String {
        switch self {
        case .text: return String(localized: "Text")
        case .link: return String(localized: "Link")
        case .image: return String(localized: "Image")
        case .video: return String(localized: "Video")
        case .file: return String(localized: "File")
        case .code: return String(localized: "Code")
        }
    }
}
