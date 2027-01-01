package com.localpocket.windows.model

import com.localpocket.core.ActivityLog
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.text.input.TextFieldValue
import com.localpocket.core.ClipCopyPlan
import com.localpocket.core.ClipCopyText
import com.localpocket.core.CollectionInfo
import com.localpocket.core.ConflictChoice
import com.localpocket.core.FaveCore
import com.localpocket.core.FavoriteDetail
import com.localpocket.core.FavoriteKind
import com.localpocket.core.FavoriteQuery
import com.localpocket.core.FavoriteSummary
import com.localpocket.core.KindFilter
import com.localpocket.core.SaveResult
import com.localpocket.core.TransferPauseReason
import com.localpocket.core.TrashItem
import com.localpocket.windows.f
import com.localpocket.windows.platform.ClipWrite
import com.localpocket.windows.platform.ClipboardRules
import com.localpocket.windows.platform.ClipboardWriter
import com.localpocket.windows.platform.DesktopActions
import com.localpocket.windows.platform.FileExport
import com.localpocket.windows.t
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import java.io.File

/** Kinds whose text is shown, edited and expanded (a link has its own card). */
val FavoriteKind.hasTextPreview: Boolean get() = this == FavoriteKind.TEXT || this == FavoriteKind.CODE

/** Left column items (the Mac's SidebarItem). */
sealed interface SidebarItem {
    data object All : SidebarItem
    data object Unsorted : SidebarItem
    data class Collection(val id: String) : SidebarItem
    data object History : SidebarItem
    data object Trash : SidebarItem
    data object Devices : SidebarItem
    data object Settings : SidebarItem

    val showsFavorites: Boolean get() = this is All || this is Unsorted || this is Collection
}

/**
 * Favorites: sidebar selection, search, type filter, paged list, multi-selection, detail, and the
 * add / edit / copy / share / delete / collection actions with the Mac's toasts and confirmations.
 * The Windows port of the Mac LibraryModel; same rules, same words.
 */
