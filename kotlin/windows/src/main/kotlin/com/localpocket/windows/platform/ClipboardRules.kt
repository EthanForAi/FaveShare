package com.localpocket.windows.platform

import com.localpocket.core.NewClip
import java.awt.image.BufferedImage
import java.io.ByteArrayOutputStream
import java.io.File
import java.net.URI
import java.nio.ByteBuffer
import java.nio.ByteOrder
import javax.imageio.ImageIO

/** Clipboard format names as the Windows clipboard reports them (standard ids get their CF_ names). */
object ClipFormats {
    const val TEXT = "CF_UNICODETEXT"
    const val HDROP = "CF_HDROP"
    const val DIB = "CF_DIB"
    const val DIBV5 = "CF_DIBV5"
    const val PNG = "PNG"
    const val HTML = "HTML Format"
    const val RTF = "Rich Text Format"
    /** Marker on everything FaveShare writes, so the monitor ignores its own copies. */
    const val OWN_WRITE = "FaveShare.OwnWrite"
    /** Also on FaveShare's writes of a batch of received files (docs/batch-clipboard.md). */
    const val OWN_BATCH = "FaveShare.Batch"
    /** Password managers / "don't record me" markers (Windows clipboard history conventions). */
    const val EXCLUDE_MONITOR = "ExcludeClipboardContentFromMonitorProcessing"
    const val CAN_INCLUDE_IN_HISTORY = "CanIncludeInClipboardHistory"
    const val VIEWER_IGNORE = "Clipboard Viewer Ignore"
    const val PREFERRED_DROP_EFFECT = "Preferred DropEffect"

    const val CF_UNICODETEXT = 13
    const val CF_HDROP = 15
    const val CF_DIB = 8
    const val CF_DIBV5 = 17

    /** Names of the predefined formats this app cares about (registered formats report their own names). */
    fun standardName(id: Int): String? = when (id) {
        CF_UNICODETEXT -> TEXT
        CF_HDROP -> HDROP
        CF_DIB -> DIB
        CF_DIBV5 -> DIBV5
        else -> null
    }
}

/** One clipboard change as read by a [ClipboardSource]. Data is read lazily, only when the rules ask. */
interface ClipboardSnapshot {
    val formats: Set<String>
    /** A DWORD-valued format (`CanIncludeInClipboardHistory`), or null when absent. */
    fun dword(format: String): Int?
    fun text(): String?
    fun files(): List<String>?
    fun png(): ByteArray?
    fun dib(): ByteArray?
    /** Process name of the clipboard owner ("chrome.exe"), when known. */
    val ownerProcess: String?
}

/**
 * What to record from a clipboard change (the Windows side of the Mac's ClipboardReader):
 * marker checks first (no content read), then type priority files → image → text, text
 * classified as link / code / text. Pure functions over a [ClipboardSnapshot], so tests use fakes.
 */
object ClipboardRules {
    enum class Skip { OWN_WRITE, EXCLUDED, CONCEALED, EMPTY, EXCLUDED_APP }

    sealed interface Captured {
        data class Files(val paths: List<String>) : Captured
        class Image(val bytes: ByteArray, val mime: String) : Captured
        data class Link(val text: String) : Captured
        data class Code(val text: String) : Captured
        data class Text(val text: String) : Captured
    }

    /**
     * Why a change is not recorded, from its markers only:
     * - our own write (always);
     * - `ExcludeClipboardContentFromMonitorProcessing` (the copying app asked monitors to ignore it: always);
     * - `CanIncludeInClipboardHistory` = 0 or `Clipboard Viewer Ignore` (password managers: when [skipConcealed]);
     * - an app in [excludedApps] (process names, case-insensitive);
     * - nothing on the clipboard.
     */
    fun skipReason(s: ClipboardSnapshot, skipConcealed: Boolean, excludedApps: List<String> = emptyList()): Skip? {
        val f = s.formats
        if (f.isEmpty()) return Skip.EMPTY
        if (ClipFormats.OWN_WRITE in f) return Skip.OWN_WRITE
        if (ClipFormats.EXCLUDE_MONITOR in f) return Skip.EXCLUDED
        if (skipConcealed) {
            if (ClipFormats.VIEWER_IGNORE in f) return Skip.CONCEALED
            if (ClipFormats.CAN_INCLUDE_IN_HISTORY in f && s.dword(ClipFormats.CAN_INCLUDE_IN_HISTORY) == 0) return Skip.CONCEALED
        }
        val owner = s.ownerProcess
        if (owner != null && excludedApps.any { it.equals(owner, ignoreCase = true) }) return Skip.EXCLUDED_APP
        return null
    }

