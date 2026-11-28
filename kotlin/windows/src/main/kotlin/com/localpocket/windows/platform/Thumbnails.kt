package com.localpocket.windows.platform

import com.localpocket.core.FavoriteKind
import com.localpocket.core.RustFaveCore
import com.localpocket.core.ffi.FfiFavoriteKind
import com.sun.jna.Memory
import com.sun.jna.Native
import com.sun.jna.Pointer
import com.sun.jna.WString
import com.sun.jna.platform.win32.Guid
import com.sun.jna.platform.win32.Ole32
import com.sun.jna.platform.win32.WinDef
import com.sun.jna.platform.win32.WinNT
import com.sun.jna.ptr.PointerByReference
import com.sun.jna.win32.StdCallLibrary
import com.sun.jna.win32.W32APIOptions
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import java.awt.RenderingHints
import java.awt.image.BufferedImage
import java.io.ByteArrayOutputStream
import java.io.File
import javax.imageio.IIOImage
import javax.imageio.ImageIO
import javax.imageio.ImageWriteParam

/** Makes a preview image for a file; null when it can't (then the type icon shows). */
interface ThumbnailMaker {
    fun image(file: File, kind: FavoriteKind, maxPixel: Int): BufferedImage?
}

object ImageScale {
    /** Scales [img] so its longer side is at most [max] (never up), on a white-free ARGB canvas. */
    fun fit(img: BufferedImage, max: Int): BufferedImage {
        val w = img.width; val h = img.height
        val s = minOf(1.0, max.toDouble() / maxOf(w, h))
        val nw = maxOf(1, (w * s).toInt()); val nh = maxOf(1, (h * s).toInt())
        if (nw == w && nh == h && img.type == BufferedImage.TYPE_INT_RGB) return img
        val out = BufferedImage(nw, nh, BufferedImage.TYPE_INT_RGB)
        val g = out.createGraphics()
        g.setRenderingHint(RenderingHints.KEY_INTERPOLATION, RenderingHints.VALUE_INTERPOLATION_BILINEAR)
        g.setRenderingHint(RenderingHints.KEY_RENDERING, RenderingHints.VALUE_RENDER_QUALITY)
        g.color = java.awt.Color.WHITE
        g.fillRect(0, 0, nw, nh)
        g.drawImage(img, 0, 0, nw, nh, null)
        g.dispose()
        return out
    }

    /** JPEG bytes, lowering quality until they fit [maxBytes] (History clip previews must stay ≤ 24 KB). */
    fun jpeg(img: BufferedImage, maxBytes: Int = Int.MAX_VALUE): ByteArray {
        var q = 0.85f
        while (true) {
            val out = ByteArrayOutputStream()
            val writer = ImageIO.getImageWritersByFormatName("jpeg").next()
            ImageIO.createImageOutputStream(out).use { ios ->
                writer.output = ios
                val p = writer.defaultWriteParam.apply { compressionMode = ImageWriteParam.MODE_EXPLICIT; compressionQuality = q }
                writer.write(null, IIOImage(img, null, null), p)
                writer.dispose()
            }
            val b = out.toByteArray()
            if (b.size <= maxBytes || q <= 0.3f) return b
            q -= 0.15f
        }
    }
}

/** ImageIO for pictures (PNG, JPEG, GIF, BMP); anything else → null. Works everywhere. */
class ImageIoThumbnails : ThumbnailMaker {
    override fun image(file: File, kind: FavoriteKind, maxPixel: Int): BufferedImage? {
        if (kind != FavoriteKind.IMAGE) return null
        val img = runCatching { ImageIO.read(file) }.getOrNull() ?: return null
        return ImageScale.fit(img, maxPixel)
    }
}

/**
 * The Windows Shell's own thumbnail (IShellItemImageFactory::GetImage) for videos, PDFs and
 * Office documents — what File Explorer shows. COM through JNA vtable calls; Windows only.
 */
class ShellThumbnails : ThumbnailMaker {
    @Suppress("FunctionName")
    private interface Shell32X : StdCallLibrary {
        fun SHCreateItemFromParsingName(path: WString, bindCtx: Pointer?, riid: Guid.REFIID, out: PointerByReference): WinNT.HRESULT
        companion object { val I: Shell32X = Native.load("shell32", Shell32X::class.java, W32APIOptions.UNICODE_OPTIONS) }
    }

    @Suppress("FunctionName")
    private interface Gdi32X : StdCallLibrary {
        fun GetObjectW(h: Pointer, size: Int, out: Pointer): Int
        fun GetDIBits(hdc: Pointer, bmp: Pointer, start: Int, lines: Int, bits: Pointer, info: Pointer, usage: Int): Int
        fun CreateCompatibleDC(hdc: Pointer?): Pointer?
        fun DeleteDC(hdc: Pointer): Boolean
        fun DeleteObject(h: Pointer): Boolean
        companion object { val I: Gdi32X = Native.load("gdi32", Gdi32X::class.java, W32APIOptions.DEFAULT_OPTIONS) }
    }

    private val iidImageFactory = Guid.REFIID(Guid.IID("{bcc18b79-ba16-442f-80c4-8a59c30c463b}"))

