package com.localpocket.android.model

import com.localpocket.core.ClipContent
import com.localpocket.core.DesktopClip
import com.localpocket.core.DesktopClipAction
import com.localpocket.core.FaveCore
import com.localpocket.core.FavoriteKind
import com.localpocket.shared.state.SentItems
import java.io.File

/**
 * What to put on the clipboard for a clip just copied on one of my computers (the core picks it,
 * [FaveCore.desktopClipForClipboard]). Uses "Send to …"'s [SentItems.Plan], so the same writer
 * (History's Copy path, marked as our own write) puts it there. Null when nothing can be written
 * now (still downloading, too big, or the file is gone).
 */
object DesktopClipboard {
    /**
     * How long after opening the app a clip that arrives (or finishes downloading) still goes on the clipboard.
     * Null: the whole time the app is open, so a copy made on the computer while FaveShare is on screen lands too.
     */
    val WINDOW_MS: Long? = null

    suspend fun plan(core: FaveCore, d: DesktopClip): SentItems.Plan? = when (val a = d.action) {
        DesktopClipAction.Text -> {
            val text = (runCatching { core.clipContent(d.clip.id) }.getOrNull() as? ClipContent.Text)?.text ?: d.clip.text
            SentItems.Plan.Text(text, d.clip.kind == FavoriteKind.LINK)
        }
        is DesktopClipAction.Ready -> {
            if (!File(a.path).isFile) null
            else {
                val name = d.clip.text.takeIf { it.isNotBlank() } ?: File(a.path).name
                if (d.clip.kind == FavoriteKind.IMAGE) SentItems.Plan.Picture(a.path, name, d.clip.mime, d.clip.id)
                else SentItems.Plan.Files(listOf(SentItems.FileRef(a.path, name, d.clip.mime, d.clip.id)))
            }
        }
        DesktopClipAction.Downloading, DesktopClipAction.TooBig -> null
    }

    /** For the activity log: kind and size only (never the text or file name). */
    fun logDescription(d: DesktopClip): String {
        val action = when (d.action) {
            DesktopClipAction.Text -> "text"; is DesktopClipAction.Ready -> "ready"
            DesktopClipAction.Downloading -> "downloading"; DesktopClipAction.TooBig -> "too_big"
        }
        return "clip=${d.clip.id.take(8)} kind=${d.clip.kind.name.lowercase()} bytes=${d.clip.byteSize ?: d.clip.text.length} → $action"
    }
}