    /** Reads in priority order; null when there is nothing worth keeping. */
    fun read(s: ClipboardSnapshot): Captured? {
        val f = s.formats
        if (ClipFormats.HDROP in f) {
            val files = s.files()
            if (!files.isNullOrEmpty()) return Captured.Files(files)
        }
        val plain = if (ClipFormats.TEXT in f) s.text() else null
        val hasPlain = !plain.isNullOrBlank()
        val rich = ClipFormats.HTML in f || ClipFormats.RTF in f
        // Images without a file (screenshots, "Copy image"). Rich text that also carries a picture
        // rendering (Office) is treated as text, as on the Mac.
        if (!(hasPlain && rich)) {
            if (ClipFormats.PNG in f) s.png()?.takeIf { it.isNotEmpty() }?.let { return Captured.Image(it, "image/png") }
            val dib = when {
                ClipFormats.DIBV5 in f -> s.dib()
                ClipFormats.DIB in f -> s.dib()
                else -> null
            }
            if (dib != null) Dib.toPng(dib)?.let { return Captured.Image(it, "image/png") }
        }
        return plain?.let { classify(it) }
    }

    /** Link, code or plain text. Whitespace-only text is dropped. */
    fun classify(string: String): Captured? {
        val trimmed = string.trim()
        if (trimmed.isEmpty()) return null
        if (isLink(trimmed)) return Captured.Link(trimmed)
        if (looksLikeCode(string)) return Captured.Code(string)
        return Captured.Text(string)
    }

    /** A single web/mail address with nothing else around it. */
    fun isLink(s: String): Boolean {
        if (s.any { it.isWhitespace() }) return false
        val uri = runCatching { URI(s) }.getOrNull() ?: return false
        return when (uri.scheme?.lowercase()) {
            "http", "https", "ftp" -> !uri.host.isNullOrEmpty()
            "mailto" -> s.length > 7
            else -> false
        }
    }

    private val commandPrefixes = listOf("git ", "npm ", "npx ", "yarn ", "pnpm ", "cd ", "ls ", "ssh ", "scp ", "sudo ", "brew ", "docker ",
        "kubectl ", "curl ", "wget ", "python ", "python3 ", "pip ", "cargo ", "swift ", "xcodebuild ",
        "make ", "chmod ", "export ", "echo ", "rm ", "mkdir ", "cp ", "mv ", "$ ", "# ", "./",
        // Windows shells
        "dir ", "copy ", "del ", "set ", "winget ", "choco ", "powershell ", "pwsh ", "cmd ", "> ", "ps> ")
    private val codeTokens = listOf("&&", "||", "=>", "->", "::", "();", "{", "}", "</", "/>", "==", "!=", "+=", "#include", "import ",
        "func ", "def ", "fn ", "let ", "const ", "var ", "class ", "return ", "public ", "private ", "SELECT ", "#!/")

    /** Heuristic: shell commands and source code (a wrong guess only changes the icon). Same rules as the Mac. */
    fun looksLikeCode(s: String): Boolean {
        val trimmed = s.trim()
        if (trimmed.isEmpty() || trimmed.length >= 20_000) return false
        val lines = trimmed.split('\n', '\r').filter { it.isNotEmpty() }
        val first = lines.firstOrNull() ?: ""
        val lower = first.lowercase()
        if (lines.size <= 3 && commandPrefixes.any { lower.startsWith(it) }) return true
        var score = 0
        for (t in codeTokens) if (trimmed.contains(t)) score++
        if (lines.size > 1) {
            val semi = lines.count { it.endsWith(";") || it.endsWith("{") || it.endsWith("}") }
            if (semi * 3 >= lines.size) score += 2
            val indented = lines.count { it.startsWith("    ") || it.startsWith("\t") }
            if (indented * 3 >= lines.size) score += 1
        }
        val symbols = trimmed.count { it in "{}[]();=<>&|\$_/\\*" }
        if (symbols.toDouble() / maxOf(trimmed.length, 1) > 0.08) score += 1
        return score >= 2
    }

    private val imageExtensions = setOf("png", "jpg", "jpeg", "gif", "bmp", "webp", "heic", "tif", "tiff")
    const val TEMP_IMAGE_LIMIT = 50L * 1024 * 1024

