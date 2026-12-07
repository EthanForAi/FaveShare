package com.localpocket.windows.model

import com.localpocket.core.ActivityLog
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.localpocket.core.ClipContent
import com.localpocket.core.CoreError
import com.localpocket.core.FaveCore
import com.localpocket.core.FavoriteKind
import com.localpocket.core.HistoryClip
import com.localpocket.core.KindFilter
import com.localpocket.core.NewClip
import com.localpocket.core.CollectionInfo
import com.localpocket.core.ClipCopyPlan
import com.localpocket.core.ClipCopyText
import com.localpocket.core.SaveClipsText
import com.localpocket.shared.state.SentItems
import com.localpocket.windows.f
import com.localpocket.windows.platform.ClipWrite
import com.localpocket.windows.platform.ClipboardWriter
import com.localpocket.windows.platform.DesktopActions
import com.localpocket.windows.platform.Dib
import com.localpocket.windows.platform.ImageScale
import com.localpocket.windows.t
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import java.io.ByteArrayInputStream
import java.io.File
import javax.imageio.ImageIO

/** History screen (the Mac's HistoryModel): search, type filter, star, pin, copy, show in folder, download. */
class HistoryModel(
    private val core: FaveCore,
    private val toasts: Toasts,
    private val status: SyncStatusModel,
    private val clipboard: ClipboardWriter,
    private val desktop: DesktopActions,
    private val scope: CoroutineScope,
) {
    var requirePaid: () -> Boolean = { true }
    /**
     * Called after the user's own copy through FaveShare (Copy, Ctrl+C) reached the clipboard: a
     * change made here, which an older copy from my phone must not replace (AppEnv). Not called
     * for writes FaveShare makes by itself (items sent here, a copy from my phone).
     */
    var onUserCopy: () -> Unit = {}

    var clips by mutableStateOf<List<HistoryClip>>(emptyList()); private set
    var search by mutableStateOf(""); private set
    var kindFilter by mutableStateOf(KindFilter.ALL); private set
    var selection by mutableStateOf<Set<String>>(emptySet())
    var freshIds by mutableStateOf<Set<String>>(emptySet()); private set
    var justStarred by mutableStateOf<Set<String>>(emptySet()); private set
    var confirmClear by mutableStateOf(false)
    /** A Team favorite whose star was turned off: waits for "Remove for everyone" or Cancel. */
    var teamConfirm by mutableStateOf<HistoryClip?>(null)
    /** How many times the list was loaded (rows without a picture look again: a preview may come after its clip). */
    var refreshes by mutableIntStateOf(0); private set
    private var knownIds: Set<String>? = null
    private var searchJob: Job? = null

    val visibleClips: List<HistoryClip>
        get() {
            val filtered = clips.filter { kindFilter.matches(it.kind) }
            return filtered.filter { it.pinned } + filtered.filter { !it.pinned }
        }

    fun updateSearch(s: String) {
        if (s == search) return
        search = s
        searchJob?.cancel()
        searchJob = scope.launch { delay(120); refresh() }
    }

    fun setKind(k: KindFilter) { kindFilter = k; ensureSelection() }

    suspend fun refresh() {
        val q = search
        val list = runCatching { core.history(q.trim()) }.getOrNull() ?: return
        if (q != search) return
        val ids = list.map { it.id }.toSet()
        val known = knownIds
        if (known != null && q.isEmpty()) for (id in ids - known) markFresh(id)
        if (q.isEmpty()) knownIds = ids
        clips = list
        refreshes++
        ensureSelection()
    }

    private fun ensureSelection() {
        val visible = visibleClips
        val kept = selection.intersect(visible.map { it.id }.toSet())
        selection = when {
            kept.isNotEmpty() -> kept
            visible.isNotEmpty() -> setOf(visible.first().id)
            else -> emptySet()
        }
    }

    private fun markFresh(id: String) {
        freshIds = freshIds + id
        scope.launch { delay(1400); freshIds = freshIds - id }
    }

    /** Records a clip from the clipboard watcher and attaches a small preview for pictures and files. */
    suspend fun record(clip: NewClip) {
        ActivityLog.info("clip", "clip captured: ${ActivityLog.clipDescription(clip)}")
        val id = runCatching { core.recordClip(clip) }.getOrNull() ?: return
        val jpeg = runCatching { previewFor(clip) }.getOrNull() ?: return
        runCatching { core.setClipThumbnail(id, jpeg) }
    }

    private fun previewFor(clip: NewClip): ByteArray? {
        val img = when (val c = clip.content) {
            is NewClip.Content.ImageData -> ImageIO.read(ByteArrayInputStream(c.bytes))
            is NewClip.Content.File -> if (c.path.substringAfterLast('.').lowercase() in setOf("png", "jpg", "jpeg", "gif", "bmp")) ImageIO.read(File(c.path)) else null
            else -> null
        } ?: return null
        return ImageScale.jpeg(ImageScale.fit(img, 160), 24 * 1024)
    }

    /**
     * The star: saves a clip that is not a favorite (paywalled); on a favorite it removes it, at
     * once for Only me, after [teamConfirm] for a Team favorite (not paywalled).
     */
    suspend fun star(clip: HistoryClip) {
        ActivityLog.ui("Star clip ${clip.id.take(8)}")
        if (clip.favorited) {
            if (clip.favoriteTeam) teamConfirm = clip else unfavorite(clip)
            return
        }
        if (!requirePaid()) return
        if (clip.sourceMissing) { toasts.show(CoreError.SourceMissing().message ?: "", Toasts.Style.ERROR); return }
        try {
            val r = core.favoriteFromHistory(clip.id)
            justStarred = justStarred + clip.id
            scope.launch { delay(700); justStarred = justStarred - clip.id }
            val dup = r.alreadyIn
            if (dup != null) toasts.show(f("Saved. Already saved in “%@”.", dup), Toasts.Style.SUCCESS)
            else toasts.show(status.savedMessage, Toasts.Style.SUCCESS)
        } catch (e: Exception) { toasts.show(e) }
    }

    /** "Remove for everyone" on the Team confirmation. */
    suspend fun confirmUnfavorite() {
        val c = teamConfirm ?: return
        teamConfirm = null
        unfavorite(c)
    }

    /** The star turned off: the favorite goes to Recently Deleted; Undo restores it. */
    suspend fun unfavorite(clip: HistoryClip) {
        ActivityLog.ui("Unfavorite clip ${clip.id.take(8)}")
        try {
            val fav = core.unfavoriteClip(clip.id) ?: return
            refresh()
            toasts.show(SaveClipsText.removed, undo = {
                try { core.restore(listOf(fav)); refresh() } catch (e: Exception) { toasts.show(e) }
            })
        } catch (e: Exception) { toasts.show(e) }
    }

    /** "Save to collection" for clips (`collection` null = Unsorted), paywalled like the star. */
    suspend fun saveTo(ids: List<String>, collection: CollectionInfo?) {
        ActivityLog.ui("Save ${ids.size} clip(s) to a collection")
        if (ids.isEmpty() || !requirePaid()) return
        val from = ids.firstNotNullOfOrNull { id -> clips.firstOrNull { it.id == id }?.takeIf { it.receivedFile?.downloaded == false }?.fromDevice }
        try {
            val r = core.saveClips(ids, collection?.id)
            val toast = SaveClipsText.toast(r, collection?.name, from)
            toasts.show(toast.text, if (toast.allSaved) Toasts.Style.SUCCESS else Toasts.Style.WARNING)
            refresh()
        } catch (e: Exception) { toasts.show(e) }
    }

    suspend fun togglePin(clip: HistoryClip) {
        ActivityLog.ui("Toggle pin clip ${clip.id.take(8)}")
        try {
            core.setClipPinned(clip.id, !clip.pinned)
            toasts.show(if (clip.pinned) t("Unpinned") else t("Pinned. It stays until you remove it."))
        } catch (e: Exception) { toasts.show(e) }
    }

    suspend fun remove(ids: List<String>) {
        ActivityLog.ui("Remove ${ids.size} clip(s)")
        if (ids.isEmpty()) return
        try {
            core.removeClips(ids)
            selection = selection - ids.toSet()
            refresh()
        } catch (e: Exception) { toasts.show(e) }
    }

    suspend fun clear() {
        ActivityLog.ui("Clear History")
        try {
            core.clearHistory()
            toasts.show(t("History cleared. Pinned items stay."))
        } catch (e: Exception) { toasts.show(e) }
    }

    private fun writeText(kind: FavoriteKind, text: String) = userWrite(listOf(ClipWrite.Text(text)))

    /** The user's copy: written, then [onUserCopy]. */
    private fun userWrite(items: List<ClipWrite>): Boolean = clipboard.write(items).also { if (it) onUserCopy() }

    /** "Copy link" on the Get FaveShare step. */
    fun copyAppLink() {
        if (userWrite(listOf(ClipWrite.Text(com.localpocket.shared.GetApp.URL)))) toasts.show(t("Copied. Paste it anywhere."), Toasts.Style.SUCCESS)
    }

    suspend fun copy(clip: HistoryClip) {
        ActivityLog.ui("Copy clip ${clip.id.take(8)}")
        val r = clip.receivedFile
        if (r != null && !r.downloaded) {
            toasts.show(f("Download it first: it's still on %@.", clip.fromDevice ?: t("your other device")), Toasts.Style.WARNING)
            return
        }
        if (clip.kind.isTextual) {
            writeText(clip.kind, clip.text)
            toasts.show(t("Copied. Paste it anywhere."), Toasts.Style.SUCCESS)
            return
        }
        if (clip.nameOnly) {
            toasts.show(t("Only the file name was kept. Copy the file in Finder again."), Toasts.Style.WARNING)
            return
        }
        if (clip.fromDevice != null) {
            // From another device (sent here or downloaded): its own batch under its real name, kept
            // while it is on the clipboard (docs/batch-clipboard.md).
            try {
                val f = core.filesForClipboard(listOf(clip.id)).firstOrNull()
                if (f == null) {
                    toasts.show(t("The original is gone, so it can't be copied again."), Toasts.Style.WARNING)
                    refresh()
                    return
                }
                if (userWrite(fileWrites(listOf(f.path), picture = clip.kind == FavoriteKind.IMAGE) + ClipWrite.BatchMark)) core.clipboardWritten(clipboard.sequence())
                toasts.show(f("Copied “%@”. Paste it anywhere.", Fmt.short(File(f.path).name, 26)), Toasts.Style.SUCCESS)
            } catch (e: Exception) { toasts.show(e) }
            return
        }
        try {
            when (val c = core.clipContent(clip.id)) {
                is ClipContent.Text -> { writeText(clip.kind, c.text); toasts.show(t("Copied. Paste it anywhere."), Toasts.Style.SUCCESS) }
                is ClipContent.File -> {
                    userWrite(fileWrites(listOf(c.path), picture = clip.kind == FavoriteKind.IMAGE))
                    toasts.show(f("Copied “%@”. Paste it anywhere.", Fmt.short(File(c.path).name, 26)), Toasts.Style.SUCCESS)
                }
                ClipContent.Unavailable -> {
                    toasts.show(t("The original is gone, so it can't be copied again."), Toasts.Style.WARNING)
                    refresh()
                }
            }
        } catch (e: Exception) { toasts.show(e) }
    }

    /**
     * Ctrl+C and Copy on the selection. One clip: [copy]. Several, in list order, by [ClipCopyPlan]:
     * texts joined one per line, or the files that are here as one CF_HDROP (files from my other
     * devices through the core's clipboard batch, under their real names); the toast is
     * [ClipCopyText]'s. Marked as FaveShare's own write, so History doesn't record it.
     */
    suspend fun copy(ids: Collection<String>) {
        val selected = visibleClips.filter { it.id in ids }
        if (selected.size <= 1) { selected.firstOrNull()?.let { copy(it) }; return }
        ActivityLog.ui("Copy ${selected.size} clips")
        val plan = ClipCopyPlan.make(selected.map(ClipCopyPlan::item))
        var copied = 0
        val text = plan.text
        if (text != null) {
            if (userWrite(listOf(ClipWrite.Text(text)))) copied = plan.textIds.size
        } else if (plan.fileIds.isNotEmpty()) {
            val byId = selected.associateBy { it.id }
            val received = plan.fileIds.filter { byId[it]?.fromDevice != null }
            val batch = try {
                if (received.isEmpty()) emptyMap() else core.filesForClipboard(received).associate { it.clipId to it.path }
            } catch (e: Exception) { toasts.show(e); return }
            val paths = ArrayList<String>()
            for (id in plan.fileIds) {
                val c = byId[id] ?: continue
                if (c.fromDevice != null) batch[id]?.let { paths.add(it) }
                else (runCatching { core.clipContent(id) }.getOrNull() as? ClipContent.File)?.path?.takeIf { File(it).exists() }?.let { paths.add(it) }
            }
            if (paths.isNotEmpty()) {
                val items = fileWrites(paths, picture = plan.imageData && paths.size == 1) + (if (batch.isNotEmpty()) listOf(ClipWrite.BatchMark) else emptyList())
                if (userWrite(items)) {
                    if (batch.isNotEmpty()) core.clipboardWritten(clipboard.sequence())
                    copied = paths.size
                }
            }
        }
        ActivityLog.info("clip", "copied $copied of ${plan.total} History items (${if (plan.fileIds.isEmpty()) "text" else "files"})")
        val t = ClipCopyText.toast(plan, copied)
        toasts.show(t.text, if (t.success) Toasts.Style.SUCCESS else Toasts.Style.WARNING)
        if (copied < plan.textIds.size + plan.fileIds.size) refresh()
    }

    /** Selects every clip shown (Ctrl+A in the list). */
    fun selectAll() { selection = visibleClips.map { it.id }.toSet() }

    /** The files, plus the picture's image data for one picture (pastes into chats and documents). */
    private fun fileWrites(paths: List<String>, picture: Boolean): List<ClipWrite> {
        val items = ArrayList<ClipWrite>()
        items.add(ClipWrite.Files(paths))
        if (picture) runCatching { ImageIO.read(File(paths.single()))?.let { items.add(ClipWrite.Image(Dib.png(it))) } }
        return items
    }

    /**
     * "Send to …" arrival (protocol-send §8): puts the items on the clipboard by the §8 rule, through
     * the same writer as Copy (marked as our own write, so the watcher does not record it again).
     * Returns how many items are on the clipboard now (0: nothing was written). Files sent a moment ago
     * that are still there are joined (docs/batch-clipboard.md), so this can be more than [clips].
     */
    suspend fun copySent(clips: List<HistoryClip>): Int = when (val p = SentItems.plan(core, clips)) {
        is SentItems.Plan.Text -> if (clipboard.write(listOf(ClipWrite.Text(p.text)))) clips.size else 0
        // One picture: its image data and its file (files only when it joined earlier ones).
        is SentItems.Plan.Picture -> writeBatch(listOf(p.clipId), picture = true)
        // Several items: all the files in one CF_HDROP, files only (docs/batch-clipboard.md).
        is SentItems.Plan.Files -> writeBatch(p.files.map { it.clipId }, picture = false)
        SentItems.Plan.Nothing -> 0
    }

    /**
     * Puts the files of [ids], which were just sent here, on the clipboard as one batch (the core
     * names them and keeps them while they are there; files sent a moment ago join them), then tells
     * the core which clipboard change is ours. Returns the number of files written (0: none).
     */
    private suspend fun writeBatch(ids: List<String>, picture: Boolean): Int {
        val files = runCatching { core.filesForSentClipboard(ids) }.getOrDefault(emptyList())
        if (files.isEmpty()) return 0
        // Image data only for a single picture: with several files, apps would take one picture.
        if (!clipboard.write(fileWrites(files.map { it.path }, picture = picture && files.size == 1) + ClipWrite.BatchMark)) return 0
        core.clipboardWritten(clipboard.sequence())
        ActivityLog.info("send", "clipboard batch: ${files.size} file(s) for ${ids.size} sent")
        return files.size
    }

    /** SentItemsArrived: refresh History, copy when the setting is on, then the §8 toast. */
    suspend fun sentArrived(fromName: String, clipIds: List<String>, toClipboard: Boolean) {
        ActivityLog.info("send", "${clipIds.size} sent item(s) arrived, to clipboard: $toClipboard")
        refresh()
        val clips = SentItems.load(core, clipIds)
        val onClipboard = if (toClipboard && clips.isNotEmpty()) runCatching { copySent(clips) }.getOrDefault(0) else 0
        // Joined items sent a moment ago: the toast counts everything on the clipboard now.
        toasts.show(SentItems.toast(clips, maxOf(clipIds.size, onClipboard), fromName, onClipboard > 0, { t(it) }, { k, a -> f(k, *a) }), Toasts.Style.SUCCESS)
    }

    /**
     * Text, a link or code just copied on one of my phones (the core decides: the newest copy,
     * recent, never over a copy made here after it, `lp_store::phone_clip`): put it on the
     * clipboard as FaveShare's own write, so History doesn't record it again and it never goes
     * back to the phone, and say so. [localChangeMs]: the watcher's last clipboard change here
     * that FaveShare did not write. Returns whether it wrote.
     */
    suspend fun applyPhoneClip(localChangeMs: Long): Boolean {
        val c = runCatching { core.takePhoneClipForClipboard(localChangeMs) }.getOrNull() ?: return false
        if (!c.kind.isTextual) return false
        if (!clipboard.write(listOf(ClipWrite.Text(c.text)))) {
            ActivityLog.info("clip", "Clip from my phone could not be put on the clipboard (${c.kind.name.lowercase()}, ${c.id.take(8)})")
            return false
        }
        ActivityLog.info("clip", "Put a clip from my phone on the clipboard (${c.kind.name.lowercase()}, ${c.id.take(8)})")
        val name = c.fromDevice ?: t("your other device")
        toasts.show(SentItems.toast(listOf(c), 1, name, true, { t(it) }, { k, a -> f(k, *a) }), Toasts.Style.SUCCESS)
        return true
    }

    suspend fun showInFolder(clip: HistoryClip) {
        ActivityLog.ui("Show clip in folder ${clip.id.take(8)}")
        try {
            when (val c = core.clipContent(clip.id)) {
                is ClipContent.File -> if (File(c.path).exists()) desktop.reveal(c.path) else {
                    toasts.show(t("The original is gone, so it can't be shown."), Toasts.Style.WARNING); refresh()
                }
                is ClipContent.Text -> {}
                ClipContent.Unavailable -> { toasts.show(t("The original is gone, so it can't be shown."), Toasts.Style.WARNING); refresh() }
            }
        } catch (e: Exception) { toasts.show(e) }
    }

    suspend fun download(clip: HistoryClip) {
        ActivityLog.ui("Download clip ${clip.id.take(8)}")
        try {
            core.downloadClip(clip.id)
            toasts.show(f("Downloading “%@” from %@…", Fmt.short(clip.text, 26), clip.fromDevice ?: t("your other device")))
            refresh()
        } catch (e: Exception) { toasts.show(e) }
    }

    companion object {
        /** "Save to collection" is offered unless every clip is still on another device. */
        fun canSave(clips: List<HistoryClip>): Boolean = clips.any { it.receivedFile?.downloaded != false }

        fun canShowInFolder(c: HistoryClip): Boolean =
            !c.kind.isTextual && !c.nameOnly && !c.sourceMissing && (c.receivedFile?.downloaded ?: true)

        fun subtitle(c: HistoryClip, nowMs: Long = System.currentTimeMillis()): String {
            if (c.sourceMissing) return t("Original file is missing")
            val parts = ArrayList<String>()
            parts.add(Fmt.relative(c.copiedAtMs, nowMs))
            c.fromDevice?.let { parts.add(f("From %@", it)) }
            c.sourceApp?.takeIf { it.isNotEmpty() }?.let { parts.add(it) }
            if (c.sent) {
                // Sent here on purpose: already here and kept like a local copy (no expiry line).
                if (!c.kind.isTextual) c.byteSize?.let { parts.add(Fmt.bytes(it)) }
            } else if (c.receivedFile != null) {
                c.byteSize?.let { parts.add(Fmt.bytes(it)) }
                parts.add(storedLine(c))
            } else if (!c.kind.isTextual) parts.add(c.storedAs)
            return parts.joinToString(" · ")
        }

        /**
         * How the clip is kept here. A clip from my other devices says until when it can be downloaded or stays
         * (the core reports "Temporary copy expired" for every received clip: its file lives in the asset store).
         */
        fun storedLine(c: HistoryClip): String {
            val r = c.receivedFile ?: return c.storedAs
            if (c.sent) return c.byteSize?.let { Fmt.bytes(it) } ?: c.storedAs
            val until = Fmt.time(r.expiresAtMs)
            return if (r.downloaded) f("Here until %@", until) else f("Download until %@", until)
        }
    }
}
