package com.localpocket.windows.platform

import com.localpocket.core.ActivityLog
import com.localpocket.core.NewClip
import com.localpocket.core.Settings
import com.sun.jna.Memory
import com.sun.jna.Native
import com.sun.jna.Pointer
import com.sun.jna.platform.win32.Kernel32
import com.sun.jna.platform.win32.Kernel32Util
import com.sun.jna.platform.win32.User32
import com.sun.jna.platform.win32.WinDef
import com.sun.jna.platform.win32.WinNT
import com.sun.jna.ptr.IntByReference
import com.sun.jna.win32.StdCallLibrary
import com.sun.jna.win32.W32APIOptions
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.awt.Image
import java.awt.Toolkit
import java.awt.datatransfer.Clipboard
import java.awt.datatransfer.DataFlavor
import java.awt.datatransfer.Transferable
import java.awt.datatransfer.UnsupportedFlavorException
import java.awt.image.BufferedImage
import java.io.ByteArrayInputStream
import java.io.File
import javax.imageio.ImageIO

/** Reads the system clipboard: a change counter and, on demand, a snapshot of the current content. */
interface ClipboardSource {
    /** Increases on every clipboard change (GetClipboardSequenceNumber on Windows). */
    fun sequence(): Long
    fun snapshot(): ClipboardSnapshot?
    /** True when the clipboard holds FaveShare's own write of a batch (checked without reading the content). */
    fun holdsOwnBatch(): Boolean
    /** True when the clipboard holds any of FaveShare's own writes (checked without reading the content). */
    fun holdsOwnWrite(): Boolean
}

/** What FaveShare puts on the clipboard (copy from Favorites, History, the quick panel). */
sealed interface ClipWrite {
    data class Text(val text: String) : ClipWrite
    data class Image(val png: ByteArray) : ClipWrite
    data class Files(val paths: List<String>) : ClipWrite
    /**
     * Marks the write as a batch of received files from the core, whose number the app reports itself
     * (`clipboardWritten`); every other write is a change that ends the batch (docs/batch-clipboard.md).
     */
    data object BatchMark : ClipWrite
}

interface ClipboardWriter {
    /** Writes everything at once (text, image and files can go together), marked as our own. False if nothing was written. */
    fun write(items: List<ClipWrite>): Boolean
    /** The clipboard's change number now (right after a write: the number of that write). */
    fun sequence(): Long
}

/**
 * History's clipboard watcher (design §4, the Mac's ClipboardMonitor): polls the sequence number
 * every 500 ms; reads content only when it changed, History is on, and the markers allow it;
 * records each qualifying clip through [record]. Reading and recording run off the UI thread.
 */