    /**
     * True for an image file in a temporary place (chat apps copy pictures as a file in their own
     * temp/cache folder, which is cleaned soon): History keeps a temporary copy of it instead of a
     * reference that would break (the Mac's TemporaryImages rule).
     */
    fun isTemporaryImage(path: String, tempDirs: List<String>): Boolean {
        val ext = path.substringAfterLast('.', "").lowercase()
        if (ext !in imageExtensions) return false
        val p = path.replace('\\', '/').lowercase()
        return tempDirs.any { d -> d.isNotBlank() && p.startsWith(d.replace('\\', '/').lowercase().trimEnd('/') + "/") } ||
            listOf("/appdata/local/temp/", "/inetcache/", "/cache/").any { p.contains(it) }
    }

    fun mimeFor(path: String): String = when (path.substringAfterLast('.', "").lowercase()) {
        "png" -> "image/png"; "jpg", "jpeg" -> "image/jpeg"; "gif" -> "image/gif"; "bmp" -> "image/bmp"
        "webp" -> "image/webp"; "heic" -> "image/heic"; "tif", "tiff" -> "image/tiff"; else -> "application/octet-stream"
    }

    /**
     * A capture → History clips (at most 20 files per copy, like the Mac). Files are kept as full
     * references (the direct-download Mac build's rule); temporary images become temporary copies.
     */
    fun clips(c: Captured, sourceApp: String?, tempDirs: List<String> = defaultTempDirs()): List<NewClip> = when (c) {
        is Captured.Files -> c.paths.take(20).map { p ->
            val f = File(p)
            if (isTemporaryImage(p, tempDirs) && f.isFile && f.length() in 1..TEMP_IMAGE_LIMIT) {
                NewClip(NewClip.Content.ImageData(f.readBytes(), mimeFor(p)), sourceApp)
            } else NewClip(NewClip.Content.File(p, nameOnly = false), sourceApp)
        }
        is Captured.Image -> listOf(NewClip(NewClip.Content.ImageData(c.bytes, c.mime), sourceApp))
        is Captured.Link -> listOf(NewClip(NewClip.Content.Link(c.text), sourceApp))
        is Captured.Code -> listOf(NewClip(NewClip.Content.Code(c.text), sourceApp))
        is Captured.Text -> listOf(NewClip(NewClip.Content.Text(c.text), sourceApp))
    }

    fun defaultTempDirs(): List<String> = listOfNotNull(System.getenv("TEMP"), System.getenv("TMP"), System.getProperty("java.io.tmpdir"))

    /** "chrome.exe" → "Chrome"; "WINWORD.EXE" → "Winword". Shown as the History source app. */
    fun appDisplayName(process: String?): String? {
        val base = process?.substringAfterLast('\\')?.substringAfterLast('/')?.removeSuffix(".exe")?.removeSuffix(".EXE")?.trim()
        if (base.isNullOrEmpty()) return null
        return base.lowercase().replaceFirstChar { it.uppercase() }
    }
}

/** CF_HDROP payloads: `DROPFILES` header + UTF-16 paths, each NUL-terminated, list double-NUL-terminated. */
object DropFiles {
    private const val HEADER = 20

    fun build(paths: List<String>): ByteArray {
        val body = StringBuilder()
        for (p in paths) body.append(p).append('\u0000')
        body.append('\u0000')
        val chars = body.toString().toByteArray(Charsets.UTF_16LE)
        val buf = ByteBuffer.allocate(HEADER + chars.size).order(ByteOrder.LITTLE_ENDIAN)
        buf.putInt(HEADER) // pFiles
        buf.putInt(0); buf.putInt(0) // pt
        buf.putInt(0) // fNC
        buf.putInt(1) // fWide
        buf.put(chars)
        return buf.array()
    }

    fun parse(bytes: ByteArray): List<String> {
        if (bytes.size < HEADER) return emptyList()
        val b = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN)
        val offset = b.getInt(0)
        val wide = b.getInt(16) != 0
        if (offset < 0 || offset >= bytes.size) return emptyList()
        val text = if (wide) String(bytes, offset, bytes.size - offset, Charsets.UTF_16LE) else String(bytes, offset, bytes.size - offset, Charsets.ISO_8859_1)
        return text.split('\u0000').takeWhile { it.isNotEmpty() }
    }
}

