package com.localpocket.core

/**
 * Wording for History → Favorites ("Save to collection", the star turned off), shared by the
 * Android and Windows apps (same rules as SaveClipsText in LocalPocketKit on Apple).
 */
object SaveClipsText {
    /** What the toast after "Save to collection" says; [allSaved] = success, otherwise a warning. */
    data class Toast(val text: String, val allSaved: Boolean, val nothingSaved: Boolean)

    /**
     * The toast after "Save to collection". `collection`: the collection's name, null = Unsorted.
     * `fromDevice`: the device a not-downloaded clip is still on (first one), if known.
     */
    fun toast(r: SaveClipsResult, collection: String?, fromDevice: String? = null): Toast {
        val name = collection ?: CoreText.unsorted
        val total = r.inCollection + r.notSaved
        if (r.notSaved == 0) {
            val text = if (r.inCollection == 1) CoreText.f("Saved to “%@”", name)
            else CoreText.f("%lld saved to “%@”", r.inCollection.toLong(), name)
            return Toast(text, allSaved = true, nothingSaved = r.inCollection == 0)
        }
        if (r.inCollection == 0 && r.notDownloaded == total) {
            return Toast(CoreText.f("Download it first: it's still on %@.", fromDevice ?: CoreText.l("your other device")),
                allSaved = false, nothingSaved = true)
        }
        if (r.inCollection == 0 && r.missing == total) {
            return Toast(CoreError.SourceMissing().message ?: "", allSaved = false, nothingSaved = true)
        }
        return Toast(CoreText.f("%lld of %lld saved to “%@”", r.inCollection.toLong(), total.toLong(), name),
            allSaved = false, nothingSaved = r.inCollection == 0)
    }

    val saveToCollection: String get() = CoreText.l("Save to collection")
    val removed: String get() = CoreText.l("Removed from Favorites")
    val removeLabel: String get() = CoreText.l("Remove from Favorites")
    val teamConfirmTitle: String get() = CoreText.l("Remove from Favorites for the team?")
    val teamConfirmMessage: String
        get() = CoreText.l("It's in a Team collection, so it leaves everyone's devices. You can restore it for 30 days.")
    val teamConfirmButton: String get() = CoreText.l("Remove for everyone")
    val select: String get() = CoreText.l("Select")
    fun selected(n: Int): String = CoreText.f("%lld selected", n.toLong())
}

/**
 * What the system share sheet gets for History clips (one, or several picked in selection mode),
 * the same rule as the iPhone's. Text, links and code go as one text, their texts in list order
 * with a blank line between (a single link too: Android shares links as text). Pictures, videos
 * and files go as files when they are on this device; ones still on another device (not
 * downloaded yet) or whose original is gone are left out ([skipped]).
 */
data class ClipSharePlan(
    /** The text to share (several clips joined), null when no clip is text. */
    val text: String? = null,
    /** Clips whose file is shared, in list order. */
    val fileClipIds: List<String> = emptyList(),
    /** Clips left out: still on another device, or the original is gone. */
    val skipped: List<String> = emptyList(),
) {
    /** Nothing can be shared. */
    val isEmpty: Boolean get() = text == null && fileClipIds.isEmpty()

    companion object {
        /** [clips] in the order shown (newest first in History). */
        fun make(clips: List<HistoryClip>): ClipSharePlan {
            val texts = clips.filter { it.kind.isTextual }
            val text = if (texts.isEmpty()) null
                else if (clips.size == 1 && texts[0].kind == FavoriteKind.LINK) texts[0].text.trim()
                else texts.joinToString("\n\n") { it.text }
            val files = clips.filter { !it.kind.isTextual }
            return ClipSharePlan(text, files.filter(::canShare).map { it.id }, files.filterNot(::canShare).map { it.id })
        }

        /** Whether this clip can be shared from here now: text always; a file once it is on this device and its original is not gone. */
        fun canShare(c: HistoryClip): Boolean {
            if (c.kind.isTextual) return true
            if (c.sourceMissing || c.nameOnly) return false
            val r = c.receivedFile
            return r == null || r.downloaded
        }
    }
}

