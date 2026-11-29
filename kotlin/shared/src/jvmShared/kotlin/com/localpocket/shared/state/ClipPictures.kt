package com.localpocket.shared.state

import com.localpocket.core.ClipContent
import com.localpocket.core.FaveCore
import com.localpocket.core.FavoriteKind
import com.localpocket.core.HistoryClip
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/**
 * Pictures of History clips (images, videos, files), for the Android and Windows History screens
 * (the Mac's HistoryThumbnails). The Composables only show what [load] returns.
 *
 * Two sources:
 * - the small preview ([FaveCore.clipThumbnail], a JPEG of at most 240 px) made by the device
 *   that copied the item. It comes with a clip from my other devices before its file is
 *   downloaded, and may even come a moment after the clip itself (the copying device records the
 *   clip first and attaches the preview right after). List rows use it first: it is enough for a
 *   small tile and far cheaper than decoding a 30 MB photo.
 * - the file ([FaveCore.clipContent]): the cached copy, the original, or the downloaded file of a
 *   received clip. Only kinds [drawsFile] says yes to are decoded from it (images). The large view
 *   uses it first when it is here.
 *
 * Pictures are cached by use, size, clip and whether the file is here, so a clip that finishes
 * downloading is drawn again. A file that could not be drawn is remembered only once it is here
 * (before that it may still arrive); the preview is asked again on each load, since it is cheap and
 * may come later than the clip.
 */
class ClipPictures<T : Any>(
    private val decodePreview: (bytes: ByteArray, maxPx: Int) -> T?,
    private val decodeFile: (path: String, maxPx: Int) -> T?,
    private val drawsFile: (FavoriteKind) -> Boolean = { it == FavoriteKind.IMAGE },
    private val capacity: Int = 300,
    private val io: CoroutineDispatcher = Dispatchers.IO,
) {
    /** A list row (preview first) or the large view (file first when it is here). */
    enum class Use { ROW, LARGE }

    private val hits = object : LinkedHashMap<String, T>(64, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, T>?) = size > capacity
    }
    private val fileMisses = HashSet<String>()

    fun cached(clip: HistoryClip, maxPx: Int, use: Use): T? =
        if (!applies(clip)) null else synchronized(hits) { hits[key(clip, maxPx, use)] }

    /** The picture from the given sources, or null (the caller shows the kind tile). */
    suspend fun load(clip: HistoryClip, maxPx: Int, use: Use, preview: suspend () -> ByteArray?, file: suspend () -> String?): T? {
        if (!applies(clip)) return null
        val k = key(clip, maxPx, use)
        synchronized(hits) { hits[k] }?.let { return it }
        val here = isHere(clip)
        val missKey = "${use.name}|$maxPx|${clip.id}"
        val fileFirst = use == Use.LARGE && here
        suspend fun fromPreview(): T? {
            val bytes = runCatching { preview() }.getOrNull()?.takeIf { it.isNotEmpty() } ?: return null
            return withContext(io) { runCatching { decodePreview(bytes, maxPx) }.getOrNull() }
        }
        suspend fun fromFile(): T? {
            if (!here || !drawsFile(clip.kind) || synchronized(hits) { missKey in fileMisses }) return null
            val path = runCatching { file() }.getOrNull()
            val img = path?.let { p -> withContext(io) { runCatching { decodeFile(p, maxPx) }.getOrNull() } }
            if (img == null) synchronized(hits) { fileMisses.add(missKey) }
            return img
        }
        val img = if (fileFirst) fromFile() ?: fromPreview() else fromPreview() ?: fromFile()
        if (img != null) synchronized(hits) { hits[k] = img }
        return img
    }

    /** The picture from [core]'s preview and file. */
    suspend fun load(core: FaveCore, clip: HistoryClip, maxPx: Int, use: Use): T? =
        load(clip, maxPx, use,
            preview = { core.clipThumbnail(clip.id) },
            file = { (core.clipContent(clip.id) as? ClipContent.File)?.path })

    private fun key(clip: HistoryClip, maxPx: Int, use: Use) = "${use.name}|$maxPx|${clip.id}|${isHere(clip)}"

    companion object {
        /** Clips that can have a picture: not text, and the original not gone. */
        fun applies(clip: HistoryClip): Boolean = !clip.kind.isTextual && !clip.sourceMissing

        /** The clip's file is on this device (always, except a clip from my other devices not downloaded yet). */
        fun isHere(clip: HistoryClip): Boolean = clip.receivedFile?.downloaded ?: true

        /**
         * Identity of a view's loading task: it loads again when the file arrives or the original
         * goes missing, and, while it shows no picture, after each History refresh ([refreshes]
         * counts them), so a preview that came after the clip is picked up.
         */
        fun reloadKey(clip: HistoryClip, refreshes: Int, hasPicture: Boolean): String {
            val base = "${clip.id}|${clip.sourceMissing}|${isHere(clip)}"
            return if (hasPicture || !applies(clip)) base else "$base|$refreshes"
        }
    }
}
