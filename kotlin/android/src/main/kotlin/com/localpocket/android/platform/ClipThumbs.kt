package com.localpocket.android.platform

import com.localpocket.core.ClipContent
import com.localpocket.core.FaveCore
import com.localpocket.core.FavoriteKind

/** Small previews (≤ 24 KB JPEG, 240 px) of image and file clips, sent with the clipboard offer. */
object ClipThumbs {
    const val PIXELS = 240
    const val MAX_BYTES = 24 * 1024

    suspend fun attach(core: FaveCore, clipId: String, renderer: ThumbnailRenderer = AndroidThumbnailRenderer()) {
        val c = runCatching { core.clipContent(clipId) }.getOrNull() as? ClipContent.File ?: return
        val clip = runCatching { core.history("").firstOrNull { it.id == clipId } }.getOrNull()
        val bmp = renderer.render(c.path, clip?.kind ?: FavoriteKind.IMAGE, clip?.mime, PIXELS) ?: return
        val jpeg = ThumbnailMath.jpeg(bmp, 70, MAX_BYTES)
        if (jpeg.size <= MAX_BYTES) runCatching { core.setClipThumbnail(clipId, jpeg) }
    }
}
