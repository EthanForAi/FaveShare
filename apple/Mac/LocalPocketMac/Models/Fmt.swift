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