/** Device-independent bitmaps (CF_DIB / CF_DIBV5) ↔ images. */
object Dib {
    /** Decodes 24/32-bit (BI_RGB or BI_BITFIELDS) and 8-bit palette DIBs, top-down or bottom-up. */
    fun toImage(bytes: ByteArray): BufferedImage? {
        if (bytes.size < 40) return null
        val b = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN)
        val headerSize = b.getInt(0)
        val width = b.getInt(4)
        val rawHeight = b.getInt(8)
        val bpp = b.getShort(14).toInt()
        val compression = b.getInt(16)
        val clrUsed = b.getInt(32)
        if (width <= 0 || rawHeight == 0 || width > 20_000 || kotlin.math.abs(rawHeight) > 20_000) return null
        if (compression != 0 && compression != 3) return null
        val height = kotlin.math.abs(rawHeight)
        val bottomUp = rawHeight > 0
        var masks = intArrayOf(0x00FF0000, 0x0000FF00, 0x000000FF, 0xFF000000.toInt())
        var offset = headerSize
        if (compression == 3) {
            if (headerSize == 40) {
                if (bytes.size < 52) return null
                masks = intArrayOf(b.getInt(40), b.getInt(44), b.getInt(48), 0)
                offset += 12
            } else if (headerSize >= 56) {
                masks = intArrayOf(b.getInt(40), b.getInt(44), b.getInt(48), b.getInt(52))
            }
        }
        val paletteCount = if (bpp <= 8) (if (clrUsed > 0) clrUsed else 1 shl bpp) else 0
        val palette = IntArray(paletteCount) { i ->
            val p = offset + i * 4
            if (p + 3 >= bytes.size) 0 else (0xFF shl 24) or ((bytes[p + 2].toInt() and 0xff) shl 16) or ((bytes[p + 1].toInt() and 0xff) shl 8) or (bytes[p].toInt() and 0xff)
        }
        offset += paletteCount * 4
        val stride = ((width * bpp + 31) / 32) * 4
        if (bpp !in listOf(8, 24, 32)) return null
        if (offset.toLong() + stride.toLong() * height > bytes.size) return null
        val img = BufferedImage(width, height, BufferedImage.TYPE_INT_ARGB)
        var anyAlpha = false
        val argb = IntArray(width * height)
        for (y in 0 until height) {
            val row = offset + (if (bottomUp) height - 1 - y else y) * stride
            for (x in 0 until width) {
                val px = when (bpp) {
                    32 -> {
                        val v = b.getInt(row + x * 4)
                        val r = extract(v, masks[0]); val g = extract(v, masks[1]); val bl = extract(v, masks[2])
                        val a = if (masks[3] != 0) extract(v, masks[3]) else ((v ushr 24) and 0xff)
                        if (a != 0) anyAlpha = true
                        (a shl 24) or (r shl 16) or (g shl 8) or bl
                    }
                    24 -> {
                        val p = row + x * 3
                        (0xFF shl 24) or ((bytes[p + 2].toInt() and 0xff) shl 16) or ((bytes[p + 1].toInt() and 0xff) shl 8) or (bytes[p].toInt() and 0xff)
                    }
                    else -> palette.getOrElse(bytes[row + x].toInt() and 0xff) { 0 }
                }
                argb[y * width + x] = px
            }
        }
        // Many apps leave the alpha byte of 32-bit DIBs at 0: then the picture is opaque.
        if (bpp == 32 && !anyAlpha) for (i in argb.indices) argb[i] = argb[i] or (0xFF shl 24)
        img.setRGB(0, 0, width, height, argb, 0, width)
        return img
    }

    private fun extract(v: Int, mask: Int): Int {
        if (mask == 0) return 0
        val shift = Integer.numberOfTrailingZeros(mask)
        val bits = Integer.bitCount(mask)
        val raw = (v and mask) ushr shift
        return if (bits >= 8) raw ushr (bits - 8) else (raw * 255) / ((1 shl bits) - 1)
    }

    fun toPng(bytes: ByteArray): ByteArray? = toImage(bytes)?.let { png(it) }

    fun png(img: BufferedImage): ByteArray = ByteArrayOutputStream().also { ImageIO.write(img, "png", it) }.toByteArray()

    /** A 32-bit bottom-up BI_RGB DIB (what Windows apps paste most reliably). */
    fun fromImage(img: BufferedImage): ByteArray {
        val w = img.width; val h = img.height
        val buf = ByteBuffer.allocate(40 + w * h * 4).order(ByteOrder.LITTLE_ENDIAN)
        buf.putInt(40); buf.putInt(w); buf.putInt(h); buf.putShort(1); buf.putShort(32); buf.putInt(0)
        buf.putInt(w * h * 4); buf.putInt(2835); buf.putInt(2835); buf.putInt(0); buf.putInt(0)
        for (y in h - 1 downTo 0) for (x in 0 until w) {
            val p = img.getRGB(x, y)
            buf.put((p and 0xff).toByte()); buf.put(((p shr 8) and 0xff).toByte()); buf.put(((p shr 16) and 0xff).toByte()); buf.put(((p ushr 24) and 0xff).toByte())
        }
        return buf.array()
    }
}