class ClipboardMonitor(
    private val source: ClipboardSource,
    private val settings: () -> Settings,
    private val record: suspend (NewClip) -> Unit,
    private val intervalMs: Long = 250, // sequence() is cheap; sooner on my phone
    private val tempDirs: List<String> = ClipboardRules.defaultTempDirs(),
    /**
     * Every sequence number the watcher notices except FaveShare's own writes of a batch, and the one
     * at start: the core uses it to know when a batch of files left the clipboard
     * (docs/batch-clipboard.md). Batch writes are left out so this never races the app's
     * `clipboardWritten` for the same number; FaveShare's other writes (a text, a favorite) end the
     * batch like any copy. Needs no read of the contents, so it runs while History is paused.
     */
    private val onChange: ((Long) -> Unit)? = null,
) {
    enum class Access { RUNNING, PAUSED, STOPPED }

    private val _access = MutableStateFlow(Access.STOPPED)
    val access: StateFlow<Access> = _access
    private var job: Job? = null
    private var last: Long = -1

    /**
     * When the watcher last noticed the clipboard change to something FaveShare did not write
     * (Unix ms), whether or not History recorded it (a password manager, an excluded app). The
     * start counts as such a change: what is there was copied before. 0 before [start]. A
     * phone's copy never replaces a change made here after it (`lp_store::phone_clip`).
     */
    @Volatile var lastForeignChangeMs: Long = 0
        private set

    /** Tests: the clock for [lastForeignChangeMs]. */
    var now: () -> Long = { System.currentTimeMillis() }

    fun start(scope: CoroutineScope) {
        if (job != null) return
        last = runCatching { source.sequence() }.getOrDefault(-1)
        lastForeignChangeMs = now()
        if (last >= 0) onChange?.invoke(last)
        ActivityLog.info("clip", "clipboard watching started")
        updateAccess()
        job = scope.launch(Dispatchers.IO) {
            while (isActive) {
                delay(intervalMs)
                runCatching { poll() }
            }
        }
    }

    fun stop() { if (job != null) ActivityLog.info("clip", "clipboard watching stopped"); job?.cancel(); job = null; _access.value = Access.STOPPED }

    fun updateAccess() {
        val a = if (settings().historyEnabled) Access.RUNNING else Access.PAUSED
        if (a != _access.value && job != null) ActivityLog.info("clip", "clipboard watching ${a.name.lowercase()}")
        _access.value = a
    }

    private val pollLock = kotlinx.coroutines.sync.Mutex()

    /**
     * Checks the clipboard now instead of waiting for the timer (before a phone's copy is put on
     * the clipboard, so a copy made here a moment ago counts). Does nothing before [start].
     */
    suspend fun checkNow() { if (job != null) runCatching { poll() } }

    /** One poll (public for tests): returns the clips recorded. One at a time (the timer and [checkNow]). */
    suspend fun poll(): List<NewClip> = pollLock.withLock { pollOnce() }

    private suspend fun pollOnce(): List<NewClip> {
        val seq = source.sequence()
        if (seq == last) return emptyList()
        last = seq
        if (!runCatching { source.holdsOwnWrite() }.getOrDefault(false)) lastForeignChangeMs = now()
        if (onChange != null && !runCatching { source.holdsOwnBatch() }.getOrDefault(false)) onChange.invoke(seq)
        updateAccess()
        if (_access.value != Access.RUNNING) return emptyList()
        return capture()
    }

    private suspend fun capture(): List<NewClip> {
        val s = settings()
        if (!s.historyEnabled) return emptyList()
        val snap = source.snapshot() ?: return emptyList()
        ClipboardRules.skipReason(snap, s.skipConcealed, s.excludedApps)?.let { ActivityLog.debug("clip", "clip skipped: $it"); return emptyList() }
        val captured = ClipboardRules.read(snap) ?: return emptyList()
        val clips = withContext(Dispatchers.IO) { ClipboardRules.clips(captured, ClipboardRules.appDisplayName(snap.ownerProcess), tempDirs) }
        for (c in clips) runCatching { record(c) }
        return clips
    }
}

// MARK: Windows

/** The user32 / kernel32 clipboard calls jna-platform does not map. */
@Suppress("FunctionName")
internal interface WinClip : StdCallLibrary {
    fun OpenClipboard(hwnd: WinDef.HWND?): Boolean
    fun CloseClipboard(): Boolean
    fun EmptyClipboard(): Boolean
    fun EnumClipboardFormats(format: Int): Int
    fun GetClipboardFormatNameW(format: Int, name: CharArray, max: Int): Int
    fun RegisterClipboardFormatW(name: String): Int
    fun GetClipboardData(format: Int): WinNT.HANDLE?
    fun SetClipboardData(format: Int, mem: WinNT.HANDLE?): WinNT.HANDLE?
    fun GetClipboardSequenceNumber(): Int
    fun GetClipboardOwner(): WinDef.HWND?
    fun IsClipboardFormatAvailable(format: Int): Boolean

    companion object { val U: WinClip = Native.load("user32", WinClip::class.java, W32APIOptions.UNICODE_OPTIONS) }
}

@Suppress("FunctionName")
internal interface WinGlobal : StdCallLibrary {
    fun GlobalAlloc(flags: Int, bytes: Long): WinNT.HANDLE?
    fun GlobalLock(mem: WinNT.HANDLE): Pointer?
    fun GlobalUnlock(mem: WinNT.HANDLE): Boolean
    fun GlobalSize(mem: WinNT.HANDLE): Long
    fun GlobalFree(mem: WinNT.HANDLE): WinNT.HANDLE?

    companion object { val K: WinGlobal = Native.load("kernel32", WinGlobal::class.java, W32APIOptions.DEFAULT_OPTIONS) }
}

/** The Windows clipboard through JNA. The clipboard is opened only for the moment of a read or write. */
class WindowsClipboard : ClipboardSource, ClipboardWriter {
    private val u = WinClip.U
    private val k = WinGlobal.K
    private val png by lazy { u.RegisterClipboardFormatW(ClipFormats.PNG) }
    private val own by lazy { u.RegisterClipboardFormatW(ClipFormats.OWN_WRITE) }
    private val ownBatch by lazy { u.RegisterClipboardFormatW(ClipFormats.OWN_BATCH) }
    private val dropEffect by lazy { u.RegisterClipboardFormatW(ClipFormats.PREFERRED_DROP_EFFECT) }