/**
 * What Copy (Ctrl+C, the Copy button) puts on the clipboard for **several** selected items, in
 * History and in Favorites; the same rule as the Mac's `ClipCopyPlan`. One item keeps the app's
 * single-item Copy.
 *
 * - Only text, links and code: their texts in list order, one per line ("\n" between); a single
 *   link (the only item that can be copied) is flagged [link].
 * - Any picture, video or file that is here: those files in list order, as one file list
 *   (CF_HDROP). Text items are left out ([textLeftOut]): a clipboard holding both text and files is
 *   pasted differently by every app, so files only, and the toast says the text was left out.
 * - One picture alone: its image data too ([imageData]).
 * - Files that aren't here (still on another device, original gone, only the name kept) are
 *   skipped ([skipped]), like the single Copy refuses them.
 */
data class ClipCopyPlan(
    /** The texts joined, when no file is copied (null otherwise or when there is no text). */
    val text: String? = null,
    /** [text] is a single link. */
    val link: Boolean = false,
    /** Text items in [text], in list order. */
    val textIds: List<String> = emptyList(),
    /** Files to copy, in list order. */
    val fileIds: List<String> = emptyList(),
    /** Put the picture's image data on the clipboard too: exactly one file, and it is a picture. */
    val imageData: Boolean = false,
    /** Text items not copied because files are. */
    val textLeftOut: Int = 0,
    /** Files left out: not on this device. */
    val skipped: List<String> = emptyList(),
    /** How many items were selected. */
    val total: Int = 0,
) {
    /** One selected item, as the plan needs it. [here]: a file that is on this device now (always true for text). */
    data class Item(val id: String, val kind: FavoriteKind, val text: String, val here: Boolean)

    companion object {
        /** [items] in list order. */
        fun make(items: List<Item>): ClipCopyPlan {
            val texts = items.filter { it.kind.isTextual }
            val files = items.filter { !it.kind.isTextual }
            val skipped = files.filter { !it.here }.map { it.id }
            val hereFiles = files.filter { it.here }
            return if (hereFiles.isNotEmpty()) ClipCopyPlan(
                fileIds = hereFiles.map { it.id },
                imageData = hereFiles.size == 1 && hereFiles[0].kind == FavoriteKind.IMAGE,
                textLeftOut = texts.size, skipped = skipped, total = items.size,
            ) else if (texts.isNotEmpty()) ClipCopyPlan(
                text = texts.joinToString("\n") { it.text }, link = texts.size == 1 && texts[0].kind == FavoriteKind.LINK,
                textIds = texts.map { it.id }, skipped = skipped, total = items.size,
            ) else ClipCopyPlan(skipped = skipped, total = items.size)
        }

        /** A History clip as a plan item: a file is here once it is on this device and its original is not gone. */
        fun item(c: HistoryClip): Item = Item(c.id, c.kind, c.text, ClipSharePlan.canShare(c))
    }
}

/** The toast after copying several items ([ClipCopyPlan]); Windows says "PC" where the Mac says "Mac". */
object ClipCopyText {
    data class Toast(val text: String, val success: Boolean)

    /**
     * [copied]: items actually put on the clipboard (a file can vanish between plan and write).
     * Nothing copied: "None of these are on this Mac."; text left out for files: "Copied the files.
     * Text isn't copied with them: copy it on its own."; some skipped: "Copied 2 of 3. The others
     * aren't on this Mac."; all: "Copied 3 items." (the only success).
     */
    fun toast(plan: ClipCopyPlan, copied: Int): Toast = when {
        copied == 0 -> Toast(CoreText.l("None of these are on this Mac."), false)
        plan.textLeftOut > 0 -> Toast(CoreText.l("Copied the files. Text isn't copied with them: copy it on its own."), false)
        copied < plan.total -> Toast(CoreText.f("Copied %lld of %lld. The others aren't on this Mac.", copied.toLong(), plan.total.toLong()), false)
        else -> Toast(CoreText.f("Copied %lld items.", copied.toLong()), true)
    }
}
