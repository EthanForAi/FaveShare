package com.localpocket.shared.state

import com.localpocket.core.ClipContent
import com.localpocket.core.FaveCore
import com.localpocket.core.FavoriteKind
import com.localpocket.core.HistoryClip
import java.io.File

/**
 * The receiving side of "Send to …" (docs/protocol-send.md §8), the same on Windows and Android:
 * which History entries arrived, what goes on the clipboard and the toast words. Each app writes
 * the [Plan] with the clipboard path its History "Copy" uses (marked as its own write, so the
 * clipboard watcher does not record it again) and words the toast with its own `t` / `f`.
 */
object SentItems {
    /** What to put on the clipboard. */
    sealed interface Plan {
        /** Only text items: their texts joined with a newline (a single link stays a link). */
        data class Text(val text: String, val isLink: Boolean) : Plan
        /** Exactly one picture and nothing else: its image data and its file. */
        data class Picture(val path: String, val name: String, val mime: String?, val clipId: String) : Plan
        /** Everything else: all the files (text items are left out; they are in History). */
        data class Files(val files: List<FileRef>) : Plan
        /** Nothing could be put there (the files are gone). */
        data object Nothing : Plan
    }

    data class FileRef(val path: String, val name: String, val mime: String?, val clipId: String)

    /** The arrived clips in the event's order (oldest first); ids no longer in History are skipped. */
    suspend fun load(core: FaveCore, clipIds: List<String>): List<HistoryClip> {
        val all = runCatching { core.history("") }.getOrDefault(emptyList()).associateBy { it.id }
        return clipIds.mapNotNull { all[it] }
    }

    /** The §8 clipboard rule. Files come from [FaveCore.clipContent] (the same as History's Copy). */
    suspend fun plan(core: FaveCore, clips: List<HistoryClip>): Plan {
        if (clips.isEmpty()) return Plan.Nothing
        if (clips.all { it.kind.isTextual }) {
            val texts = clips.map { c -> (runCatching { core.clipContent(c.id) }.getOrNull() as? ClipContent.Text)?.text ?: c.text }
            return Plan.Text(texts.joinToString("\n"), clips.size == 1 && clips[0].kind == FavoriteKind.LINK)
        }
        val files = clips.filter { !it.kind.isTextual }.mapNotNull { c ->
            val p = (runCatching { core.clipContent(c.id) }.getOrNull() as? ClipContent.File)?.path ?: return@mapNotNull null
            if (!File(p).isFile) null else FileRef(p, c.text, c.mime, c.id)
        }
        if (clips.size == 1 && clips[0].kind == FavoriteKind.IMAGE && files.size == 1) return Plan.Picture(files[0].path, files[0].name, files[0].mime, files[0].clipId)
        return if (files.isEmpty()) Plan.Nothing else Plan.Files(files)
    }

    /** "Photo", "Video", "File", "Text" or "Link" (English source; the app translates it). */
    fun kindWord(kind: FavoriteKind): String = when (kind) {
        FavoriteKind.IMAGE -> "Photo"
        FavoriteKind.VIDEO -> "Video"
        FavoriteKind.LINK -> "Link"
        FavoriteKind.TEXT, FavoriteKind.CODE -> "Text"
        else -> "File"
    }

    const val ONE_COPIED = "%1\$@ from %2\$@ · copied, ready to paste"
    const val MANY_COPIED = "%1\$lld items from %2\$@ · copied, ready to paste"
    const val ONE_IN_HISTORY = "%1\$@ from %2\$@ is in History"
    const val MANY_IN_HISTORY = "%1\$lld items from %2\$@ are in History"

    /**
     * The toast: one item names its kind, several their count; "copied" only when something was
     * put on the clipboard. [t] translates a key, [f] formats a key with arguments.
     */
    fun toast(clips: List<HistoryClip>, count: Int, fromName: String, copied: Boolean, t: (String) -> String, f: (String, Array<Any>) -> String): String {
        val n = maxOf(count, clips.size)
        return if (n == 1) {
            val word = t(kindWord(clips.firstOrNull()?.kind ?: FavoriteKind.FILE))
            f(if (copied) ONE_COPIED else ONE_IN_HISTORY, arrayOf(word, fromName))
        } else f(if (copied) MANY_COPIED else MANY_IN_HISTORY, arrayOf(n, fromName))
    }
}
