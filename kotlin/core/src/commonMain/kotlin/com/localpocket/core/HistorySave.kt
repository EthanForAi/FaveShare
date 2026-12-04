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
