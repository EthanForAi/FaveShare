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