    override fun sequence(): Long = u.GetClipboardSequenceNumber().toLong() and 0xffffffffL

    override fun holdsOwnBatch(): Boolean = u.IsClipboardFormatAvailable(ownBatch)
    override fun holdsOwnWrite(): Boolean = u.IsClipboardFormatAvailable(own)

    private fun <T> open(block: () -> T): T? {
        // Another app may hold the clipboard for a moment: retry briefly.
        repeat(5) {
            if (u.OpenClipboard(null)) {
                try { return block() } finally { u.CloseClipboard() }
            }
            Thread.sleep(20)
        }
        return null
    }

    private fun bytes(format: Int): ByteArray? {
        val h = u.GetClipboardData(format) ?: return null
        val p = k.GlobalLock(h) ?: return null
        try {
            val size = k.GlobalSize(h)
            if (size <= 0 || size > 200L * 1024 * 1024) return null
            return p.getByteArray(0, size.toInt())
        } finally { k.GlobalUnlock(h) }
    }

    private fun formatName(id: Int): String? {
        ClipFormats.standardName(id)?.let { return it }
        if (id < 0xC000) return null
        val buf = CharArray(256)
        val n = u.GetClipboardFormatNameW(id, buf, buf.size)
        return if (n > 0) String(buf, 0, n) else null
    }

    override fun snapshot(): ClipboardSnapshot? = open {
        val ids = LinkedHashMap<String, Int>()
        var f = u.EnumClipboardFormats(0)
        while (f != 0) {
            formatName(f)?.let { ids.putIfAbsent(it, f) }
            f = u.EnumClipboardFormats(f)
        }
        // Read everything we might need while the clipboard is open (it may change right after).
        val text = ids[ClipFormats.TEXT]?.let { bytes(it) }?.let { String(it, Charsets.UTF_16LE).substringBefore('\u0000') }
        val files = ids[ClipFormats.HDROP]?.let { bytes(it) }?.let { DropFiles.parse(it) }
        val pngBytes = ids[ClipFormats.PNG]?.let { bytes(it) }
        val dibBytes = (ids[ClipFormats.DIBV5] ?: ids[ClipFormats.DIB])?.let { if (pngBytes == null) bytes(it) else null }
        val dwords = HashMap<String, Int?>()
        ids[ClipFormats.CAN_INCLUDE_IN_HISTORY]?.let { id ->
            dwords[ClipFormats.CAN_INCLUDE_IN_HISTORY] = bytes(id)?.takeIf { it.size >= 4 }?.let { b -> (b[0].toInt() and 0xff) or ((b[1].toInt() and 0xff) shl 8) or ((b[2].toInt() and 0xff) shl 16) or ((b[3].toInt() and 0xff) shl 24) }
        }
        val owner = ownerProcess()
        object : ClipboardSnapshot {
            override val formats: Set<String> = ids.keys
            override fun dword(format: String) = dwords[format]
            override fun text() = text
            override fun files() = files
            override fun png() = pngBytes
            override fun dib() = dibBytes
            override val ownerProcess: String? = owner
        }
    }

    private fun ownerProcess(): String? = runCatching {
        val hwnd = u.GetClipboardOwner() ?: return null
        val pid = IntByReference()
        User32.INSTANCE.GetWindowThreadProcessId(hwnd, pid)
        val h = Kernel32.INSTANCE.OpenProcess(0x1000 /* PROCESS_QUERY_LIMITED_INFORMATION */, false, pid.value) ?: return null
        try { Kernel32Util.QueryFullProcessImageName(h, 0).substringAfterLast('\\') } finally { Kernel32.INSTANCE.CloseHandle(h) }
    }.getOrNull()

    private fun global(data: ByteArray): WinNT.HANDLE? {
        val h = k.GlobalAlloc(0x0002 /* GMEM_MOVEABLE */, data.size.toLong()) ?: return null
        val p = k.GlobalLock(h) ?: run { k.GlobalFree(h); return null }
        p.write(0, data, 0, data.size)
        k.GlobalUnlock(h)
        return h
    }

