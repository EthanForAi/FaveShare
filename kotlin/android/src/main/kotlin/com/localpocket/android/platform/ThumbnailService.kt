package com.localpocket.android.platform

import com.localpocket.core.FavoriteKind
import com.localpocket.core.RustFaveCore
import com.localpocket.core.ffi.FfiFavoriteKind
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/**
 * ThumbnailService.swift for Android: ~512 px JPEGs for files saved on this device (the core's
 * thumbnail jobs), stored with setThumbnail so they sync like any asset. Run after imports and at start.
 */
class ThumbnailService(private val core: RustFaveCore, private val scope: CoroutineScope, private val renderer: ThumbnailRenderer = AndroidThumbnailRenderer()) {
    private val lock = Mutex()

    fun backfill(limit: Int = 200) {
        scope.launch(Dispatchers.Default) { runOnce(limit) }
    }

    /** Makes every pending thumbnail; returns how many were stored. */
    suspend fun runOnce(limit: Int = 200): Int = lock.withLock {
        val jobs = runCatching { core.node.thumbnailJobs(limit.toUInt()) }.getOrDefault(emptyList())
        var n = 0
        for (j in jobs) {
            val kind = when (j.kind) { FfiFavoriteKind.IMAGE -> FavoriteKind.IMAGE; FfiFavoriteKind.VIDEO -> FavoriteKind.VIDEO; else -> FavoriteKind.FILE }
            val bmp = renderer.render(j.filePath, kind, j.mime, ThumbnailMath.MAX_PX) ?: continue
            val ok = runCatching { core.node.setThumbnail(j.favoriteId, ThumbnailMath.jpeg(bmp)) }.isSuccess
            if (ok) n++
        }
        n
    }
}
