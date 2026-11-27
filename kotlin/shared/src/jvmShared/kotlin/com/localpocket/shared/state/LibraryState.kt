package com.localpocket.shared.state

import com.localpocket.core.*
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/** What the favorites list shows (the Mac sidebar rows; the iPhone collection picker). */
sealed interface Selection {
    data object All : Selection
    data object Unsorted : Selection
    data class Collection(val id: String) : Selection
}

/**
 * The favorites list: selection, search (debounced), kind filter, paging, counts, and the add /
 * edit actions. Reloads on LibraryChanged. Adding is gated by [canAdd] (subscription): when it
 * says no, [paywallRequested] turns true instead of calling the core (design D12).
 */
class FavoritesState(
    core: FaveCore,
    scope: CoroutineScope,
    val pageSize: Int = 100,
    private val searchDebounceMs: Long = 250,
    private val canAdd: () -> Boolean = { true },
) : StateHolder(core, scope) {

    data class Ui(
        val selection: Selection = Selection.All,
        val search: String = "",
        val kind: KindFilter = KindFilter.ALL,
        val items: List<FavoriteSummary> = emptyList(),
        val canLoadMore: Boolean = false,
        val loaded: Boolean = false,
        val counts: LibraryCounts? = null,
    )

    private val _ui = MutableStateFlow(Ui())
    val ui: StateFlow<Ui> = _ui.asStateFlow()

    /** "Already in <collection>" after a save that found a copy; cleared by [clearNotice]. */
    private val _notice = MutableStateFlow<String?>(null)
    val alreadyInNotice: StateFlow<String?> = _notice.asStateFlow()

    private val _paywall = MutableStateFlow(false)
    val paywallRequested: StateFlow<Boolean> = _paywall.asStateFlow()

    private var loadedCount = pageSize
    private var searchJob: Job? = null

    init {
        reloadOn({ it == CoreEvent.LibraryChanged }) { reload() }
    }

    private fun query(ui: Ui, offset: Int, limit: Int) = FavoriteQuery(
        text = ui.search.trim(),
        collectionId = (ui.selection as? Selection.Collection)?.id,
        kind = ui.kind,
        offset = offset,
        limit = limit,
        unsortedOnly = ui.selection == Selection.Unsorted,
    )

    /** Re-queries the current pages (as many rows as are loaded) and the counts. */
    suspend fun reload() {
        val ui = _ui.value
        // One extra row tells whether there is another page.
        val rows = core.favorites(query(ui, 0, loadedCount + 1))
        val counts = core.counts()
        _ui.update {
            if (it.selection != ui.selection || it.search != ui.search || it.kind != ui.kind) it // a newer query is on its way
            else it.copy(items = rows.take(loadedCount), canLoadMore = rows.size > loadedCount, loaded = true, counts = counts)
        }
    }

    fun select(selection: Selection) {
        loadedCount = pageSize
        _ui.update { it.copy(selection = selection) }
        action { reload() }
    }

    fun setKind(kind: KindFilter) {
        loadedCount = pageSize
        _ui.update { it.copy(kind = kind) }
        action { reload() }
    }

    /** Search as you type: the query runs [searchDebounceMs] after the last keystroke. */
    fun setSearch(text: String) {
        loadedCount = pageSize
        _ui.update { it.copy(search = text) }
        searchJob?.cancel()
        searchJob = scope.launch {
            delay(searchDebounceMs)
            try { reload() } catch (e: CoreError) { fail(e.message) }
        }
    }

    fun loadMore() {
        if (!_ui.value.canLoadMore) return
        loadedCount += pageSize
        action { reload() }
    }

    fun clearNotice() { _notice.value = null }
    fun dismissPaywall() { _paywall.value = false }

    private fun gate(): Boolean {
        if (canAdd()) return true
        _paywall.value = true
        return false
    }

    private val targetCollection: String? get() = (_ui.value.selection as? Selection.Collection)?.id

    /** Saves a typed note / link / code into the selected collection. Returns the new id or null. */
    suspend fun createText(title: String?, body: String, kind: FavoriteKind): String? {
        if (!gate()) return null
        return attempt { core.createText(title, body, kind, targetCollection) }
    }

    /** Imports a file into the selected collection; sets [alreadyInNotice] for a duplicate. */
    suspend fun importFile(path: String, title: String? = null): SaveResult? {
        if (!gate()) return null
        val r = attempt { core.importFile(path, title, targetCollection) } ?: return null
        r.alreadyIn?.let { _notice.value = CoreText.f("Already saved in “%@”. Added here too.", it) }
        return r
    }

    fun delete(ids: List<String>) = action { core.delete(ids) }
    fun setPinned(id: String, pinned: Boolean) = action { core.setPinned(id, pinned) }
    fun move(ids: List<String>, collectionId: String?) = action { core.move(ids, collectionId) }
}

/**
 * Collections with Only me / Team sections as trees (parents before children, depth for
 * indentation). Reloads on LibraryChanged.
 */