    private fun set(format: Int, data: ByteArray) {
        val h = global(data) ?: return
        if (u.SetClipboardData(format, h) == null) k.GlobalFree(h)
    }

    override fun write(items: List<ClipWrite>): Boolean {
        if (items.isEmpty()) return false
        return open {
            u.EmptyClipboard()
            val texts = items.filterIsInstance<ClipWrite.Text>()
            if (texts.isNotEmpty()) set(ClipFormats.CF_UNICODETEXT, (texts.joinToString("\n") { it.text } + "\u0000").toByteArray(Charsets.UTF_16LE))
            val files = items.filterIsInstance<ClipWrite.Files>().flatMap { it.paths }
            if (files.isNotEmpty()) {
                set(ClipFormats.CF_HDROP, DropFiles.build(files))
                set(dropEffect, byteArrayOf(1, 0, 0, 0)) // DROPEFFECT_COPY
            }
            items.filterIsInstance<ClipWrite.Image>().firstOrNull()?.let { img ->
                set(png, img.png)
                ImageIO.read(ByteArrayInputStream(img.png))?.let { set(ClipFormats.CF_DIB, Dib.fromImage(it)) }
            }
            set(own, byteArrayOf(1))
            if (ClipWrite.BatchMark in items) set(ownBatch, byteArrayOf(1))
            true
        } ?: false
    }
}

// MARK: Mac dev / tests (AWT)

/**
 * AWT clipboard for dev runs on the Mac. AWT has no change counter, so [sequence] fingerprints the
 * content; the watcher is off on the Mac unless `-Dlp.clipboard=on` (reading the macOS pasteboard
 * repeatedly can raise its paste prompt). Our own writes carry a private flavor.
 */
class AwtClipboard(private val clipboard: Clipboard = Toolkit.getDefaultToolkit().systemClipboard) : ClipboardSource, ClipboardWriter {
    private val ownFlavor = DataFlavor("application/x-faveshare-own-write; class=java.lang.String", "FaveShare")
    private val batchFlavor = DataFlavor("application/x-faveshare-batch; class=java.lang.String", "FaveShare batch")

    override fun sequence(): Long = runCatching {
        val t = clipboard.getContents(null) ?: return 0
        val parts = StringBuilder()
        for (f in t.transferDataFlavors) parts.append(f.mimeType).append(';')
        if (t.isDataFlavorSupported(DataFlavor.stringFlavor)) parts.append(t.getTransferData(DataFlavor.stringFlavor))
        if (t.isDataFlavorSupported(DataFlavor.javaFileListFlavor)) parts.append(t.getTransferData(DataFlavor.javaFileListFlavor))
        parts.toString().hashCode().toLong()
    }.getOrDefault(0)

    override fun holdsOwnBatch(): Boolean = runCatching { clipboard.getContents(null)?.isDataFlavorSupported(batchFlavor) == true }.getOrDefault(false)
    override fun holdsOwnWrite(): Boolean = runCatching { clipboard.getContents(null)?.isDataFlavorSupported(ownFlavor) == true }.getOrDefault(false)

    override fun snapshot(): ClipboardSnapshot? = runCatching {
        val t = clipboard.getContents(null) ?: return null
        val formats = HashSet<String>()
        if (t.isDataFlavorSupported(ownFlavor)) formats.add(ClipFormats.OWN_WRITE)
        val files = if (t.isDataFlavorSupported(DataFlavor.javaFileListFlavor)) (t.getTransferData(DataFlavor.javaFileListFlavor) as? List<*>)?.mapNotNull { (it as? File)?.path } else null
        if (!files.isNullOrEmpty()) formats.add(ClipFormats.HDROP)
        val text = if (t.isDataFlavorSupported(DataFlavor.stringFlavor)) t.getTransferData(DataFlavor.stringFlavor) as? String else null
        if (text != null) formats.add(ClipFormats.TEXT)
        val image = if (t.isDataFlavorSupported(DataFlavor.imageFlavor)) t.getTransferData(DataFlavor.imageFlavor) as? Image else null
        val png = image?.let { Dib.png(toBuffered(it)) }
        if (png != null) formats.add(ClipFormats.PNG)
        if (t.transferDataFlavors.any { it.mimeType.startsWith("text/html") }) formats.add(ClipFormats.HTML)
        object : ClipboardSnapshot {
            override val formats = formats
            override fun dword(format: String): Int? = null
            override fun text() = text
            override fun files() = files
            override fun png() = png
            override fun dib(): ByteArray? = null
            override val ownerProcess: String? = null
        }
    }.getOrNull()