class LibraryModel(
    val core: FaveCore,
    private val toasts: Toasts,
    private val status: SyncStatusModel,
    private val clipboard: ClipboardWriter,
    private val desktop: DesktopActions,
    private val scope: CoroutineScope,
) {
    companion object { const val PAGE_SIZE = 200 }

    var requirePaid: () -> Boolean = { true }
    /** Called after the user's copy reached the clipboard (see HistoryModel.onUserCopy). */
    var onUserCopy: () -> Unit = {}
    /** Called after an import (the thumbnail jobs run). */
    var onImported: () -> Unit = {}

    var sidebar by mutableStateOf<SidebarItem>(SidebarItem.All); private set
    var search by mutableStateOf(""); private set
    var kindFilter by mutableStateOf(KindFilter.ALL); private set
    var items by mutableStateOf<List<FavoriteSummary>>(emptyList()); private set
    var hasMore by mutableStateOf(false); private set
    var collections by mutableStateOf<List<CollectionInfo>>(emptyList()); private set
    var allCount by mutableStateOf(0); private set
    var unsortedCount by mutableStateOf(0); private set
    var collectionCounts by mutableStateOf<Map<String, Int>>(emptyMap()); private set
    var historyCount by mutableStateOf(0); private set
    var trash by mutableStateOf<List<TrashItem>>(emptyList()); private set
    var freshIds by mutableStateOf<Set<String>>(emptySet()); private set
    val transfers = mutableStateMapOf<String, Double>()
    val pausedTransfers = mutableStateMapOf<String, TransferPauseReason>()
    private var selected by mutableStateOf<Set<String>>(emptySet())
    var selection: Set<String>
        get() = selected
        private set(ids) {
            if (ids == selected) return
            selected = ids
            textExpanded = false; editorWantsKeyboard = false
            // Opened but not changed: nothing to come back to.
            bodyDrafts.filter { (id, draft) -> id !in ids && !draft.changed && id !in savingBodies }.keys.forEach(bodyDrafts::remove)
        }
    var detail by mutableStateOf<FavoriteDetail?>(null); private set

    /**
     * A text being edited, with its cursor. It stays until Save or Cancel, also while another
     * favorite is selected, and is gone when the app quits.
     */
    data class BodyDraft(val value: TextFieldValue, /** The favorite as it was shown when the edit began, or its text after the last Save. */ val start: FavoriteDetail) {
        val original: String get() = start.body ?: ""
        val changed: Boolean get() = value.text != original
    }

    /** favoriteId → its unsaved text. An entry means the editor is open for it. */
    val bodyDrafts = mutableStateMapOf<String, BodyDraft>()

    /** The selected text fills the whole window. Selecting anything else ends it. */
    var textExpanded by mutableStateOf(false); private set

    /** The favorite whose text fills the window, if one does. */
    val expandedDetail: FavoriteDetail?
        get() = detail?.takeIf { textExpanded && it.summary.kind.hasTextPreview && selection == setOf(it.id) }

    // Sheets and confirmations
    var showNewFavorite by mutableStateOf(false)
    var pendingDelete by mutableStateOf<List<String>?>(null)
    var pendingPurge by mutableStateOf<List<String>?>(null)
    var collectionEditor by mutableStateOf<CollectionEditor?>(null)
    var collectionToDelete by mutableStateOf<CollectionInfo?>(null)
    var collectionToUnshare by mutableStateOf<CollectionInfo?>(null)

    data class CollectionEditor(val collectionId: String?, val name: String)

    private var reloadJob: Job? = null
    private val fileCache = HashMap<String, String>()

    // MARK: Navigation

    fun select(item: SidebarItem) {
        ActivityLog.screen("sidebar " + when (item) { is SidebarItem.Collection -> "collection ${item.id.take(8)}"; else -> item.toString() })
        if (item == sidebar) return
        sidebar = item
        search = ""
        kindFilter = KindFilter.ALL
        selection = emptySet()
        detail = null
        scope.launch { reload() }
    }

    fun updateSearch(text: String) {
        if (text == search) return
        search = text
        reloadJob?.cancel()
        reloadJob = scope.launch { delay(120); reload() }
    }

    fun setKind(k: KindFilter) {
        if (k == kindFilter) return
        kindFilter = k
        scope.launch { reload() }
    }

    fun selectItems(ids: Set<String>) {
        if (ids == selection) return
        selection = ids
        scope.launch { loadDetail() }
    }

    val title: String
        get() = when (val s = sidebar) {
            SidebarItem.Unsorted -> t("Unsorted")
            is SidebarItem.Collection -> collections.firstOrNull { it.id == s.id }?.name ?: t("Collection")
            else -> t("All favorites")
        }

    val currentCollectionId: String? get() = (sidebar as? SidebarItem.Collection)?.id

    fun collectionName(id: String?): String = id?.let { i -> collections.firstOrNull { it.id == i }?.name } ?: t("Unsorted")

    fun count(c: CollectionInfo): Int = collectionCounts[c.id] ?: c.count

    private fun query(offset: Int, limit: Int) = FavoriteQuery(search.trim(), currentCollectionId, kindFilter, offset, limit, sidebar == SidebarItem.Unsorted)

    // MARK: Loading

    suspend fun reload(keepLoaded: Boolean = false) {
        if (!sidebar.showsFavorites) { refreshCounts(); return }
        val limit = if (keepLoaded) maxOf(PAGE_SIZE, items.size) else PAGE_SIZE
        val requested = query(0, limit)
        val requestedSidebar = sidebar
        try {
            val page = core.favorites(requested)
            if (requestedSidebar != sidebar || requested.text != search.trim() || requested.kind != kindFilter) return
            items = page
            hasMore = page.size == limit
            val ids = page.map { it.id }.toSet()
            val kept = selection.intersect(ids)
            if (kept != selection) selection = kept
            if (selection.isEmpty()) page.firstOrNull()?.let { selection = setOf(it.id) }
            loadDetail()
        } catch (e: Exception) { toasts.show(e) }
        refreshCounts()
    }

    suspend fun loadMore() {
        if (!hasMore || !sidebar.showsFavorites) return
        val requested = query(items.size, PAGE_SIZE)
        val page = runCatching { core.favorites(requested) }.getOrElse { toasts.show(it); return }
        if (requested != query(requested.offset, requested.limit)) return
        val known = items.map { it.id }.toSet()
        items = items + page.filter { it.id !in known }
        hasMore = page.size == PAGE_SIZE
    }

    /** Coalesced reload after LibraryChanged (keeps the loaded pages). */
    fun libraryChanged() {
        reloadJob?.cancel()
        reloadJob = scope.launch { delay(40); reload(keepLoaded = true) }
    }

    suspend fun refreshCounts() {
        runCatching { core.collections() }.getOrNull()?.let { collections = it }
        runCatching { core.trash() }.getOrNull()?.let { trash = it }
        runCatching { core.counts() }.getOrNull()?.let {
            allCount = it.all; unsortedCount = it.unsorted; collectionCounts = it.byCollection; historyCount = it.history
        }
    }

    suspend fun loadDetail() {
        val id = selection.singleOrNull() ?: run { detail = null; return }
        try {
            val d = core.favorite(id)
            if (selection == setOf(id)) {
                detail = d
                d.filePath?.let { fileCache[id] = it }
            }
        } catch (_: Exception) {
            if (selection == setOf(id)) detail = null
        }
    }

    fun markArrived(id: String) {
        freshIds = freshIds + id
        scope.launch { delay(1600); freshIds = freshIds - id }
    }

    fun transferProgress(favoriteId: String?, done: Long, total: Long) {
        if (favoriteId == null || total <= 0) return
        pausedTransfers.remove(favoriteId)
        transfers[favoriteId] = minOf(1.0, done.toDouble() / total)
    }

    fun transferPaused(favoriteId: String?, reason: TransferPauseReason) {
        if (favoriteId == null) return
        transfers.remove(favoriteId)
        pausedTransfers[favoriteId] = reason
    }

    fun transferFinished(favoriteId: String?, ok: Boolean) {
        if (favoriteId == null) return
        transfers.remove(favoriteId)
        pausedTransfers.remove(favoriteId)
        if (!ok) toasts.show(t("A file didn't pass its check. It will be downloaded again."), Toasts.Style.WARNING)
    }

    /** Path of a favorite's local file (cached), for drag-out. */
    suspend fun filePath(id: String): String? = fileCache[id] ?: runCatching { core.filePath(id) }.getOrNull()?.also { fileCache[id] = it }

    fun cachedFilePath(id: String): String? = fileCache[id]

    fun prefetchFile(item: FavoriteSummary) {
        if (item.kind.isTextual || item.localState != com.localpocket.core.AssetLocalState.LOCAL || fileCache.containsKey(item.id)) return
        scope.launch { filePath(item.id) }
    }

    // MARK: Copy and share

    /** What one favorite puts on the clipboard: text, or the file (plus the picture for images). */
    fun clipContent(d: FavoriteDetail): List<ClipWrite>? {
        val kind = d.summary.kind
        if (kind.isTextual) return listOf(ClipWrite.Text(d.body ?: d.summary.title))
        val path = d.filePath ?: return null
        val out = ArrayList<ClipWrite>()
        out.add(ClipWrite.Files(listOf(path)))
        if (kind == FavoriteKind.IMAGE) {
            runCatching {
                val img = javax.imageio.ImageIO.read(File(path))
                if (img != null) out.add(ClipWrite.Image(com.localpocket.windows.platform.Dib.png(img)))
            }
        }
        return out
    }

    /**
     * Copies favorites (Copy, Ctrl+C, Enter). One: its text, link or file. Several, in list order,
     * by [ClipCopyPlan]: texts one per line, or the files that are here as one CF_HDROP list.
     */
    suspend fun copy(ids: List<String>): Boolean {
        ActivityLog.ui("Copy ${ids.size} favorite(s)")
        // List order (the selection is a set); ids not in the list (the detail) keep theirs.
        val listed = items.map { it.id }.filter { it in ids }
        val ordered = listed + ids.filter { it !in listed }
        val details = ordered.mapNotNull { id -> runCatching { core.favorite(id) }.getOrNull() }
        if (details.size > 1) return copySeveral(details)
        val d = details.firstOrNull()
        val c = d?.let(::clipContent)
        if (d == null || c == null || !clipboard.write(c)) {
            toasts.show(t("This file isn't on this Mac yet."), Toasts.Style.WARNING)
            return false
        }
        onUserCopy()
        toasts.show(f("Copied “%@”. Paste it anywhere.", Fmt.short(d.summary.title, 26)), Toasts.Style.SUCCESS)
        return true
    }

    /** Several favorites ([ClipCopyPlan]); the toast is [ClipCopyText]'s. */
    private fun copySeveral(details: List<FavoriteDetail>): Boolean {
        fun fileHere(d: FavoriteDetail): String? = d.filePath?.takeIf { File(it).exists() }
        val plan = ClipCopyPlan.make(details.map { d ->
            ClipCopyPlan.Item(d.summary.id, d.summary.kind, d.body ?: d.summary.title, d.summary.kind.isTextual || fileHere(d) != null)
        })
        var copied = 0
        val text = plan.text
        if (text != null) {
            if (clipboard.write(listOf(ClipWrite.Text(text)))) copied = plan.textIds.size
        } else {
            val paths = plan.fileIds.mapNotNull { id -> details.firstOrNull { it.summary.id == id }?.let(::fileHere) }
            val items = ArrayList<ClipWrite>()
            if (paths.isNotEmpty()) items.add(ClipWrite.Files(paths))
            if (plan.imageData && paths.size == 1) runCatching {
                javax.imageio.ImageIO.read(File(paths[0]))?.let { items.add(ClipWrite.Image(com.localpocket.windows.platform.Dib.png(it))) }
            }
            if (items.isNotEmpty() && clipboard.write(items)) copied = paths.size
        }
        if (copied > 0) onUserCopy()
        val toast = ClipCopyText.toast(plan, copied)
        toasts.show(toast.text, if (toast.success) Toasts.Style.SUCCESS else Toasts.Style.WARNING)
        return copied > 0
    }

    /** "Save as…": the file under its original (Windows-safe) name, or a text favorite as .txt / .url. */
    suspend fun saveAs(id: String): File? {
        ActivityLog.ui("Save as ${id.take(8)}")
        val d = runCatching { core.favorite(id) }.getOrElse { toasts.show(it); return null }
        val k = d.summary.kind
        if (k.isTextual) {
            val isLink = k == FavoriteKind.LINK
            val target = desktop.saveAs(t("Save as…"), FileExport.textFileName(d.summary.title, isLink)) ?: return null
            runCatching { target.writeBytes(FileExport.textFileContent(d.body ?: "", isLink)) }.onFailure { toasts.show(it); return null }
            toasts.show(f("Saved “%@”", Fmt.short(target.name, 26)), Toasts.Style.SUCCESS)
            return target
        }
        val src = d.filePath ?: run { toasts.show(t("This file isn't on this Mac yet."), Toasts.Style.WARNING); return null }
        val target = desktop.saveAs(t("Save as…"), FileExport.safeName(d.filename ?: File(src).name)) ?: return null
        runCatching { FileExport.copy(File(src), target) }.onFailure { toasts.show(it); return null }
        toasts.show(f("Saved “%@”", Fmt.short(target.name, 26)), Toasts.Style.SUCCESS)
        return target
    }

    suspend fun showInFolder(id: String) {
        ActivityLog.ui("Show in folder ${id.take(8)}")
        val p = filePath(id) ?: run { toasts.show(t("This file isn't on this Mac yet."), Toasts.Style.WARNING); return }
        desktop.reveal(p)
    }

    suspend fun openFile(id: String) {
        ActivityLog.ui("Open file ${id.take(8)}")
        val p = filePath(id) ?: run { toasts.show(t("This file isn't on this Mac yet."), Toasts.Style.WARNING); return }
        desktop.open(p)
    }

    // MARK: Edits

    suspend fun togglePin(id: String) {
        ActivityLog.ui("Toggle pin ${id.take(8)}")
        val pinned = items.firstOrNull { it.id == id }?.pinned ?: detail?.summary?.pinned ?: false
        try {
            core.setPinned(id, !pinned)
            toasts.show(if (!pinned) t("Pinned to the top on all devices") else t("Unpinned"))
        } catch (e: Exception) { toasts.show(e) }
    }

    /**
     * False when it could not be saved. [start]: what the title was typed over; a title another device
     * wrote since is kept, and "Edited on both devices" shows both.
     */
    suspend fun rename(start: FavoriteDetail, title: String): Boolean {
        ActivityLog.ui("Rename favorite ${start.id.take(8)}")
        val tt = title.trim()
        if (tt.isEmpty() || tt == start.summary.title) return true
        return runCatching { core.saveEdit(start, tt, null, null) }.onFailure { toasts.show(it) }.isSuccess
    }

    /**
     * True when the text was saved. [start]: what the edit began with; a text another device wrote
     * since is kept, and "Edited on both devices" shows both.
     */
    suspend fun updateBody(id: String, body: String, start: FavoriteDetail? = null): Boolean {
        ActivityLog.ui("Edit favorite ${id.take(8)} (${body.length} chars)")
        if (body.isBlank()) { toasts.show(t("Write something first."), Toasts.Style.WARNING); return false }
        return try {
            if (start != null) core.saveEdit(start, null, body, null) else core.update(id, null, body, null)
            toasts.show(t("Saved"), Toasts.Style.SUCCESS)
            true
        } catch (e: Exception) { toasts.show(e); false }
    }

    // MARK: Editing a text

    fun expandText(on: Boolean) { textExpanded = on; editorWantsKeyboard = true }

    /**
     * Set by Edit text, Expand and Collapse, taken by the editor that opens. An editor that comes
     * back with its unsaved text leaves the keyboard where it is, in the list or the search field.
     */
    private var editorWantsKeyboard = false

    fun takeEditorWantsKeyboard(): Boolean = editorWantsKeyboard.also { editorWantsKeyboard = false }

    fun beginEditingBody(d: FavoriteDetail) {
        if (d.id in bodyDrafts) return
        bodyDrafts[d.id] = BodyDraft(TextFieldValue(d.body ?: ""), d)
        editorWantsKeyboard = true
    }

    fun setBodyDraft(id: String, value: TextFieldValue) { bodyDrafts[id]?.let { bodyDrafts[id] = it.copy(value = value) } }

    fun cancelEditingBody(id: String) { bodyDrafts.remove(id) }

    /** Saves the open text. It stays open when it could not be saved, so nothing typed is lost. */
    suspend fun saveBodyDraft(id: String) {
        val draft = bodyDrafts[id] ?: return
        // Nothing typed, nothing written: it could only replace what another device changed meanwhile.
        if (!draft.changed && id !in savingBodies) { bodyDrafts.remove(id); return }
        // A second Save while one is running does nothing: what was typed since stays open.
        if (!savingBodies.add(id)) return
        try { writeBodyDraft(id, draft.value.text, draft.start) } finally { savingBodies.remove(id) }
    }

    private val savingBodies = mutableSetOf<String>()

    private suspend fun writeBodyDraft(id: String, text: String, start: FavoriteDetail) {
        if (!updateBody(id, text, start)) return
        // The saved text is read back first; otherwise the old one shows for a moment.
        if (selection == setOf(id)) loadDetail()
        // Typed on while it was being saved: that part is not saved yet.
        val now = bodyDrafts[id] ?: return
        // Not from the detail: a version kept by this Save counts as not seen yet.
        if (now.value.text == text) bodyDrafts.remove(id) else bodyDrafts[id] = now.copy(start = start.copy(body = text, conflict = null))
    }

    /** Save from a button or key. Not tied to the editor on screen, which may be gone before it is done. */
    fun saveOpenBody(id: String) { scope.launch { saveBodyDraft(id) } }

    /** Saves typed notes. Not tied to their field, which may go away under the editor. */
    fun saveNotes(id: String, notes: String, onFailure: () -> Unit) { scope.launch { if (!updateNotes(id, notes)) onFailure() } }

    /** False when they could not be saved. */
    suspend fun updateNotes(id: String, notes: String): Boolean {
        ActivityLog.ui("Edit notes ${id.take(8)}")
        return runCatching { core.update(id, null, null, notes) }.onFailure { toasts.show(it) }.isSuccess
    }

    suspend fun setTags(id: String, tags: List<String>) {
        ActivityLog.ui("Set ${tags.size} tag(s) on ${id.take(8)}")
        val seen = HashSet<String>()
        val clean = tags.map { it.trim().trim('#') }.filter { it.isNotEmpty() && seen.add(it.lowercase()) }
        runCatching { core.setTags(id, clean) }.onFailure { toasts.show(it) }
    }

    suspend fun move(ids: List<String>, collectionId: String?) {
        ActivityLog.ui("Move ${ids.size} favorite(s) to ${collectionId?.take(8) ?: "Unsorted"}")
        if (ids.isEmpty()) return
        try {
            core.move(ids, collectionId)
            toasts.show(f("Moved to “%@”", collectionName(collectionId)))
        } catch (e: Exception) { toasts.show(e) }
    }

    fun requestDelete(ids: List<String>) { if (ids.isNotEmpty()) pendingDelete = ids }

    val pendingDeleteTitle: String
        get() {
            val ids = pendingDelete ?: return ""
            if (ids.size == 1) {
                val tt = items.firstOrNull { it.id == ids[0] }?.title ?: detail?.summary?.title
                if (tt != null) return f("Delete “%@”?", Fmt.short(tt, 30))
            }
            return f("Delete %lld favorites?", ids.size)
        }

    suspend fun confirmDelete() {
        ActivityLog.ui("Delete ${pendingDelete?.size ?: 0} favorite(s) confirmed")
        val ids = pendingDelete ?: return
        pendingDelete = null
        try {
            core.delete(ids)
            selection = selection - ids.toSet()
            toasts.show(status.deletedToast, undo = {
                try {
                    core.restore(ids)
                    selection = ids.take(1).toSet()
                    loadDetail()
                } catch (e: Exception) { toasts.show(e) }
            })
        } catch (e: Exception) { toasts.show(e) }
    }

    suspend fun restore(ids: List<String>) {
        ActivityLog.ui("Restore ${ids.size} favorite(s)")
        try {
            core.restore(ids)
            toasts.show(status.restoredToast, Toasts.Style.SUCCESS)
        } catch (e: Exception) { toasts.show(e) }
        refreshCounts()
    }

    fun requestPurge(ids: List<String>) { if (ids.isNotEmpty()) pendingPurge = ids }

    suspend fun confirmPurge() {
        ActivityLog.ui("Delete for good ${pendingPurge?.size ?: 0} confirmed")
        val ids = pendingPurge ?: return
        pendingPurge = null
        try {
            core.purge(ids)
            toasts.show(if (ids.size == 1) t("Deleted permanently") else f("Deleted %lld items permanently", ids.size))
        } catch (e: Exception) { toasts.show(e) }
        refreshCounts()
    }

    suspend fun resolveConflict(id: String, choice: ConflictChoice) {
        ActivityLog.ui("Resolve conflict ${id.take(8)}: $choice")
        val c = detail?.conflict
        try {
            core.resolveConflict(id, choice)
            // Saving a text that is still open does not bring back what was decided here. After Keep
            // both this favorite still holds one of the two: that one must not be replaced.
            if (choice != ConflictChoice.KEEP_BOTH && c?.field == "body") bodyDrafts[id]?.let { bodyDrafts[id] = it.copy(start = it.start.copy(conflict = c)) }
            toasts.show(when (choice) {
                ConflictChoice.A -> f("Kept the %@ version on all devices", c?.a?.deviceName ?: "")
                ConflictChoice.B -> f("Kept the %@ version on all devices", c?.b?.deviceName ?: "")
                ConflictChoice.KEEP_BOTH -> t("Kept both versions")
            }, Toasts.Style.SUCCESS)
        } catch (e: Exception) { toasts.show(e) }
    }

    // MARK: Creating

    suspend fun createText(title: String, body: String, collectionId: String?): String? {
        ActivityLog.ui("New favorite (${body.length} chars)")
        if (!requirePaid()) return null
        val trimmed = body.trim()
        val kind = if (ClipboardRules.isLink(trimmed)) FavoriteKind.LINK else if (ClipboardRules.looksLikeCode(body)) FavoriteKind.CODE else FavoriteKind.TEXT
        return try {
            val id = core.createText(title.ifEmpty { null }, body, kind, collectionId)
            val cur = currentCollectionId
            if (!sidebar.showsFavorites || (cur != null && cur != collectionId) || (sidebar == SidebarItem.Unsorted && collectionId != null)) {
                sidebar = SidebarItem.All
            }
            search = ""
            kindFilter = KindFilter.ALL
            reload()
            selection = setOf(id)
            loadDetail()
            toasts.show(status.savedMessage, Toasts.Style.SUCCESS)
            id
        } catch (e: Exception) { toasts.show(e); null }
    }

    /** Imports files (drop, picker, paste, Send to). "Already saved in X" does not block the save. */
    suspend fun importFiles(files: List<File>, collectionId: String? = null) {
        ActivityLog.ui("Import ${files.size} file(s), ${files.sumOf { it.length() }} bytes")
        if (!requirePaid()) return
        val dataDir = (core as? com.localpocket.core.RustFaveCore)?.dataDir?.canonicalPath
        val list = files.filter { f -> dataDir == null || !f.canonicalPath.startsWith(dataDir) }
        if (list.isEmpty() && files.isNotEmpty()) { toasts.show(t("That's already in your favorites.")); return }
        val saved = ArrayList<SaveResult>()
        var lastName = ""
        for (file in list) {
            if (file.isDirectory) {
                toasts.show(t("Folders can't be saved yet. Drop the files inside it."), Toasts.Style.WARNING)
                continue
            }
            try {
                saved.add(core.importFile(file.path, null, collectionId ?: currentCollectionId))
                lastName = file.name
            } catch (e: Exception) { toasts.show(e) }
        }
        val last = saved.lastOrNull() ?: return
        onImported()
        reload()
        selection = setOf(last.favoriteId)
        loadDetail()
        val dup = last.alreadyIn
        when {
            saved.size == 1 && dup != null -> toasts.show(f("Saved “%@”. Already saved in “%@”.", Fmt.short(lastName, 24), dup))
            saved.size == 1 -> toasts.show(status.savedMessage, Toasts.Style.SUCCESS)
            else -> toasts.show(f("Saved %lld files", saved.size), Toasts.Style.SUCCESS)
        }
    }

    suspend fun importWithPicker() {
        ActivityLog.ui("Import with file picker")
        if (!requirePaid()) return
        val files = desktop.pickFiles(t("Save to Favorites"))
        if (files.isNotEmpty()) importFiles(files)
    }

    /** Ctrl+V on the list: saves what is on the clipboard now (a user action). */
    suspend fun saveClipboard(snapshot: com.localpocket.windows.platform.ClipboardSnapshot?) {
        ActivityLog.ui("Save clipboard to Favorites")
        if (!requirePaid()) return
        val captured = snapshot?.let { ClipboardRules.read(it) }
        if (captured == null) { toasts.show(t("The clipboard is empty."), Toasts.Style.WARNING); return }
        when (captured) {
            is ClipboardRules.Captured.Text -> createText("", captured.text, currentCollectionId)
            is ClipboardRules.Captured.Code -> createText("", captured.text, currentCollectionId)
            is ClipboardRules.Captured.Link -> createText("", captured.text, currentCollectionId)
            is ClipboardRules.Captured.Files -> importFiles(captured.paths.map(::File))
            is ClipboardRules.Captured.Image -> {
                val dir = File(System.getProperty("java.io.tmpdir"), "FaveShare-paste-" + System.nanoTime()).apply { mkdirs() }
                val file = File(dir, t("Pasted image") + " " + Fmt.fileStamp(System.currentTimeMillis()) + ".png")
                try {
                    file.writeBytes(captured.bytes)
                    importFiles(listOf(file))
                } finally { file.delete(); dir.delete() }
            }
        }
    }

    // MARK: Collections

    fun beginCreateCollection() { collectionEditor = CollectionEditor(null, "") }
    fun beginRename(c: CollectionInfo) { collectionEditor = CollectionEditor(c.id, c.name) }

    suspend fun commitCollectionEditor() {
        ActivityLog.ui(if (collectionEditor?.collectionId == null) "Create collection" else "Rename collection ${collectionEditor?.collectionId?.take(8)}")
        val e = collectionEditor ?: return
        collectionEditor = null
        val name = e.name.trim()
        if (name.isEmpty()) return
        try {
            if (e.collectionId != null) core.renameCollection(e.collectionId, name)
            else {
                val id = core.createCollection(name, null)
                refreshCounts()
                select(SidebarItem.Collection(id))
                toasts.show(f("Collection “%@” created", name), Toasts.Style.SUCCESS)
            }
        } catch (ex: Exception) { toasts.show(ex) }
        refreshCounts()
    }

    suspend fun toggleTeam(c: CollectionInfo) {
        if (c.team) { collectionToUnshare = c; return }
        setTeam(c, true)
    }

    suspend fun setTeam(c: CollectionInfo, team: Boolean) {
        ActivityLog.ui("Collection ${c.id.take(8)} set to ${if (team) "Team" else "Only me"}")
        collectionToUnshare = null
        try {
            core.setCollectionTeam(c.id, team)
            toasts.show(if (team) f("“%@” is shared with your team", c.name) else f("“%@” is Only me now", c.name), Toasts.Style.SUCCESS)
            refreshCounts()
        } catch (e: Exception) { toasts.show(e) }
    }

    fun requestDeleteCollection(c: CollectionInfo) { collectionToDelete = c }

    suspend fun deleteCollection(c: CollectionInfo, deleteContents: Boolean) {
        ActivityLog.ui("Delete collection ${c.id.take(8)} (contents: $deleteContents)")
        collectionToDelete = null
        try {
            core.deleteCollection(c.id, deleteContents)
            if (sidebar == SidebarItem.Collection(c.id)) select(SidebarItem.All)
            toasts.show(when {
                c.count == 0 -> t("Collection deleted")
                deleteContents -> t("Collection deleted. Its favorites are in Recently deleted.")
                else -> t("Collection deleted. Its favorites moved to Unsorted.")
            })
            refreshCounts()
        } catch (e: Exception) { toasts.show(e) }
    }

    /** Recently deleted: restore all / empty (the Mac Trash screen's actions). */
    fun emptyTrash() = requestPurge(trash.map { it.id })
}