    override fun image(file: File, kind: FavoriteKind, maxPixel: Int): BufferedImage? = runCatching {
        Ole32.INSTANCE.CoInitializeEx(null, Ole32.COINIT_APARTMENTTHREADED)
        val out = PointerByReference()
        val hr = Shell32X.I.SHCreateItemFromParsingName(WString(file.absolutePath), null, iidImageFactory, out)
        if (hr.toInt() != 0) return null
        val factory = out.value ?: return null
        try {
            val vtbl = factory.getPointer(0)
            val getImage = com.sun.jna.Function.getFunction(vtbl.getPointer(3L * Native.POINTER_SIZE), com.sun.jna.Function.ALT_CONVENTION)
            val size = (maxPixel.toLong() shl 32) or maxPixel.toLong() // SIZE {cx, cy} by value
            val hbmp = PointerByReference()
            // SIIGBF_RESIZETOFIT (0) | SIIGBF_BIGGERSIZEOK (1)
            val r = getImage.invokeInt(arrayOf(factory, size, 1, hbmp))
            if (r != 0 || hbmp.value == null) return null
            try { bitmapToImage(hbmp.value) } finally { Gdi32X.I.DeleteObject(hbmp.value) }
        } finally {
            com.sun.jna.Function.getFunction(factory.getPointer(0).getPointer(2L * Native.POINTER_SIZE), com.sun.jna.Function.ALT_CONVENTION).invokeInt(arrayOf(factory))
        }
    }.getOrNull()?.let { ImageScale.fit(it, maxPixel) }

    private fun bitmapToImage(hbmp: Pointer): BufferedImage? {
        val bm = Memory(32) // BITMAP: LONG type, width, height, widthBytes; WORD planes, bitsPixel; LPVOID bits
        if (Gdi32X.I.GetObjectW(hbmp, 32, bm) == 0) return null
        val w = bm.getInt(4); val h = bm.getInt(8)
        if (w <= 0 || h <= 0) return null
        val info = Memory(44)
        info.clear()
        info.setInt(0, 40); info.setInt(4, w); info.setInt(8, -h); info.setShort(12, 1); info.setShort(14, 32)
        val bits = Memory(w.toLong() * h * 4)
        val dc = Gdi32X.I.CreateCompatibleDC(null) ?: return null
        try {
            if (Gdi32X.I.GetDIBits(dc, hbmp, 0, h, bits, info, 0) == 0) return null
        } finally { Gdi32X.I.DeleteDC(dc) }
        val img = BufferedImage(w, h, BufferedImage.TYPE_INT_ARGB)
        val px = bits.getIntArray(0, w * h)
        val opaque = px.none { (it ushr 24) != 0 }
        if (opaque) for (i in px.indices) px[i] = px[i] or (0xFF shl 24)
        img.setRGB(0, 0, w, h, px, 0, w)
        return img
    }
}

/** ImageIO first, then the Shell on Windows. */
class PlatformThumbnails(private val makers: List<ThumbnailMaker> = if (Os.isWindows) listOf(ImageIoThumbnails(), ShellThumbnails()) else listOf(ImageIoThumbnails())) : ThumbnailMaker {
    override fun image(file: File, kind: FavoriteKind, maxPixel: Int): BufferedImage? =
        makers.firstNotNullOfOrNull { runCatching { it.image(file, kind, maxPixel) }.getOrNull() }
}

/**
 * Runs the core's thumbnail jobs (favorites created here whose file is local but have no
 * thumbnail): JPEG ≤ 512 px stored with `set_thumbnail`, which then syncs to the other devices
 * (the Apple ThumbnailService). Triggered after imports and on LibraryChanged; one run at a time.
 */
class ThumbnailJobs(private val core: RustFaveCore, private val maker: ThumbnailMaker, private val scope: CoroutineScope) {
    private val lock = Mutex()
    private val failed = HashSet<String>()
    private var pending: Job? = null

    fun kick() {
        if (pending?.isActive == true) return
        pending = scope.launch(Dispatchers.IO) { runOnce() }
    }

    /** Makes thumbnails for the current jobs; returns how many were stored. */
    suspend fun runOnce(limit: Int = 20): Int = lock.withLock {
        val jobs = runCatching { core.node.thumbnailJobs(limit.toUInt()) }.getOrDefault(emptyList())
        var made = 0
        for (j in jobs) {
            if (j.favoriteId in failed) continue
            val kind = when (j.kind) {
                FfiFavoriteKind.IMAGE -> FavoriteKind.IMAGE
                FfiFavoriteKind.VIDEO -> FavoriteKind.VIDEO
                else -> FavoriteKind.FILE
            }
            val img = maker.image(File(j.filePath), kind, 512)
            if (img == null) { failed.add(j.favoriteId); continue }
            val ok = runCatching { core.node.setThumbnail(j.favoriteId, ImageScale.jpeg(img)) }.isSuccess
            if (ok) made++ else failed.add(j.favoriteId)
        }
        made
    }
}

@Suppress("unused") private val keepTypes = listOf(WinDef.UINT::class)
