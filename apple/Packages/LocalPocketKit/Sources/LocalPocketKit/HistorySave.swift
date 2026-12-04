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

/// What Copy (⌘C / Ctrl+C, Edit › Copy, the Copy button) puts on the clipboard for **several**
/// selected items, in History and in Favorites, on the Mac and on Windows. One item keeps each
/// app's own single-item Copy. The rule:
///
/// - Only text, links and code: their texts in list order, one per line ("\n" between). A single
///   link (the only item that can be copied) also goes as a URL.
/// - Any picture, video or file that is here: those files in list order, as one file list (Mac:
///   one pasteboard item per file; Windows: one CF_HDROP). Text items are left out
///   (`textLeftOut`): a clipboard holding both text and files is pasted differently by every app,
///   so files only, and the toast says the text was left out.
/// - One picture alone: its image data too (pastes into chats and documents).
/// - Files that aren't here (still on another device, original gone, only the name kept) are
///   skipped (`skipped`), like the single Copy refuses them.
public struct ClipCopyPlan: Equatable, Sendable {
    /// One selected item, as the plan needs it.
    public struct Item: Equatable, Sendable {
        public var id: String
        public var kind: FavoriteKind
        /// The text (text, link, code); ignored for files.
        public var text: String
        /// A file that is on this device now (always true for text).
        public var here: Bool

        public init(id: String, kind: FavoriteKind, text: String, here: Bool) {
            self.id = id; self.kind = kind; self.text = text; self.here = here
        }
    }

    /// The texts joined, when no file is copied (nil otherwise or when there is no text).
    public var text: String?
    /// `text` is a single link: also write it as a URL.
    public var link: Bool
    /// Text items in `text`, in list order.
    public var textIds: [String]
    /// Files to copy, in list order.
    public var fileIds: [String]
    /// Write the picture's image data too: exactly one file, and it is a picture.
    public var imageData: Bool
    /// Text items not copied because files are.
    public var textLeftOut: Int
    /// Files left out: not on this device.
    public var skipped: [String]
    /// How many items were selected.
    public var total: Int

    public init(text: String? = nil, link: Bool = false, textIds: [String] = [], fileIds: [String] = [], imageData: Bool = false,
                textLeftOut: Int = 0, skipped: [String] = [], total: Int = 0) {
        self.text = text; self.link = link; self.textIds = textIds; self.fileIds = fileIds; self.imageData = imageData
        self.textLeftOut = textLeftOut; self.skipped = skipped; self.total = total
    }

    /// `items` in list order.
    public static func make(_ items: [Item]) -> ClipCopyPlan {
        var plan = ClipCopyPlan(total: items.count)
        let texts = items.filter(\.kind.isTextual)
        let files = items.filter { !$0.kind.isTextual }
        plan.skipped = files.filter { !$0.here }.map(\.id)
        let hereFiles = files.filter(\.here)
        if !hereFiles.isEmpty {
            plan.fileIds = hereFiles.map(\.id)
            plan.imageData = hereFiles.count == 1 && hereFiles[0].kind == .image
            plan.textLeftOut = texts.count
        } else if !texts.isEmpty {
            plan.text = texts.map(\.text).joined(separator: "\n")
            plan.textIds = texts.map(\.id)
            plan.link = texts.count == 1 && texts[0].kind == .link
        }
        return plan
    }

    /// A History clip as a plan item: a file is here once it is on this device (downloaded) and
    /// its original is not gone (`ClipSharePlan.canShare`).
    public static func item(_ c: HistoryClip) -> Item {
        Item(id: c.id, kind: c.kind, text: c.text, here: ClipSharePlan.canShare(c))
    }
}

/// The toast after copying several items (`ClipCopyPlan`). Strings live in the apps' catalogs;
/// Windows says "PC" where the Mac says "Mac".
public enum ClipCopyText {
    /// `copied`: items actually put on the clipboard (a file can vanish between plan and write).
    ///
    /// - nothing copied: "None of these are on this Mac." (warning);
    /// - text left out for files: "Copied the files. Text isn't copied with them: copy it on its own." (warning);
    /// - some skipped: "Copied 2 of 3. The others aren't on this Mac." (warning);
    /// - all: "Copied 3 items." (success).
    public static func toast(_ plan: ClipCopyPlan, copied: Int) -> (text: String, success: Bool) {
        if copied == 0 { return (CoreText.l("None of these are on this Mac."), false) }
        if plan.textLeftOut > 0 { return (CoreText.l("Copied the files. Text isn't copied with them: copy it on its own."), false) }
        if copied < plan.total {
            return (CoreText.f("Copied %lld of %lld. The others aren't on this Mac.", Int64(copied), Int64(plan.total)), false)
        }
        return (CoreText.f("Copied %lld items.", Int64(copied)), true)
    }
}
