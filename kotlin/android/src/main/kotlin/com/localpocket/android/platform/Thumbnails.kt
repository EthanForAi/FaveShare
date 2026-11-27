package com.localpocket.android.platform

import android.graphics.Bitmap
import android.graphics.ImageDecoder
import android.graphics.pdf.PdfRenderer
import android.media.MediaMetadataRetriever
import android.os.Build
import android.os.ParcelFileDescriptor
import android.graphics.BitmapFactory
import android.graphics.Color
import com.localpocket.core.FavoriteKind
import java.io.ByteArrayOutputStream
import java.io.File

/** Draws a preview bitmap of a file (≤ max px on the long side), or null. */
interface ThumbnailRenderer {
    fun render(path: String, kind: FavoriteKind, mime: String?, maxPx: Int): Bitmap?
}

object ThumbnailMath {
    const val MAX_PX = 512

    /** Scaled size keeping the aspect ratio so the long side is at most [max]; never upscales. */
    fun fit(w: Int, h: Int, max: Int = MAX_PX): Pair<Int, Int> {
        if (w <= 0 || h <= 0) return 0 to 0
        if (w <= max && h <= max) return w to h
        val k = max.toDouble() / maxOf(w, h)
        return maxOf(1, Math.round(w * k).toInt()) to maxOf(1, Math.round(h * k).toInt())
    }

    /** JPEG bytes at [quality], stepping quality down until it fits [limit] bytes (core clip thumbs ≤ 24 KB). */
    fun jpeg(b: Bitmap, quality: Int = 80, limit: Int = Int.MAX_VALUE): ByteArray {
        var q = quality
        while (true) {
            val out = ByteArrayOutputStream()
            b.compress(Bitmap.CompressFormat.JPEG, q, out)
            if (out.size() <= limit || q <= 30) return out.toByteArray()
            q -= 15
        }
    }
}

/** ImageDecoder for images, MediaMetadataRetriever for videos, PdfRenderer for PDFs. */
class AndroidThumbnailRenderer : ThumbnailRenderer {
    override fun render(path: String, kind: FavoriteKind, mime: String?, maxPx: Int): Bitmap? = runCatching {
        val isPdf = mime == "application/pdf" || path.endsWith(".pdf", true)
        when {
            kind == FavoriteKind.IMAGE || mime?.startsWith("image/") == true -> image(path, maxPx)
            kind == FavoriteKind.VIDEO || mime?.startsWith("video/") == true -> video(path, maxPx)
            isPdf -> pdf(path, maxPx)
            else -> null
        }
    }.getOrNull()

    private fun image(path: String, max: Int): Bitmap? {
        if (Build.VERSION.SDK_INT >= 28) {
            return ImageDecoder.decodeBitmap(ImageDecoder.createSource(File(path))) { d, info, _ ->
                val (w, h) = ThumbnailMath.fit(info.size.width, info.size.height, max)
                d.setTargetSize(w, h)
                d.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
            }
        }
        val o = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(path, o)
        var s = 1
        while (o.outWidth / (s * 2) >= max || o.outHeight / (s * 2) >= max) s *= 2
        val b = BitmapFactory.decodeFile(path, BitmapFactory.Options().apply { inSampleSize = s }) ?: return null
        return scale(b, max)
    }

    private fun video(path: String, max: Int): Bitmap? {
        val r = MediaMetadataRetriever()
        try {
            r.setDataSource(path)
            val f = if (Build.VERSION.SDK_INT >= 27) r.getScaledFrameAtTime(1_000_000, MediaMetadataRetriever.OPTION_CLOSEST_SYNC, max, max)
            else r.getFrameAtTime(1_000_000)
            return f?.let { scale(it, max) }
        } finally { r.release() }
    }

    private fun pdf(path: String, max: Int): Bitmap? {
        ParcelFileDescriptor.open(File(path), ParcelFileDescriptor.MODE_READ_ONLY).use { fd ->
            PdfRenderer(fd).use { pr ->
                if (pr.pageCount == 0) return null
                pr.openPage(0).use { p ->
                    val (w, h) = ThumbnailMath.fit(p.width * 2, p.height * 2, max)
                    val b = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
                    b.eraseColor(Color.WHITE)
                    p.render(b, null, null, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
                    return b
                }
            }
        }
    }

    private fun scale(b: Bitmap, max: Int): Bitmap {
        val (w, h) = ThumbnailMath.fit(b.width, b.height, max)
        return if (w == b.width && h == b.height) b else Bitmap.createScaledBitmap(b, w, h, true)
    }
}