class CollectionsState(core: FaveCore, scope: CoroutineScope) : StateHolder(core, scope) {
    data class Node(val info: CollectionInfo, val depth: Int)

    data class Ui(
        val all: List<CollectionInfo> = emptyList(),
        /** Only me collections (not shared), as a flattened tree. */
        val onlyMe: List<Node> = emptyList(),
        /** Team collections (shared with everyone in the team), as a flattened tree. */
        val team: List<Node> = emptyList(),
        val loaded: Boolean = false,
    )

    private val _ui = MutableStateFlow(Ui())
    val ui: StateFlow<Ui> = _ui.asStateFlow()

    init {
        reloadOn({ it == CoreEvent.LibraryChanged }) { reload() }
    }

    suspend fun reload() {
        val all = core.collections()
        _ui.value = Ui(all, tree(all.filter { !it.team }), tree(all.filter { it.team }), loaded = true)
    }

    fun create(name: String, parentId: String? = null) = action { core.createCollection(name, parentId) }
    fun rename(id: String, name: String) = action { core.renameCollection(id, name) }
    fun setTeam(id: String, team: Boolean) = action { core.setCollectionTeam(id, team) }
    fun delete(id: String, deleteContents: Boolean) = action { core.deleteCollection(id, deleteContents) }

    companion object {
        /** Depth-first order; a child whose parent is not in [items] becomes a root. Siblings keep the core's (name) order. */
        fun tree(items: List<CollectionInfo>): List<Node> {
            val ids = items.map { it.id }.toSet()
            val children = items.groupBy { it.parentId?.takeIf { p -> p in ids } }
            val out = ArrayList<Node>()
            fun walk(parent: String?, depth: Int) {
                for (c in children[parent].orEmpty()) { out.add(Node(c, depth)); walk(c.id, depth + 1) }
            }
            walk(null, 0)
            return out
        }
    }
}

/**
 * One favorite's detail (preview, where it lives, conflict card), with edit actions and the
 * download progress of its file. Reloads on LibraryChanged and transfer events for this item.
 */
class FavoriteDetailState(core: FaveCore, scope: CoroutineScope, val favoriteId: String) : StateHolder(core, scope) {
    data class Ui(
        val detail: FavoriteDetail? = null,
        /** 0.0–1.0 while the file downloads, else null. */
        val progress: Double? = null,
        val gone: Boolean = false,
    )

    private val _ui = MutableStateFlow(Ui())
    val ui: StateFlow<Ui> = _ui.asStateFlow()

    init {
        reloadOn({ it == CoreEvent.LibraryChanged || (it is CoreEvent.TransferFinished && it.favoriteId == favoriteId) }) { reload() }
        scope.launch(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) {
            core.events().collect { e ->
                if (e is CoreEvent.TransferProgress && e.favoriteId == favoriteId && e.total > 0) {
                    _ui.update { it.copy(progress = e.done.toDouble() / e.total) }
                } else if (e is CoreEvent.TransferFinished && e.favoriteId == favoriteId) {
                    _ui.update { it.copy(progress = null) }
                }
            }
        }
    }

    suspend fun reload() {
        try {
            val d = core.favorite(favoriteId)
            _ui.update { it.copy(detail = d, gone = false) }
        } catch (e: CoreError.NotFound) {
            _ui.update { it.copy(detail = null, gone = true) }
        }
    }

    fun rename(title: String) = action { core.update(favoriteId, title, null, null) }
    fun editBody(body: String) = action { core.update(favoriteId, null, body, null) }
    fun editNotes(notes: String) = action { core.update(favoriteId, null, null, notes) }
    fun setTags(tags: List<String>) = action { core.setTags(favoriteId, tags) }
    fun setPinned(pinned: Boolean) = action { core.setPinned(favoriteId, pinned) }
    fun setKeepOffline(keep: Boolean) = action { core.setKeepOffline(favoriteId, keep) }
    fun resolveConflict(choice: ConflictChoice) = action { core.resolveConflict(favoriteId, choice) }
    fun delete() = action { core.delete(listOf(favoriteId)) }

    /** Starts the download if the file is not here; returns the state right after the request. */
    suspend fun download(): AssetLocalState? = attempt { core.ensureLocal(favoriteId) }
}

/** Recently Deleted (30 days): list, restore, delete now, empty. Reloads on LibraryChanged. */
class TrashState(core: FaveCore, scope: CoroutineScope) : StateHolder(core, scope) {
    private val _items = MutableStateFlow<List<TrashItem>>(emptyList())
    val items: StateFlow<List<TrashItem>> = _items.asStateFlow()

    init {
        reloadOn({ it == CoreEvent.LibraryChanged }) { reload() }
    }

    suspend fun reload() { _items.value = core.trash() }

    fun restore(ids: List<String>) = action { core.restore(ids) }
    fun purge(ids: List<String>) = action { core.purge(ids) }
    fun empty() = action { core.purge(_items.value.map { it.id }) }
}
