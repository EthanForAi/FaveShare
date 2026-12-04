import Foundation

/// Wording for History → Favorites ("Save to collection", the star turned off), shared by the
/// iPhone and Mac apps so both say the same thing. Strings live in the apps' catalogs.
public enum SaveClipsText {
    /// What the toast after "Save to collection" says, and how it should look.
    public struct Toast: Equatable, Sendable {
        public var text: String
        /// Every clip is now in the collection (a success toast); otherwise a warning.
        public var allSaved: Bool
        /// Nothing is in the collection (nothing to show there).
        public var nothingSaved: Bool
    }

    /// The toast after "Save to collection". `collection`: the collection's name, nil = Unsorted.
    /// `fromDevice`: the device a not-downloaded clip is still on (first one), if known.
    ///
    /// - all saved: "Saved to “Recipes”" (one) / "3 saved to “Recipes”";
    /// - some not saved: "2 of 3 saved to “Recipes”";
    /// - none saved, all still on another device: "Download it first: it's still on Mac.";
    /// - none saved, originals gone: the core's "original file is missing" message.
    public static func toast(_ r: SaveClipsResult, collection: String?, fromDevice: String? = nil) -> Toast {
        let name = collection ?? CoreText.unsorted
        let total = r.inCollection + r.notSaved
        if r.notSaved == 0 {
            let text = r.inCollection == 1 ? CoreText.f("Saved to “%@”", name) : CoreText.f("%lld saved to “%@”", Int64(r.inCollection), name)
            return Toast(text: text, allSaved: true, nothingSaved: r.inCollection == 0)
        }
        if r.inCollection == 0, r.notDownloaded == total {
            return Toast(text: CoreText.f("Download it first: it's still on %@.", fromDevice ?? CoreText.l("your other device")),
                         allSaved: false, nothingSaved: true)
        }
        if r.inCollection == 0, r.missing == total {
            return Toast(text: CoreError.sourceMissing.errorDescription ?? "", allSaved: false, nothingSaved: true)
        }
        return Toast(text: CoreText.f("%lld of %lld saved to “%@”", Int64(r.inCollection), Int64(total), name),
                     allSaved: false, nothingSaved: r.inCollection == 0)
    }

    /// Action and picker title: "Save to collection".
    public static var saveToCollection: String { CoreText.l("Save to collection") }
    /// Toast after the star is turned off in History (with Undo).
    public static var removed: String { CoreText.l("Removed from Favorites") }
    /// Accessibility label (and menu item) of a star that is on.
    public static var removeLabel: String { CoreText.l("Remove from Favorites") }
    /// Confirmation before turning off the star of a favorite in a Team collection.
    public static var teamConfirmTitle: String { CoreText.l("Remove from Favorites for the team?") }
    public static var teamConfirmMessage: String {
        CoreText.l("It's in a Team collection, so it leaves everyone's devices. You can restore it for 30 days.")
    }
    public static var teamConfirmButton: String { CoreText.l("Remove for everyone") }
    /// Selection mode in History.
    public static var select: String { CoreText.l("Select") }
    public static func selected(_ n: Int) -> String { CoreText.f("%lld selected", Int64(n)) }
}

/// What the system share sheet gets for History clips (one, or several picked in Select mode),
/// shared by the iPhone app and its tests. Text, links and code go as one text, their texts in
/// list order with a blank line between; a single link alone goes as a URL (apps show a
/// preview). Pictures, videos and files go as files when they are on this device; ones still on
/// another device (not downloaded yet) or whose original is gone are left out (`skipped`).
public struct ClipSharePlan: Equatable, Sendable {
    /// The text to share (several clips joined), nil when no clip is text.
    public var text: String?
    /// A single link shared alone, as a URL.
    public var link: URL?
    /// Clips whose file is shared, in list order.
    public var fileClipIds: [String]
    /// Clips left out: still on another device, or the original is gone.
    public var skipped: [String]

    public init(text: String? = nil, link: URL? = nil, fileClipIds: [String] = [], skipped: [String] = []) {
        self.text = text; self.link = link; self.fileClipIds = fileClipIds; self.skipped = skipped
    }

    /// Nothing can be shared.
    public var isEmpty: Bool { text == nil && link == nil && fileClipIds.isEmpty }

    /// `clips` in the order shown (newest first in History).
    public static func make(_ clips: [HistoryClip]) -> ClipSharePlan {
        var plan = ClipSharePlan()
        let texts = clips.filter(\.kind.isTextual)
        if clips.count == 1, let c = texts.first, c.kind == .link,
           let url = URL(string: c.text.trimmingCharacters(in: .whitespacesAndNewlines)), url.scheme != nil {
            plan.link = url
        } else if !texts.isEmpty {
            plan.text = texts.map(\.text).joined(separator: "\n\n")
        }
        for c in clips where !c.kind.isTextual {
            if Self.canShare(c) { plan.fileClipIds.append(c.id) } else { plan.skipped.append(c.id) }
        }
        return plan
    }

    /// Whether this clip can be shared from here now: text always; a file once it is on this
    /// device (downloaded) and its original is not gone.
    public static func canShare(_ c: HistoryClip) -> Bool {
        if c.kind.isTextual { return true }
        if c.sourceMissing || c.nameOnly { return false }
        if let r = c.receivedFile, !r.downloaded { return false }
        return true
    }
}