    override fun write(items: List<ClipWrite>): Boolean {
        if (items.isEmpty()) return false
        val text = items.filterIsInstance<ClipWrite.Text>().joinToString("\n") { it.text }.takeIf { it.isNotEmpty() }
        val files = items.filterIsInstance<ClipWrite.Files>().flatMap { it.paths }.map(::File)
        val image = items.filterIsInstance<ClipWrite.Image>().firstOrNull()?.let { ImageIO.read(ByteArrayInputStream(it.png)) }
        val flavors = buildList {
            add(ownFlavor)
            if (ClipWrite.BatchMark in items) add(batchFlavor)
            if (files.isNotEmpty()) add(DataFlavor.javaFileListFlavor)
            if (image != null) add(DataFlavor.imageFlavor)
            if (text != null || files.isNotEmpty()) add(DataFlavor.stringFlavor)
        }.toTypedArray()
        val t = object : Transferable {
            override fun getTransferDataFlavors() = flavors
            override fun isDataFlavorSupported(flavor: DataFlavor) = flavors.any { it == flavor }
            override fun getTransferData(flavor: DataFlavor): Any = when (flavor) {
                ownFlavor, batchFlavor -> "1"
                DataFlavor.javaFileListFlavor -> files
                DataFlavor.imageFlavor -> image ?: throw UnsupportedFlavorException(flavor)
                DataFlavor.stringFlavor -> text ?: files.joinToString("\n") { it.path }
                else -> throw UnsupportedFlavorException(flavor)
            }
        }
        return runCatching { clipboard.setContents(t, null); true }.getOrDefault(false)
    }

    private fun toBuffered(img: Image): BufferedImage {
        if (img is BufferedImage) return img
        val b = BufferedImage(img.getWidth(null).coerceAtLeast(1), img.getHeight(null).coerceAtLeast(1), BufferedImage.TYPE_INT_ARGB)
        b.createGraphics().apply { drawImage(img, 0, 0, null); dispose() }
        return b
    }
}

/** In-memory clipboard for tests and snapshot runs: never touches the system clipboard. */
class MemoryClipboard : ClipboardSource, ClipboardWriter {
    var seq = 0L
    var current: ClipboardSnapshot? = null
    val written = ArrayList<List<ClipWrite>>()
    override fun sequence() = seq
    override fun snapshot() = current
    override fun holdsOwnBatch() = current?.formats?.contains(ClipFormats.OWN_BATCH) == true
    override fun holdsOwnWrite() = current?.formats?.contains(ClipFormats.OWN_WRITE) == true
    override fun write(items: List<ClipWrite>): Boolean {
        if (items.isEmpty()) return false
        written.add(items)
        seq++
        current = FakeSnapshot(
            formats = buildSet {
                add(ClipFormats.OWN_WRITE)
                if (ClipWrite.BatchMark in items) add(ClipFormats.OWN_BATCH)
                if (items.any { it is ClipWrite.Text }) add(ClipFormats.TEXT)
                if (items.any { it is ClipWrite.Files }) add(ClipFormats.HDROP)
                if (items.any { it is ClipWrite.Image }) add(ClipFormats.PNG)
            },
            text = items.filterIsInstance<ClipWrite.Text>().joinToString("\n") { it.text }.takeIf { it.isNotEmpty() },
            files = items.filterIsInstance<ClipWrite.Files>().flatMap { it.paths }.takeIf { it.isNotEmpty() },
            png = items.filterIsInstance<ClipWrite.Image>().firstOrNull()?.png,
        )
        return true
    }

    /** Simulates another app copying. */
    fun copy(s: ClipboardSnapshot) { current = s; seq++ }
}

/** A clipboard snapshot built from values (tests, the in-memory clipboard). */
data class FakeSnapshot(
    override val formats: Set<String>,
    val text: String? = null,
    val files: List<String>? = null,
    val png: ByteArray? = null,
    val dib: ByteArray? = null,
    val dwords: Map<String, Int> = emptyMap(),
    override val ownerProcess: String? = null,
) : ClipboardSnapshot {
    override fun dword(format: String) = dwords[format]
    override fun text() = text
    override fun files() = files
    override fun png() = png
    override fun dib() = dib
}

@Suppress("unused") private val keep = Memory::class
