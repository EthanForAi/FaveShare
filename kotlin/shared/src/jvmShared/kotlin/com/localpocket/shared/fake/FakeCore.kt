package com.localpocket.shared.fake

import com.localpocket.core.*
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.asSharedFlow
import java.io.File
import java.util.UUID

/**
 * In-memory [FaveCore] for state-holder tests and Compose previews. Mirrors `MockCore.swift`:
 * the same validation rules as the real core (blank notes, unknown ids, tag cleaning, default
 * titles, collection sub-trees, Recently Deleted), seeded with the same sample library.
 *
 * Two fakes joined with [link] sync with each other: changes are delivered at once while both
 * sides allow the network and sync is not paused, and queue otherwise (flushed when the network
 * comes back or on [syncNow]) — deterministic, so tests need no waiting.
 */
class FakeCore(
    deviceName: String,
    val deviceKind: DeviceKind,
    seed: Boolean = true,
    hasGroup: Boolean = true,
    private val now: () -> Long = System::currentTimeMillis,
) : FaveCore {
    override val deviceId: String = newId()
    @Volatile private var name = deviceName
    override val deviceName: String get() = name

    private val lock = Any()
    private val favs = LinkedHashMap<String, Fav>()
    private val colls = LinkedHashMap<String, CollectionInfo>()
    private val clips = ArrayList<HistoryClip>()          // newest first
    /** History clip → the favorite it was saved as (like the core); the star shows while it is live. */
    private val clipFavorites = HashMap<String, String>()
    private val trashed = HashMap<String, Long>()
    private val purgedIds = HashSet<String>()
    private val deletedCollections = HashSet<String>()
    private val conflicts = HashMap<String, ConflictInfo>()
    private val clipThumbs = HashMap<String, ByteArray>()
    /** A clip's file here: the original (reference), the cached copy of copied image data, or a downloaded file. */
    private val clipFiles = HashMap<String, String>()
    /** Clip files this fake wrote (cached copies, downloads): deleted with the clip. Originals never are. */
    private val ownClipFiles = HashSet<String>()
    /** Local clips offered to the peer (a preview attached later follows them). */
    private val offeredClips = HashSet<String>()
    private val pendingClips = ArrayList<(FakeCore) -> Unit>()
    private var settings = Settings()
    private var networkAllowed = true
    private var foreground = true
    private var hasGroup = hasGroup
    private var password: String? = DEMO_PASSWORD
    private var pwNudge = false
    private var removed = false
    private var personName: String? = null
    private var autoPassword = false
    private var attempts = 5
    private var lastInvite: Invite? = null
    private var peer: FakeCore? = null
    private val pending = ArrayList<(FakeCore) -> Unit>()

    /** In a shared group with other people (demo). */
    var demoShared = false
    var demoNearby: List<NearbyDevice> = listOf(
        NearbyDevice("demo-iphone", "iPhone 17", DeviceKind.IPHONE, "4821", false),
        NearbyDevice("demo-mac", "MacBook Air", DeviceKind.MAC, "0937", true, canAskToJoin = true),
    )
    var demoInviteOutcome: InviteOutcome = InviteOutcome.JOINED
    var demoIncoming: IncomingInvite? = null
    private val outgoing = HashSet<ULong>()
    private var nextInvite = 1uL

    /** How many core calls ran (tests check that a state holder does not over-query). */
    @Volatile var favoritesCalls = 0
        private set

    private val filesDir: File by lazy { File(System.getProperty("java.io.tmpdir"), "FakeCore-${deviceId.take(8)}").apply { mkdirs() } }

    private data class Fav(
        var s: FavoriteSummary,
        var body: String? = null,
        var notes: String = "",
        var tags: List<String> = emptyList(),
        var filename: String? = null,
        var mime: String? = null,
        var keepOffline: Boolean = false,
        val created: Long,
        val origin: String,
    )

    companion object {
        const val DEMO_PASSWORD = "harbor-maple-71"
        /** The code a linked peer shows (fixed, so tests can type it). */
        const val DEMO_DEVICE_CODE = "K7Q2-M9XD"
        /** A declined asker hears Declined without a prompt for this long (lp-node DECLINE_MUTE). */
        const val DECLINE_MUTE_MS = 600_000L
        /** Like lp-store `CLIP_AUTO_DOWNLOAD_MAX_BYTES`: bigger images, videos and files from my other device wait for a tap. */
        const val CLIP_AUTO_DOWNLOAD_MAX_BYTES = 200L * 1_048_576

        fun newId(): String = UUID.randomUUID().toString().replace("-", "")

        /** Link two fakes so they sync with each other. */
        fun link(a: FakeCore, b: FakeCore) {
            a.peer = b
            b.peer = a
        }

        /** The core's rule: first non-empty line, at most 40 characters, cut at a word boundary + "…". */
        fun defaultTitle(body: String): String {
            val first = body.lines().map { it.trim() }.firstOrNull { it.isNotEmpty() } ?: ""
            val line = first.split(Regex("\\s+")).filter { it.isNotEmpty() }.joinToString(" ")
            if (line.length <= 40) return line
            val hard = line.substring(0, 40)
            val next = line[40]
            var cut = hard
            val sp = hard.lastIndexOf(' ')
            if (next.isLetterOrDigit() && sp >= 20) cut = hard.substring(0, sp)
            cut = cut.trimEnd { it.isWhitespace() || it in ",;:-–—.，、；：" }
            return "$cut…"
        }

        /** Trimmed, leading "#" removed, empty and duplicate tags dropped, sorted (as the core does). */
        fun cleanTags(tags: List<String>): List<String> =
            tags.map { it.trim().trimStart('#').trim() }.filter { it.isNotEmpty() }.distinct().sorted()

        /** The core's sanitize_name: control characters dropped, at most 64 characters, trimmed; "Device" when empty. */
        fun sanitizedName(name: String): String {
            val s = name.filterNot { it.isISOControl() }.take(64).trim()
            return s.ifEmpty { "Device" }
        }

        fun hasVisible(name: String): Boolean = name.any { !it.isISOControl() && !it.isWhitespace() }

        fun extensionFor(mime: String): String = when (mime.lowercase()) {
            "image/jpeg", "image/jpg" -> "jpg"
            "image/gif" -> "gif"
            "image/heic" -> "heic"
            "image/webp" -> "webp"
            "image/bmp" -> "bmp"
            "image/tiff" -> "tiff"
            else -> "png"
        }

        fun kindForExtension(ext: String): FavoriteKind = when (ext.lowercase()) {
            "png", "jpg", "jpeg", "gif", "heic", "webp" -> FavoriteKind.IMAGE
            "mp4", "mov", "m4v" -> FavoriteKind.VIDEO
            else -> FavoriteKind.FILE
        }
    }

    init {
        if (seed) seedSample()
    }

    // Events

    private val events = MutableSharedFlow<CoreEvent>(extraBufferCapacity = 1024, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    override fun events(): Flow<CoreEvent> = events.asSharedFlow()
    private fun emit(e: CoreEvent) { events.tryEmit(e) }

    // Sync simulation

    private val linked: Boolean get() = hasGroup && !removed && peer?.let { it.hasGroup && !it.removed } == true
    private val canSend: Boolean get() = linked && networkAllowed && !settings.syncPaused && (peer?.networkAllowed ?: false)

    private fun replicate(ids: List<String>, change: (FakeCore) -> Unit) {
        if (!linked) return
        synchronized(lock) {
            for (id in ids) favs[id]?.let { it.s = it.s.copy(delivery = if (canSend) DeliveryState.SENDING else DeliveryState.WAITING) }
            pending.add(change)
        }
        emit(CoreEvent.LibraryChanged)
        flush()
    }

    private fun flush() {
        val p = peer ?: return
        if (!canSend) return
        flushClips(p)
        val work = synchronized(lock) { ArrayList(pending).also { pending.clear() } }
        if (work.isEmpty()) return
        for (w in work) w(p)
        synchronized(lock) {
            for (f in favs.values) if (f.s.delivery == DeliveryState.SENDING || f.s.delivery == DeliveryState.WAITING) {
                f.s = f.s.copy(delivery = if (conflicts[f.s.id] == null) DeliveryState.SYNCED else DeliveryState.CONFLICT)
            }
        }
        p.emit(CoreEvent.LibraryChanged)
        emit(CoreEvent.LibraryChanged)
        emit(CoreEvent.SyncStatusChanged)
    }

    private fun receive(f: Fav, fromName: String, announce: Boolean) {
        var s = f.s.copy(delivery = DeliveryState.SYNCED)
        val phone = deviceKind == DeviceKind.IPHONE || deviceKind == DeviceKind.IPAD || deviceKind == DeviceKind.ANDROID
        val limit = settings.phoneAutoDownloadMB
        if (phone && limit >= 0 && !s.kind.isTextual && (s.byteSize ?: 0) > limit.toLong() * 1_048_576) s = s.copy(localState = AssetLocalState.REMOTE)
        synchronized(lock) { favs[s.id] = f.copy(s = s) }
        if (announce) emit(CoreEvent.ItemArrived(s.id, s.title, fromName))
    }

    /** A conflict on [id] (two versions of the body, or of the title), for previews and conflict-card tests. */
    fun simulateConflict(id: String, otherDevice: String, otherText: String, field: String = "body") {
        synchronized(lock) {
            val f = favs[id] ?: throw CoreError.NotFound()
            conflicts[id] = ConflictInfo(field, ConflictVersion(deviceName, f.s.updatedAtMs, if (field == "title") f.s.title else f.body ?: ""), ConflictVersion(otherDevice, now(), otherText))
            f.s = f.s.copy(delivery = DeliveryState.CONFLICT)
        }
        emit(CoreEvent.LibraryChanged)
    }

    // Favorites

    override suspend fun favorites(query: FavoriteQuery): List<FavoriteSummary> {
        favoritesCalls++
        val terms = query.text.lowercase().split(Regex("\\s+")).filter { it.isNotEmpty() }
        val collectionId = query.collectionId?.takeIf { it.isNotBlank() }
        val all = synchronized(lock) {
            favs.values.filter { f ->
                trashed[f.s.id] == null &&
                    (if (collectionId == null) (!query.unsortedOnly || f.s.collectionId == null) else f.s.collectionId == collectionId) &&
                    query.kind.matches(f.s.kind) &&
                    (terms.isEmpty() || listOf(f.s.title, f.body ?: "", f.notes, f.tags.joinToString(" "), f.filename ?: "")
                        .joinToString(" ").lowercase().let { hay -> terms.all { it in hay } })
            }.map { it.s }
        }
        return all.sortedWith(compareByDescending<FavoriteSummary> { it.pinned }.thenByDescending { it.updatedAtMs })
            .drop(maxOf(0, query.offset)).take(maxOf(0, query.limit))
    }

    override suspend fun favorite(id: String): FavoriteDetail {
        val f = synchronized(lock) { favs[id] } ?: throw CoreError.NotFound()
        val here = if (f.s.localState == AssetLocalState.REMOTE) DeliveryCode.DOWNLOADS_WHEN_OPENED else DeliveryCode.SAVED_HERE
        val deliveries = arrayListOf(DeviceDelivery(deviceId, deviceName, deviceKind, true, CoreText.delivery(here), true, here))
        val other = peer
        if (hasGroup && other != null) {
            val code = when (f.s.delivery) {
                DeliveryState.SYNCED -> DeliveryCode.UP_TO_DATE
                DeliveryState.SENDING -> DeliveryCode.SENDING
                DeliveryState.WAITING -> DeliveryCode.WAITING_FOR_WIFI
                DeliveryState.CONFLICT -> DeliveryCode.DIFFERENT_VERSION
                DeliveryState.ONLY_HERE -> DeliveryCode.NOT_PAIRED
            }
            deliveries.add(DeviceDelivery(other.deviceId, other.deviceName, other.deviceKind, false, CoreText.delivery(code), f.s.delivery == DeliveryState.SYNCED, code))
        }
        val path = if (f.s.localState == AssetLocalState.LOCAL && !f.s.kind.isTextual) fileFor(f) else null
        return synchronized(lock) {
            FavoriteDetail(
                summary = f.s, body = f.body, notes = f.notes, tags = f.tags, filename = f.filename, mime = f.mime, info = null,
                filePath = path, keepOffline = f.keepOffline, createdAtMs = f.created, originDeviceName = f.origin,
                deliveries = deliveries, conflict = conflicts[id],
                team = f.s.collectionId?.let { colls[it]?.team } ?: false,
            )
        }
    }

    private fun fileFor(f: Fav): String {
        val file = File(filesDir, f.filename ?: f.s.id)
        if (!file.exists()) file.writeText("FaveShare sample file: ${f.s.title}")
        return file.path
    }

    private fun add(f: Fav, announce: Boolean = true): String {
        val fav = f.copy(s = f.s.copy(delivery = if (linked) DeliveryState.SENDING else DeliveryState.ONLY_HERE))
        synchronized(lock) { favs[fav.s.id] = fav }
        emit(CoreEvent.LibraryChanged)
        val from = deviceName
        replicate(listOf(fav.s.id)) { it.receive(fav.copy(), from, announce) }
        return fav.s.id
    }

    private fun summary(kind: FavoriteKind, title: String, subtitle: String, coll: String?): FavoriteSummary =
        FavoriteSummary(newId(), kind, title, subtitle, coll, false, DeliveryState.ONLY_HERE,
            if (kind.isTextual) AssetLocalState.NONE else AssetLocalState.LOCAL, null, null, now())

    private fun blankError(kind: FavoriteKind?): CoreError =
        CoreError.Invalid(if (kind == FavoriteKind.LINK) CoreText.l("Add a link first.") else CoreText.l("Write something first."))

    override suspend fun createText(title: String?, body: String, kind: FavoriteKind, collectionId: String?): String {
        val trimmed = body.trim()
        if (trimmed.isEmpty()) throw blankError(kind)
        if (!kind.isTextual) throw CoreError.Invalid(CoreText.l("Only text, links and code can be typed in."))
        val c = existingCollection(collectionId)
        val given = title?.trim().orEmpty()
        val t = given.ifEmpty { defaultTitle(trimmed) }
        return add(Fav(summary(kind, t, oneLine(trimmed), c), body = trimmed, created = now(), origin = deviceName))
    }

    /** Like the core: an empty id means Unsorted, an id that is not a collection is NotFound. */
    private fun existingCollection(id: String?): String? {
        if (id == null || id.isBlank()) return null
        if (synchronized(lock) { colls[id] } == null) throw CoreError.NotFound()
        return id
    }

    private fun requireFavorites(ids: List<String>, purgedIsNotFound: Boolean = false) {
        val ok = synchronized(lock) { ids.all { favs[it] != null || (!purgedIsNotFound && it in purgedIds) } }
        if (!ok) throw CoreError.NotFound()
    }

    private fun subtree(id: String): List<String> {
        val all = arrayListOf(id)
        var i = 0
        while (i < all.size) {
            val parent = all[i]
            all.addAll(colls.values.filter { it.parentId == parent && it.id !in all }.map { it.id })
            i++
        }
        return all
    }

    override suspend fun importFile(path: String, title: String?, collectionId: String?): SaveResult {
        val file = File(path)
        if (!file.isFile) throw CoreError.SourceMissing()
        val size = file.length()
        val kind = kindForExtension(file.extension)
        val c = existingCollection(collectionId)
        val dup = synchronized(lock) { favs.values.firstOrNull { it.filename == file.name && it.s.byteSize == size && trashed[it.s.id] == null } }
        val given = title?.trim().orEmpty()
        val s = summary(kind, given.ifEmpty { file.name }, "${CoreText.kindWord(kind)} · ${CoreText.bytes(size)}", c)
            .copy(byteSize = size, localState = AssetLocalState.LOCAL)
        val id = add(Fav(s, filename = file.name, created = now(), origin = deviceName))
        val dupName = dup?.let { d -> synchronized(lock) { d.s.collectionId?.let { colls[it]?.name } } ?: CoreText.unsorted }
        return SaveResult(id, dupName)
    }

    private fun mutate(ids: List<String>, body: (Fav) -> Unit) {
        synchronized(lock) {
            for (id in ids) favs[id]?.let { body(it); it.s = it.s.copy(updatedAtMs = now()) }
        }
        emit(CoreEvent.LibraryChanged)
        replicate(ids) { p -> synchronized(p.lock) { for (id in ids) p.favs[id]?.let(body) } }
    }

    override suspend fun update(id: String, title: String?, body: String?, notes: String?) {
        requireFavorites(listOf(id), purgedIsNotFound = true)
        if (body != null && body.isBlank()) throw blankError(synchronized(lock) { favs[id]?.s?.kind })
        mutate(listOf(id)) { f ->
            if (title != null) f.s = f.s.copy(title = title)
            if (body != null) { f.body = body; f.s = f.s.copy(subtitle = oneLine(body)) }
            if (notes != null) f.notes = notes
        }
    }

    override suspend fun saveEdit(start: FavoriteDetail, title: String?, body: String?, notes: String?) {
        val (otherTitle, other) = synchronized(lock) { favs[start.id]?.let { it.s.title to it.body } } ?: (null to null)
        update(start.id, title, body, notes)
        // One conflict at a time here, a text before a title; the other version always comes from the iPhone.
        if (body != null && other != null && other != body && other !in start.shownBodies) simulateConflict(start.id, "iPhone", other)
        else if (title != null && otherTitle != null && otherTitle != title && otherTitle !in start.shownTitles) simulateConflict(start.id, "iPhone", otherTitle, "title")
    }

    override suspend fun setTags(id: String, tags: List<String>) {
        requireFavorites(listOf(id))
        val clean = cleanTags(tags)
        mutate(listOf(id)) { it.tags = clean }
    }

    override suspend fun move(ids: List<String>, toCollection: String?) {
        requireFavorites(ids)
        val c = existingCollection(toCollection)
        mutate(ids) { it.s = it.s.copy(collectionId = c) }
    }

    override suspend fun setPinned(id: String, pinned: Boolean) {
        requireFavorites(listOf(id))
        mutate(listOf(id)) { it.s = it.s.copy(pinned = pinned) }
    }

    override suspend fun delete(ids: List<String>) {
        requireFavorites(ids)
        val t = now()
        // Items already in Recently Deleted keep their deletion time.
        val live = synchronized(lock) { ids.filter { favs[it] != null && trashed[it] == null }.onEach { trashed[it] = t } }
        emit(CoreEvent.LibraryChanged)
        replicate(live) { p -> synchronized(p.lock) { live.forEach { p.trashed[it] = t } } }
    }

    override suspend fun restore(ids: List<String>) {
        requireFavorites(ids)
        // An item whose collection was deleted meanwhile comes back in Unsorted.
        val apply: (FakeCore) -> Unit = { m ->
            synchronized(m.lock) {
                for (id in ids) if (m.trashed.remove(id) != null) {
                    val f = m.favs[id]
                    if (f != null && f.s.collectionId != null && m.colls[f.s.collectionId] == null) f.s = f.s.copy(collectionId = null)
                }
            }
        }
        apply(this)
        emit(CoreEvent.LibraryChanged)
        replicate(ids, apply)
    }

    override suspend fun purge(ids: List<String>) {
        requireFavorites(ids)
        val gone = synchronized(lock) { ids.filter { trashed[it] != null } }
        val apply: (FakeCore) -> Unit = { m -> synchronized(m.lock) { gone.forEach { m.trashed.remove(it); m.favs.remove(it); m.purgedIds.add(it) } } }
        apply(this)
        emit(CoreEvent.LibraryChanged)
        replicate(emptyList(), apply)
    }

    override suspend fun trash(): List<TrashItem> = synchronized(lock) {
        trashed.mapNotNull { (id, at) ->
            favs[id]?.let { f -> TrashItem(id, f.s.kind, f.s.title, at, maxOf(0, 30 - ((now() - at) / 86_400_000).toInt())) }
        }.sortedByDescending { it.deletedAtMs }
    }

    override suspend fun resolveConflict(favoriteId: String, choice: ConflictChoice) {
        val c = synchronized(lock) { conflicts[favoriteId] } ?: throw CoreError.NotFound()
        when (choice) {
            ConflictChoice.A -> {}
            ConflictChoice.B -> if (c.field == "title") mutate(listOf(favoriteId)) { it.s = it.s.copy(title = c.b.text) }
                else mutate(listOf(favoriteId)) { it.body = c.b.text; it.s = it.s.copy(subtitle = oneLine(c.b.text)) }
            ConflictChoice.KEEP_BOTH -> {
                val f = synchronized(lock) { favs.getValue(favoriteId) }
                add(Fav(summary(f.s.kind, f.s.title, oneLine(c.b.text), f.s.collectionId), body = c.b.text, created = now(), origin = c.b.deviceName))
            }
        }
        synchronized(lock) {
            conflicts.remove(favoriteId)
            favs[favoriteId]?.let { it.s = it.s.copy(delivery = if (linked) DeliveryState.SYNCED else DeliveryState.ONLY_HERE) }
        }
        emit(CoreEvent.LibraryChanged)
    }

    override suspend fun duplicateSuggestions(): List<DuplicateGroup> = emptyList()

    // Collections

    override suspend fun collections(): List<CollectionInfo> = synchronized(lock) {
        colls.values.map { c -> c.copy(count = favs.values.count { it.s.collectionId == c.id && trashed[it.s.id] == null }) }
            .sortedWith(compareBy<CollectionInfo> { it.name.lowercase() }.thenBy { it.name }.thenBy { it.id })
    }

    private fun collectionName(raw: String): String = raw.trim().ifEmpty { throw CoreError.Invalid(CoreText.l("Give the collection a name.")) }

    override suspend fun createCollection(name: String, parentId: String?): String {
        val n = collectionName(name)
        val parent = existingCollection(parentId)
        val id = newId()
        // A collection made inside a Team collection is shared too.
        val c = synchronized(lock) {
            CollectionInfo(id, n, parent, colls.size % 6, 0, parent?.let { colls[it]?.team } ?: false).also { colls[id] = it }
        }
        emit(CoreEvent.LibraryChanged)
        replicate(emptyList()) { p -> synchronized(p.lock) { p.colls[id] = c } }
        return id
    }

    override suspend fun renameCollection(id: String, name: String) {
        val n = collectionName(name)
        existingCollection(id) ?: throw CoreError.NotFound()
        val apply: (FakeCore) -> Unit = { m -> synchronized(m.lock) { m.colls[id]?.let { m.colls[id] = it.copy(name = n) } } }
        apply(this)
        emit(CoreEvent.LibraryChanged)
        replicate(emptyList(), apply)
    }

    override suspend fun setCollectionTeam(id: String, team: Boolean) {
        existingCollection(id) ?: throw CoreError.NotFound()
        val all = synchronized(lock) { subtree(id) }
        val apply: (FakeCore) -> Unit = { m -> synchronized(m.lock) { all.forEach { k -> m.colls[k]?.let { m.colls[k] = it.copy(team = team) } } } }
        apply(this)
        emit(CoreEvent.LibraryChanged)
        replicate(emptyList(), apply)
    }

    override suspend fun deleteCollection(id: String, deleteContents: Boolean) {
        if (synchronized(lock) { id in deletedCollections }) return
        existingCollection(id) ?: throw CoreError.NotFound()
        val all = synchronized(lock) { subtree(id) }
        val members = synchronized(lock) { favs.values.filter { f -> f.s.collectionId in all && trashed[f.s.id] == null }.map { it.s.id } }
        if (deleteContents) delete(members) else move(members, null)
        val apply: (FakeCore) -> Unit = { m -> synchronized(m.lock) { all.forEach { m.colls.remove(it); m.deletedCollections.add(it) } } }
        apply(this)
        emit(CoreEvent.LibraryChanged)
        replicate(emptyList(), apply)
    }

    // Files

    override suspend fun ensureLocal(favoriteId: String): AssetLocalState {
        val f = synchronized(lock) { favs[favoriteId] } ?: throw CoreError.NotFound()
        if (f.s.localState != AssetLocalState.REMOTE && f.s.localState != AssetLocalState.DOWNLOADING) return f.s.localState
        if (!networkAllowed) throw CoreError.NetworkNotAllowed()
        if (f.s.localState != AssetLocalState.REMOTE) return f.s.localState
        // The fake downloads instantly.
        synchronized(lock) { f.s = f.s.copy(localState = AssetLocalState.LOCAL) }
        emit(CoreEvent.TransferFinished(favoriteId, true))
        emit(CoreEvent.LibraryChanged)
        return AssetLocalState.REMOTE
    }

    override suspend fun setKeepOffline(favoriteId: String, keep: Boolean) {
        requireFavorites(listOf(favoriteId))
        synchronized(lock) { favs[favoriteId]?.keepOffline = keep }
        emit(CoreEvent.LibraryChanged)
    }

    override suspend fun filePath(favoriteId: String): String? {
        val f = synchronized(lock) { favs[favoriteId] } ?: throw CoreError.NotFound()
        return if (f.s.localState == AssetLocalState.LOCAL && !f.s.kind.isTextual) fileFor(f) else null
    }

    // History

    override suspend fun history(search: String): List<HistoryClip> {
        val n = search.trim().lowercase()
        val found = synchronized(lock) {
            clips.filter { n.isEmpty() || n in it.text.lowercase() }.map { c ->
                val fav = liveFavorite(c.id)
                c.copy(favorited = fav != null,
                    favoriteTeam = fav?.let { favs[it]?.s?.collectionId }?.let { colls[it]?.team } ?: false)
            }
        }
        return found.filter { it.pinned } + found.filter { !it.pinned }
    }

    /** The clip's favorite while it is live (not in Recently Deleted, not purged). Call under `lock`. */
    private fun liveFavorite(clipId: String): String? =
        clipFavorites[clipId]?.takeIf { favs[it] != null && trashed[it] == null }

    override suspend fun saveClips(ids: List<String>, toCollection: String?): SaveClipsResult {
        val target = existingCollection(toCollection)
        var r = SaveClipsResult()
        for (clipId in ids.distinct()) {
            val c = synchronized(lock) { clips.firstOrNull { it.id == clipId } }
            if (c == null) { r = r.copy(missing = r.missing + 1); continue }
            val fav = synchronized(lock) { liveFavorite(clipId) }
            if (fav != null) {
                r = if (synchronized(lock) { favs[fav]?.s?.collectionId } == target) {
                    r.copy(alreadyThere = r.alreadyThere + 1, favoriteIds = r.favoriteIds + fav)
                } else {
                    move(listOf(fav), target)
                    emit(CoreEvent.HistoryChanged)
                    r.copy(moved = r.moved + 1, favoriteIds = r.favoriteIds + fav)
                }
                continue
            }
            if (c.receivedFile?.downloaded == false) { r = r.copy(notDownloaded = r.notDownloaded + 1); continue }
            if (c.sourceMissing || c.nameOnly) { r = r.copy(missing = r.missing + 1); continue }
            r = try {
                val saved = favoriteFromHistory(clipId)
                if (target != null) move(listOf(saved.favoriteId), target)
                r.copy(saved = r.saved + 1, favoriteIds = r.favoriteIds + saved.favoriteId)
            } catch (e: CoreError.SourceMissing) {
                r.copy(missing = r.missing + 1)
            } catch (e: CoreError) {
                r.copy(failed = r.failed + 1)
            }
        }
        return r
    }

    override suspend fun unfavoriteClip(id: String): String? {
        if (synchronized(lock) { clips.none { it.id == id } }) throw CoreError.NotFound()
        val fav = synchronized(lock) { liveFavorite(id) } ?: return null
        delete(listOf(fav))
        emit(CoreEvent.HistoryChanged)
        return fav
    }

    override suspend fun recordClip(clip: NewClip): String? {
        if (!settings.historyEnabled) return null
        val id = newId()
        var nameOnly = false
        val (kind, text, size, stored) = when (val c = clip.content) {
            is NewClip.Content.Text -> Quad(FavoriteKind.TEXT, c.text, c.text.encodeToByteArray().size.toLong(), CoreText.storedTextCharacters(c.text.length))
            is NewClip.Content.Link -> Quad(FavoriteKind.LINK, c.text, c.text.encodeToByteArray().size.toLong(), CoreText.storedTextBytes(c.text.encodeToByteArray().size.toLong()))
            is NewClip.Content.Code -> Quad(FavoriteKind.CODE, c.text, c.text.encodeToByteArray().size.toLong(), CoreText.storedTextCharacters(c.text.length))
            is NewClip.Content.ImageData -> Quad(FavoriteKind.IMAGE, CoreText.kindWord(FavoriteKind.IMAGE), c.bytes.size.toLong(), CoreText.storedCachedCopy(CoreText.bytes(c.bytes.size.toLong())))
            is NewClip.Content.File -> {
                nameOnly = c.nameOnly
                val f = File(c.path)
                Quad(kindForExtension(f.extension), f.name, f.takeIf { it.isFile }?.length(), if (c.nameOnly) CoreText.storedNameOnly else CoreText.storedReference)
            }
        }
        // A repeat is the same content as the latest clip: same kind, text and size.
        synchronized(lock) {
            val first = clips.firstOrNull()
            if (first != null && first.kind == kind && first.text == text && first.byteSize == size) {
                clips[0] = first.copy(copiedAtMs = now())
                null
            } else Unit
        } ?: run { emit(CoreEvent.HistoryChanged); return null }
        // Like the real core: image data is kept as a cached copy, a file as a reference to the original.
        val file = when (val ct = clip.content) {
            is NewClip.Content.ImageData -> File(filesDir, "clip-$id.${extensionFor(ct.mime)}").also { it.writeBytes(ct.bytes) }.path
            is NewClip.Content.File -> ct.path.takeIf { !ct.nameOnly }
            else -> null
        }
        val c = HistoryClip(id, kind, text, clip.sourceApp, now(), size, stored, false, false, false, nameOnly)
        synchronized(lock) {
            clips.add(0, c)
            if (file != null) clipFiles[id] = file
            if (clip.content is NewClip.Content.ImageData && file != null) ownClipFiles.add(file)
        }
        emit(CoreEvent.HistoryChanged)
        offerClip(c)
        return c.id
    }

    // Clipboard sharing with the linked peer (my own other device), like lp-store clips.rs:
    // text arrives like a local copy; an image or file arrives as name, size and preview
    // (clipContent is Unavailable until the file is here). Like lp-store clip_auto.rs it then
    // downloads by itself when it qualifies; otherwise downloadClip brings it. A preview attached
    // after the clip follows it. Delivered at once while the peer is reachable, queued otherwise.

    private val sharesClips: Boolean get() = settings.clipboardSync && settings.historyEnabled
    private val clipTtlMs: Long get() = maxOf(1, settings.clipFileMinutes).toLong() * 60_000

    private fun offerClip(c: HistoryClip) {
        if (!linked || !sharesClips) return
        if (!c.kind.isTextual && synchronized(lock) { clipFiles[c.id] }?.let { File(it).isFile } != true) return
        val from = deviceName
        synchronized(lock) {
            offeredClips.add(c.id)
            val thumb = clipThumbs[c.id]
            pendingClips.add { p -> p.receiveClip(c, from, thumb) }
        }
        flush()
    }

    private fun flushClips(p: FakeCore) {
        val work = synchronized(lock) { ArrayList(pendingClips).also { pendingClips.clear() } }
        for (w in work) w(p)
        // Files I asked for while the peer was away.
        val wanted = synchronized(lock) { clips.filter { it.receivedFile?.let { r -> r.requested && !r.downloaded } == true }.map { it.id } }
        for (id in wanted) fetchClip(id, p)
    }

    private fun receiveClip(o: HistoryClip, fromName: String, thumb: ByteArray?) {
        if (!sharesClips) return
        val ttl = clipTtlMs
        if (!o.kind.isTextual && o.copiedAtMs + ttl < now()) return
        synchronized(lock) {
            if (clips.any { it.id == o.id }) return
            val r = o.copy(sourceApp = null, pinned = false, sourceMissing = false, favorited = false, nameOnly = false, fromDevice = fromName,
                storedAs = if (o.kind.isTextual) o.storedAs else CoreText.storedExpired,
                receivedFile = if (o.kind.isTextual) null else ReceivedFile(requested = false, downloaded = false, expiresAtMs = o.copiedAtMs + ttl))
            val at = clips.indexOfFirst { it.copiedAtMs < r.copiedAtMs }.let { if (it < 0) clips.size else it }
            clips.add(at, r)
            if (thumb != null && !o.kind.isTextual) clipThumbs[o.id] = thumb
        }
        emit(CoreEvent.HistoryChanged)
        autoDownloadClips()
    }

    /** The automatic-download cap ([CLIP_AUTO_DOWNLOAD_MAX_BYTES]). Tests lower it so a small file stands in for
     *  one over 200 MB (a computer has no setting that holds files back). */
    var clipAutoDownloadMaxBytes: Long = CLIP_AUTO_DOWNLOAD_MAX_BYTES

    /** Like lp-store `clip_auto_download_limit`: a computer takes up to the cap; a phone also follows
     *  "Download automatically" (-1 Always = the cap, 0 = nothing by itself). */
    private val clipAutoDownloadLimit: Long get() {
        val phone = deviceKind == DeviceKind.IPHONE || deviceKind == DeviceKind.IPAD || deviceKind == DeviceKind.ANDROID
        val cap = clipAutoDownloadMaxBytes
        if (!phone) return cap
        val mb = settings.phoneAutoDownloadMB
        return if (mb < 0) cap else minOf(mb.toLong() * 1_048_576, cap)
    }

    /** Like lp-store `auto_download_clips`: every received image, video or file still in its window,
     *  not requested or downloaded yet and no bigger than the limit becomes wanted and is fetched now if
     *  the peer is reachable (else when it is back). Needs clipboard sharing and History on. Never
     *  touches any clipboard. */
    private fun autoDownloadClips() {
        if (!sharesClips) return
        val limit = clipAutoDownloadLimit
        if (limit <= 0) return
        val ttl = clipTtlMs
        val t = now()
        val ids = synchronized(lock) {
            clips.indices.filter { i ->
                val c = clips[i]
                val r = c.receivedFile
                r != null && !r.requested && !r.downloaded && !c.sent && c.copiedAtMs + ttl >= t && (c.byteSize ?: Long.MAX_VALUE) <= limit
            }.map { i -> clips[i] = clips[i].copy(receivedFile = clips[i].receivedFile!!.copy(requested = true)); clips[i].id }
        }
        if (ids.isEmpty()) return
        emit(CoreEvent.HistoryChanged)
        val p = peer
        if (p != null && canSend) for (id in ids) fetchClip(id, p)
    }

    /** The preview came later than the offer: kept only for a received clip without one. */
    private fun receiveClipPreview(id: String, jpeg: ByteArray) {
        val set = synchronized(lock) {
            val c = clips.firstOrNull { it.id == id }
            if (c?.fromDevice != null && clipThumbs[id] == null) { clipThumbs[id] = jpeg; true } else false
        }
        if (set) emit(CoreEvent.HistoryChanged)
    }

    /** Brings a wanted file from [p] (the normal file transfer), if it still has it. */
    private fun fetchClip(id: String, p: FakeCore) {
        val src = synchronized(p.lock) { p.clipFiles[id] }?.let(::File)?.takeIf { it.isFile } ?: return
        val dst = File(filesDir, "received-$id-${src.name}")
        runCatching { src.copyTo(dst, overwrite = true) }.getOrElse { return }
        synchronized(lock) {
            val i = clips.indexOfFirst { it.id == id }
            if (i < 0) { dst.delete(); return }
            clips[i] = clips[i].copy(receivedFile = ReceivedFile(requested = true, downloaded = true, expiresAtMs = now() + clipTtlMs))
            clipFiles[id] = dst.path
            ownClipFiles.add(dst.path)
        }
        emit(CoreEvent.HistoryChanged)
    }

    private fun forgetClipFiles(ids: Collection<String>) {
        val gone = synchronized(lock) {
            ids.mapNotNull { id -> clipThumbs.remove(id); offeredClips.remove(id); clipFiles.remove(id)?.takeIf { ownClipFiles.remove(it) } }
        }
        for (f in gone) File(f).delete()
    }

    private data class Quad(val kind: FavoriteKind, val text: String, val size: Long?, val stored: String)

    override suspend fun favoriteFromHistory(clipId: String): SaveResult {
        val c = synchronized(lock) { clips.firstOrNull { it.id == clipId } } ?: throw CoreError.NotFound()
        if (c.sourceMissing || c.nameOnly) throw CoreError.SourceMissing()
        val id = if (c.kind.isTextual) createText(null, c.text, c.kind, null) else {
            val s = summary(c.kind, c.text, "${CoreText.kindWord(c.kind)} · ${CoreText.bytes(c.byteSize ?: 0)}", null)
                .copy(byteSize = c.byteSize, localState = AssetLocalState.LOCAL)
            add(Fav(s, filename = c.text, created = now(), origin = deviceName))
        }
        synchronized(lock) { clipFavorites[clipId] = id }
        emit(CoreEvent.HistoryChanged)
        val dup = synchronized(lock) { favs.values.firstOrNull { it.s.id != id && it.s.title == c.text && trashed[it.s.id] == null } }
        return SaveResult(id, dup?.let { d -> synchronized(lock) { d.s.collectionId?.let { colls[it]?.name } } ?: CoreText.unsorted })
    }

    override suspend fun setClipPinned(id: String, pinned: Boolean) {
        synchronized(lock) {
            val i = clips.indexOfFirst { it.id == id }
            if (i < 0) throw CoreError.NotFound()
            clips[i] = clips[i].copy(pinned = pinned)
        }
        emit(CoreEvent.HistoryChanged)
    }

    override suspend fun removeClips(ids: List<String>) {
        synchronized(lock) { clips.removeAll { it.id in ids } }
        forgetClipFiles(ids)
        emit(CoreEvent.HistoryChanged)
    }

    override suspend fun clearHistory() {
        val gone = synchronized(lock) { clips.filter { !it.pinned }.map { it.id }.also { ids -> clips.removeAll { it.id in ids } } }
        forgetClipFiles(gone)
        emit(CoreEvent.HistoryChanged)
    }

    /** Like the real core: text; a received file only once downloaded; else the cached copy or the original if it is still there. */
    override suspend fun clipContent(id: String): ClipContent {
        val (c, path) = synchronized(lock) { (clips.firstOrNull { it.id == id } ?: throw CoreError.NotFound()) to clipFiles[id] }
        if (c.kind.isTextual) return ClipContent.Text(c.text)
        if (c.fromDevice != null) return if (c.receivedFile?.downloaded == true && path != null && File(path).isFile) ClipContent.File(path) else ClipContent.Unavailable
        if (c.nameOnly || c.sourceMissing || path == null) return ClipContent.Unavailable
        if (File(path).exists()) return ClipContent.File(path)
        val own = synchronized(lock) { path in ownClipFiles }
        if (!own) {
            // The original moved or was deleted (RustFaveCore marks the clip).
            synchronized(lock) { val i = clips.indexOfFirst { it.id == id }; if (i >= 0) clips[i] = clips[i].copy(sourceMissing = true, storedAs = CoreText.storedReferenceMissing) }
            emit(CoreEvent.HistoryChanged)
        }
        return ClipContent.Unavailable
    }

    // Clipboard batches (like the real core: docs/batch-clipboard.md)

    /** What the app told this fake about the clipboard, in order, for tests: "batch N", "written S", "changed S". */
    val clipboardLog: MutableList<String> = java.util.Collections.synchronizedList(ArrayList())
    data class ClipboardBatch(val files: List<ClipboardFile>, val change: Long?, val replaced: Boolean)
    /** The batch on the clipboard (or replaced, waiting for its grace period). */
    @Volatile var clipboardBatch: ClipboardBatch? = null; private set
    private var batches = 0
    /** How long after a send the next one joins its batch (the real core: 1 minute); tests shorten it. */
    @Volatile var clipboardJoinMs: Long = 60_000
    /** When the batch on the clipboard last took a send (null: not made by sends), and its folder. */
    private var batchSentAt: Long? = null
    private var batchDir: File? = null

    override suspend fun filesForClipboard(ids: List<String>): List<ClipboardFile> = makeBatch(ids, sent = false)

    override suspend fun filesForSentClipboard(ids: List<String>): List<ClipboardFile> = makeBatch(ids, sent = true)

    private suspend fun makeBatch(ids: List<String>, sent: Boolean): List<ClipboardFile> {
        val now = System.currentTimeMillis()
        val joined = synchronized(lock) {
            val b = clipboardBatch
            val at = batchSentAt
            if (sent && b != null && !b.replaced && at != null && now - at <= clipboardJoinMs) b.files else null
        }
        val dir = (if (joined != null) batchDir else null) ?: File(filesDir, "batch-${synchronized(lock) { ++batches }}").apply { mkdirs() }
        val taken = HashSet<String>(joined.orEmpty().map { File(it.path).name.lowercase() })
        val out = ids.mapNotNull { id ->
            val c = synchronized(lock) { clips.firstOrNull { it.id == id } } ?: return@mapNotNull null
            if (c.kind.isTextual || c.fromDevice == null) return@mapNotNull null
            val src = (runCatching { clipContent(id) }.getOrNull() as? ClipContent.File)?.path?.let(::File) ?: return@mapNotNull null
            // Unique within the batch ("Photo.jpg", "Photo 2.jpg"), ignoring case, like the core.
            var name = src.name
            var k = 2
            while (name.lowercase() in taken) { name = if (src.extension.isEmpty()) "${src.nameWithoutExtension} $k" else "${src.nameWithoutExtension} $k.${src.extension}"; k++ }
            taken.add(name.lowercase())
            val dst = File(dir, name)
            src.copyTo(dst, overwrite = true)
            ClipboardFile(id, dst.path, true)
        }
        if (out.isEmpty()) {
            clipboardLog.add("batch 0")
            if (joined == null) dir.delete()
            return out
        }
        val all = joined.orEmpty() + out
        clipboardLog.add(if (joined == null) "batch ${out.size}" else "joined ${out.size} to ${all.size}")
        synchronized(lock) {
            clipboardBatch = ClipboardBatch(all, null, false)
            batchDir = dir
            batchSentAt = if (sent) now else null
        }
        return all
    }

    override suspend fun clipboardWritten(change: Long) {
        clipboardLog.add("written $change")
        clipboardBatch?.let { if (!it.replaced) clipboardBatch = it.copy(change = change) }
    }

    override suspend fun clipboardChanged(change: Long) {
        clipboardLog.add("changed $change")
        clipboardBatch?.let { if (!it.replaced && it.change != change) clipboardBatch = it.copy(replaced = true) }
    }

    /** A received file: wanted, then brought from the peer at once if it is reachable (else when it is back). */
    override suspend fun downloadClip(id: String) {
        val c = synchronized(lock) { clips.firstOrNull { it.id == id } } ?: throw CoreError.NotFound()
        val r = c.receivedFile ?: throw CoreError.Invalid("not a file from another device")
        if (!r.downloaded) {
            if (c.copiedAtMs + clipTtlMs < now()) throw CoreError.NotFound()
            synchronized(lock) { val i = clips.indexOfFirst { it.id == id }; if (i >= 0) clips[i] = clips[i].copy(receivedFile = r.copy(requested = true)) }
            val p = peer
            if (p != null && canSend) fetchClip(id, p)
        }
        emit(CoreEvent.HistoryChanged)
    }

    override suspend fun setClipThumbnail(id: String, jpeg: ByteArray) {
        if (jpeg.isEmpty() || jpeg.size > 24 * 1024) throw CoreError.Invalid("preview too large")
        val follow = synchronized(lock) {
            if (clips.any { it.id == id }) clipThumbs[id] = jpeg
            (id in offeredClips).also { if (it) pendingClips.add { p -> p.receiveClipPreview(id, jpeg) } }
        }
        emit(CoreEvent.HistoryChanged)
        if (follow) flush()
    }

    override suspend fun clipThumbnail(id: String): ByteArray? = synchronized(lock) { if (clips.any { it.id == id }) clipThumbs[id] else null }

    // Send to … (docs/protocol-send.md), like lp-node send.rs: my linked other device is the
    // target (teammates never are); the items land in its History as sent clips (no expiry, the
    // file already there) and it hears SentItemsArrived. Delivered at once, or thrown when the
    // device can't be reached.

    // Desktop clip → phone clipboard. The pick rule lives in the Rust core (lp-store
    // desktop_clip.rs); the fake answers what a test sets in [desktopClipAnswer], applying the
    // same gates: the setting on, clipboard sharing and History on, not applied yet.

    /** Tests: what [desktopClipForClipboard] answers while not applied (null = nothing to apply). */
    @Volatile var desktopClipAnswer: DesktopClip? = null
    /** Ids passed to [markDesktopClipApplied], in order. */
    val desktopClipsApplied: MutableList<String> = java.util.Collections.synchronizedList(ArrayList())
    /** How many times [desktopClipForClipboard] was asked. */
    @Volatile var desktopClipAsks = 0

    override suspend fun desktopClipForClipboard(): DesktopClip? {
        desktopClipAsks++
        if (!settings.desktopClipToClipboard || !sharesClips) return null
        val d = desktopClipAnswer ?: return null
        return if (d.clip.id in desktopClipsApplied) null else d
    }

    override suspend fun markDesktopClipApplied(id: String) {
        if (id !in desktopClipsApplied) desktopClipsApplied.add(id)
    }

    // Phone copy → computer clipboard. The rule lives in the Rust core (lp-store phone_clip.rs);
    // the fake answers what a test sets in [phoneClipAnswer] once, applying the same gates: the
    // setting, clipboard sharing and History on, not taken yet, no local change at or after it.

    /** Tests: what [takePhoneClipForClipboard] answers once (null = nothing to apply). */
    @Volatile var phoneClipAnswer: HistoryClip? = null
    /** Ids [takePhoneClipForClipboard] returned, in order. */
    val phoneClipsTaken: MutableList<String> = java.util.Collections.synchronizedList(ArrayList())
    /** The localChangeMs of each ask, in order. */
    val phoneClipAsks: MutableList<Long> = java.util.Collections.synchronizedList(ArrayList())

    override suspend fun takePhoneClipForClipboard(localChangeMs: Long): HistoryClip? {
        phoneClipAsks.add(localChangeMs)
        if (!settings.desktopClipToClipboard || !sharesClips) return null
        val c = phoneClipAnswer ?: return null
        if (c.id in phoneClipsTaken) return null
        if (localChangeMs > 0 && localChangeMs >= c.copiedAtMs) return null
        phoneClipsTaken.add(c.id)
        return c
    }

    /** Tests: emits HistoryChanged (a clip arrived). */
    fun simulateHistoryChanged() = emit(CoreEvent.HistoryChanged)

    /** Extra targets for previews and UI tests (not backed by a fake: sends to them use [sendHook] or succeed). */
    var demoSendTargets: List<SendTarget> = emptyList()
    /** Tests: decide a send's result (return an outcome or throw); null = the normal fake behaviour. */
    var sendHook: (suspend (targetDeviceId: String, items: List<SendItem>, progress: ((Long, Long) -> Unit)?) -> SendOutcome)? = null
    /** Every send this fake made (target id, items), for tests. */
    val sentLog: MutableList<Pair<String, List<SendItem>>> = java.util.Collections.synchronizedList(ArrayList())

    private val peerOnline: Boolean get() = linked && networkAllowed && !settings.syncPaused && (peer?.networkAllowed ?: false)

    override suspend fun sendTargets(): List<SendTarget> {
        if (!hasGroup || removed) return emptyList()
        val p = peer
        val mine = if (linked && p != null) listOf(SendTarget(p.deviceId, p.deviceName, p.deviceKind, peerOnline)) else emptyList()
        return (mine + demoSendTargets).sortedBy { if (it.kind == DeviceKind.MAC || it.kind == DeviceKind.WINDOWS) 0 else 1 }
    }

    override suspend fun sendItems(targetDeviceId: String, items: List<SendItem>, progress: ((Long, Long) -> Unit)?): SendOutcome {
        if (items.isEmpty()) throw CoreError.Invalid("nothing to send")
        if (items.size > 100) throw CoreError.Invalid("at most 100 items in one send")
        if (!networkAllowed || settings.syncPaused) throw CoreError.NetworkNotAllowed()
        if (!hasGroup) throw CoreError.NoGroup()
        if (removed) throw CoreError.NotMember()
        for (i in items) {
            if (i.kind.isTextual) { if (i.text.isNullOrEmpty()) throw CoreError.Invalid("empty text") }
            else if (i.path == null) throw CoreError.Invalid("a file item needs a file")
        }
        sentLog.add(targetDeviceId to items)
        sendHook?.let { return it(targetDeviceId, items, progress) }
        val p = peer
        if (p == null || !linked || p.deviceId != targetDeviceId) {
            if (demoSendTargets.any { it.deviceId == targetDeviceId }) {
                for (i in items) if (!i.kind.isTextual && !File(i.path!!).isFile) throw CoreError.SourceMissing()
                val total = items.sumOf { if (it.kind.isTextual) 0L else File(it.path!!).length() }
                if (total > 0) progress?.invoke(total, total)
                return SendOutcome.Sent(items.size, 0)
            }
            throw CoreError.NotFound()
        }
        if (!peerOnline) throw CoreError.NotFound()
        val files = items.map { i -> if (i.kind.isTextual) null else File(i.path!!).takeIf { it.isFile } ?: throw CoreError.SourceMissing() }
        return p.receiveSent(this, items, files, progress)
    }

    private fun receiveSent(from: FakeCore, items: List<SendItem>, files: List<File?>, progress: ((Long, Long) -> Unit)?): SendOutcome {
        if (removed || !hasGroup) return SendOutcome.Refused(SendRefusal.NOT_YOUR_DEVICE)
        if (!settings.historyEnabled) return SendOutcome.Refused(SendRefusal.HISTORY_OFF)
        val total = files.sumOf { it?.length() ?: 0L }
        val free = filesDir.usableSpace
        if (total > 0 && free in 1 until total + total / 10) return SendOutcome.Refused(SendRefusal.NO_SPACE, total + total / 10 - free)
        var done = 0L
        if (total > 0) progress?.invoke(0, total)
        val ids = ArrayList<String>()
        val base = now()
        items.forEachIndexed { n, i ->
            val id = newId()
            val f = files[n]
            val clip = if (f == null) {
                val t = i.text!!
                HistoryClip(id, i.kind, t, null, base + n, t.encodeToByteArray().size.toLong(),
                    if (i.kind == FavoriteKind.LINK) CoreText.storedTextBytes(t.encodeToByteArray().size.toLong()) else CoreText.storedTextCharacters(t.length),
                    false, false, false, fromDevice = from.deviceName, sent = true)
            } else {
                val name = i.name?.takeIf { it.isNotBlank() } ?: f.name
                // Like the real core: the file is kept under its own name (clipContent names it so).
                val dst = File(File(filesDir, "sent-$id").apply { mkdirs() }, File(name).name.ifEmpty { "File" })
                f.copyTo(dst, overwrite = true)
                done += f.length()
                progress?.invoke(done, total)
                synchronized(lock) { clipFiles[id] = dst.path; ownClipFiles.add(dst.path); i.thumb?.let { clipThumbs[id] = it } }
                HistoryClip(id, i.kind, name, null, base + n, f.length(), CoreText.storedCachedCopy(CoreText.bytes(f.length())),
                    false, false, false, fromDevice = from.deviceName, receivedFile = ReceivedFile(requested = true, downloaded = true, expiresAtMs = 0),
                    mime = i.mime, sent = true)
            }
            synchronized(lock) { clips.add(0, clip) }
            ids.add(id)
        }
        emit(CoreEvent.HistoryChanged)
        emit(CoreEvent.SentItemsArrived(from.deviceId, from.deviceName, ids))
        return SendOutcome.Sent(ids.size, 0)
    }

    // Group

    override suspend fun groupState(): GroupState {
        val count = synchronized(lock) { favs.size - trashed.size }
        val members = arrayListOf(DeviceInfo(deviceId, deviceName, deviceKind, true, true, CoreText.thisDevice, count, MemberStatusCode.THIS_DEVICE, personId = deviceId, personName = personName))
        val p = peer
        if (linked && p != null) {
            val online = canSend
            val code = if (online) MemberStatusCode.UP_TO_DATE else MemberStatusCode.WAITING_FOR_NETWORK
            members.add(DeviceInfo(p.deviceId, p.deviceName, p.deviceKind, false, online, CoreText.member(code, online), null, code, personId = deviceId, personName = personName))
        }
        val mates = synchronized(lock) { teammates.toList() }
        if ((hasGroup && !removed) || demoShared) for (t in mates) for (d in t.devices) {
            members.add(DeviceInfo(d.id, d.name, d.kind, false, true, CoreText.member(MemberStatusCode.UP_TO_DATE, true), null, MemberStatusCode.UP_TO_DATE,
                personId = t.personId, personName = t.personName))
        }
        val shared = demoShared || mates.isNotEmpty()
        return GroupState(
            hasGroup = (hasGroup && !removed) || demoShared, members = members, passwordChangeRecommended = pwNudge,
            removedFromGroup = removed, shortCode = deviceId.take(4), myPersonId = deviceId, myPersonName = personName,
            isTeam = shared, autoPassword = autoPassword, inShared = shared,
        )
    }

    override suspend fun createGroup(password: String, personName: String?) {
        if (password.length < 10) throw CoreError.Invalid(CoreText.l("Use at least 10 characters."))
        if (hasGroup && !removed) throw CoreError.Invalid(CoreText.l("This device is already in a sync group."))
        this.password = password
        this.personName = personName?.takeIf { hasVisible(it) }?.let(::sanitizedName)
        autoPassword = false
        hasGroup = true
        removed = false
        emit(CoreEvent.MembersChanged)
        emit(CoreEvent.SyncStatusChanged)
    }

    override suspend fun join(endpoint: PeerEndpoint, password: String, joinAs: JoinAs) {
        val expected = peer?.password ?: DEMO_PASSWORD
        if (password != expected) {
            attempts -= 1
            if (attempts <= 0) throw CoreError.TooManyAttempts(300)
            throw CoreError.WrongPassword(attempts)
        }
        when (joinAs) {
            is JoinAs.MyDevice -> if (normalizedCode(joinAs.code) != normalizedCode(DEMO_DEVICE_CODE)) throw CoreError.WrongDeviceCode()
            is JoinAs.NewPerson -> joinAs.name?.takeIf(::hasVisible)?.let { personName = sanitizedName(it) }
        }
        hasGroup = true
        removed = false
        this.password = password
        adoptPeerLibrary()
        emit(CoreEvent.MembersChanged)
        emit(CoreEvent.LibraryChanged)
    }

    private fun normalizedCode(c: String) = c.uppercase().filter { it.isLetterOrDigit() }

    private fun adoptPeerLibrary() {
        val p = peer ?: return
        val (theirs, theirColls, theirTrash) = synchronized(p.lock) { Triple(p.favs.mapValues { it.value.copy() }, HashMap(p.colls), HashMap(p.trashed)) }
        synchronized(lock) {
            for ((k, v) in theirs) if (favs[k] == null) {
                favs[k] = v.copy(s = v.s.copy(delivery = DeliveryState.SYNCED))
                theirTrash[k]?.let { trashed[k] = it }
            }
            for ((k, v) in theirColls) if (colls[k] == null) colls[k] = v
        }
    }

    override suspend fun newDeviceCode(): String = DEMO_DEVICE_CODE

    override suspend fun setPersonName(name: String) {
        if (!hasVisible(name)) throw CoreError.Invalid("name not accepted")
        if (!hasGroup) throw CoreError.NoGroup()
        if (removed) throw CoreError.NotMember()
        personName = sanitizedName(name)
        emit(CoreEvent.MembersChanged)
    }

    override suspend fun leaveGroup() {
        if (!hasGroup) throw CoreError.NoGroup()
        val wasLinked = linked
        hasGroup = false
        demoShared = false
        removed = false
        personName = null
        password = null
        autoPassword = false
        emit(CoreEvent.MembersChanged)
        if (wasLinked) peer?.emit(CoreEvent.MembersChanged)
    }

    override suspend fun removePerson(personId: String) {
        if (personId.isEmpty() || personId == deviceId) throw CoreError.Invalid("that is you: remove your devices one by one or leave")
        val gone = synchronized(lock) { teammates.removeAll { it.personId == personId } }
        if (!gone) throw CoreError.NotFound()
        emit(CoreEvent.MembersChanged)
        emit(CoreEvent.SyncStatusChanged)
    }

    override suspend fun newInvite(myDevice: Boolean): Invite {
        if (!hasGroup) throw CoreError.NoGroup()
        return Invite(DEMO_DEVICE_CODE, myDevice, now() + 600_000, 47_600).also { lastInvite = it }
    }

    override suspend fun joinWithInvite(endpoint: PeerEndpoint, code: String, name: String?) {
        if (normalizedCode(code) != normalizedCode(DEMO_DEVICE_CODE)) throw CoreError.WrongDeviceCode()
        hasGroup = true
        removed = false
        password = null // an invite never tells the joiner the password
        if (peer?.lastInvite?.myDevice != true && name != null && hasVisible(name)) personName = sanitizedName(name)
        adoptPeerLibrary()
        emit(CoreEvent.MembersChanged)
        emit(CoreEvent.LibraryChanged)
    }

    override suspend fun removeMember(deviceId: String) {
        if (deviceId == this.deviceId) return
        if (!hasGroup) throw CoreError.NoGroup()
        if (removed) throw CoreError.NotMember()
        // Like the core: a teammate's device goes only with its whole person (removePerson).
        if (synchronized(lock) { teammates.any { t -> t.devices.any { it.id == deviceId } } }) {
            throw CoreError.Invalid("that is a teammate's device: remove the whole person")
        }
        val p = peer
        if (p == null || p.deviceId != deviceId || !linked) throw CoreError.NotFound()
        pwNudge = true
        p.removed = true
        p.emit(CoreEvent.RemovedFromGroup)
        p.emit(CoreEvent.MembersChanged)
        emit(CoreEvent.MembersChanged)
        emit(CoreEvent.SyncStatusChanged)
    }

    override suspend fun changePassword(newPassword: String) {
        if (newPassword.length < 10) throw CoreError.Invalid(CoreText.l("Use at least 10 characters."))
        password = newPassword
        pwNudge = false
        emit(CoreEvent.MembersChanged)
    }

    override suspend fun revealPassword(): String? = if (hasGroup) password else null

    override suspend fun renameThisDevice(name: String) {
        if (name.filterNot { it.isISOControl() }.take(64).isBlank()) throw CoreError.Invalid(CoreText.l("Give this device a name."))
        this.name = sanitizedName(name)
        emit(CoreEvent.MembersChanged)
    }

    override suspend fun syncStatus(): SyncStatus {
        val pendingCount = synchronized(lock) { pending.size }
        if (!hasGroup || removed) return SyncStatus(SyncPhase.NO_GROUP, 0, 0, 0)
        val total = if (linked) 1 else 0
        if (settings.syncPaused) return SyncStatus(SyncPhase.PAUSED, 0, total, pendingCount)
        val desktop = deviceKind == DeviceKind.MAC || deviceKind == DeviceKind.WINDOWS
        if (!networkAllowed) return SyncStatus(if (desktop) SyncPhase.OFFLINE else SyncPhase.WAITING_FOR_WIFI, 0, total, pendingCount)
        return SyncStatus(if (pendingCount > 0) SyncPhase.SYNCING else SyncPhase.IDLE, if (canSend) 1 else 0, total, pendingCount)
    }

    override suspend fun syncNow() { flush(); peer?.flush() }

    override suspend fun setNetworkAllowed(allowed: Boolean) {
        networkAllowed = allowed
        synchronized(lock) {
            for (f in favs.values) if (f.s.delivery == DeliveryState.SENDING || f.s.delivery == DeliveryState.WAITING) {
                f.s = f.s.copy(delivery = if (allowed) DeliveryState.SENDING else DeliveryState.WAITING)
            }
        }
        emit(CoreEvent.SyncStatusChanged)
        emit(CoreEvent.LibraryChanged)
        if (allowed) { flush(); peer?.flush() }
    }

    private val gateOpen: Boolean
        get() = networkAllowed && !settings.syncPaused && !removed &&
            (deviceKind == DeviceKind.MAC || deviceKind == DeviceKind.WINDOWS || foreground)

    override suspend fun discoveryInfo(): DiscoveryInfo? =
        if (gateOpen) DiscoveryInfo("_localpocket._tcp", "LocalPocket-${deviceId.take(6)}", 47_600, mapOf("v" to "2")) else null

    override suspend fun peersChanged(endpoints: List<PeerEndpoint>) {}
    override suspend fun setForeground(foreground: Boolean) { this.foreground = foreground }
    override suspend fun addPeer(host: String, port: Int) {
        if (host.isBlank()) throw CoreError.Invalid("empty host")
        emit(CoreEvent.SyncStatusChanged)
    }

    // Nearby invites (simulated)

    override suspend fun nearbyDevices(): List<NearbyDevice> = if (gateOpen) demoNearby else emptyList()

    override suspend fun invite(nearbyId: String, mine: Boolean): OutgoingInvite {
        if (!gateOpen || demoNearby.none { it.id == nearbyId }) {
            throw CoreError.Other(CoreText.l("Couldn't reach that device. Make sure FaveShare is open on it and it is on the same Wi-Fi."))
        }
        val id = synchronized(lock) { nextInvite++ }
        synchronized(lock) { outgoing.add(id) }
        val outcome = demoInviteOutcome
        val name = demoNearby.first { it.id == nearbyId }.model
        if (outcome == InviteOutcome.JOINED && !hasGroup) { hasGroup = true; autoPassword = true; password = null }
        emit(CoreEvent.InviteAnswered(id, outcome, if (outcome == InviteOutcome.JOINED) name else ""))
        if (outcome == InviteOutcome.JOINED) emit(CoreEvent.MembersChanged)
        return OutgoingInvite(id, (id % 100uL).toInt())
    }

    override suspend fun cancelInvite(id: ULong) { synchronized(lock) { outgoing.remove(id) } }
    override suspend fun pendingInvite(): IncomingInvite? = demoIncoming

    override suspend fun answerInvite(id: ULong, accept: Boolean, name: String?) {
        val inv = demoIncoming
        if (inv == null || inv.id != id) throw CoreError.Other(CoreText.l("The invitation is no longer open. Ask them to invite you again."))
        demoIncoming = null
        emit(CoreEvent.InviteClosed(id))
        if (accept) {
            hasGroup = true
            if (!inv.mine) { demoShared = true; if (name != null && hasVisible(name)) personName = sanitizedName(name) }
            emit(CoreEvent.MembersChanged)
        }
    }

    /** Shows an invitation on this device (demo mode, previews, tests). */
    fun simulateIncomingInvite(from: String = "Wen's Mac", person: String? = "Wen", mine: Boolean = false): IncomingInvite {
        val inv = IncomingInvite(synchronized(lock) { nextInvite++ }, from, DeviceKind.MAC, person, listOfNotNull(person), 42, mine)
        demoIncoming = inv
        emit(CoreEvent.InviteReceived(inv))
        return inv
    }

    override suspend fun leaveSharedGroup() {
        demoShared = false
        synchronized(lock) { teammates.clear() }
        emit(CoreEvent.MembersChanged)
    }

    // Teammates (other people in the shared group)

    data class TeammateDevice(val id: String, val name: String, val kind: DeviceKind)
    data class Teammate(val personId: String, val personName: String?, val devices: List<TeammateDevice>)

    private val teammates = ArrayList<Teammate>()

    /** Adds another person (with their devices) to this device's shared group (tests, demo). */
    fun addTeammate(personName: String?, vararg devices: Pair<String, DeviceKind>, personId: String = newId()): Teammate {
        val t = Teammate(personId, personName, devices.map { (n, k) -> TeammateDevice(newId(), n, k) })
        synchronized(lock) { teammates.add(t) }
        emit(CoreEvent.MembersChanged)
        return t
    }

    // Ask to join (simulated; the rules of lp-node ask.rs)

    /**
     * The asking side. With [joinTarget] set, a request to [joinTargetNearbyId] reaches that
     * fake (it shows the prompt and its answer comes back here); otherwise [demoJoinOutcome]
     * answers at once, or with null the request waits for [simulateJoinAnswer].
     */
    var joinTarget: FakeCore? = null
    var joinTargetNearbyId: String = "demo-mac"
    var demoJoinOutcome: InviteOutcome? = null
    /** How long a request shown here waits for an answer before it times out (the core's invitation timeout). */
    var joinAnswerTimeoutMs: Long = 120_000

    private data class AskOut(val id: ULong, val nearbyId: String, val name: String?)
    private var askOut: AskOut? = null
    private var nextJoin = 1uL

    /** A request shown here: who asks (their fake, when linked) and when it expires. */
    private data class AskIn(val request: IncomingJoinRequest, val from: FakeCore?, val fromOutId: ULong?, val personId: String, val expiresAt: Long)
    private var askIn: AskIn? = null
    /** Asker key (device id or name) → muted until (declined: no new prompt for 10 minutes). */
    private val declineMute = HashMap<String, Long>()

    /** The request this device sent and is waiting on (tests). */
    val outgoingJoinId: ULong? get() = synchronized(lock) { askOut?.id }

    override suspend fun askToJoin(nearbyId: String, name: String?): OutgoingJoinRequest {
        if (!gateOpen) throw CoreError.NetworkNotAllowed()
        if (demoNearby.none { it.id == nearbyId && it.canAskToJoin }) throw CoreError.NotFound()
        val clean = name?.takeIf(::hasVisible)?.let(::sanitizedName)
        val id = synchronized(lock) {
            if (askOut != null) throw CoreError.Invalid("a request is already waiting for an answer")
            (nextJoin++).also { askOut = AskOut(it, nearbyId, clean) }
        }
        val target = joinTarget?.takeIf { nearbyId == joinTargetNearbyId }
        if (target != null) {
            val number = target.receiveJoinRequest(clean ?: deviceName, deviceKind, from = this, fromOutId = id, personId = deviceId)
            if (number == null) return OutgoingJoinRequest(id, (id % 100uL).toInt()) // answered already (busy / muted)
            return OutgoingJoinRequest(id, number)
        }
        val o = demoJoinOutcome
        if (o != null) finishAsk(id, o)
        return OutgoingJoinRequest(id, 58)
    }

    override suspend fun cancelJoinRequest(id: ULong) {
        val out = synchronized(lock) { askOut?.takeIf { it.id == id }?.also { askOut = null } } ?: return
        joinTarget?.takeIf { out.nearbyId == joinTargetNearbyId }?.withdrawJoinRequest(this, id)
    }

    override suspend fun pendingJoinRequest(): IncomingJoinRequest? {
        expireJoinRequests()
        return synchronized(lock) { askIn?.request }
    }

    override suspend fun answerJoinRequest(id: ULong, accept: Boolean) {
        expireJoinRequests()
        val r = synchronized(lock) { askIn?.takeIf { it.request.id == id }?.also { askIn = null } } ?: throw CoreError.NotFound()
        emit(CoreEvent.JoinRequestClosed(id))
        val key = r.from?.deviceId ?: r.request.fromName
        if (!accept) {
            synchronized(lock) { declineMute[key] = now() + DECLINE_MUTE_MS }
            r.from?.finishAsk(r.fromOutId!!, InviteOutcome.DECLINED)
            return
        }
        // They join as a new person, with all of their devices; this group becomes a shared one.
        hasGroup = true
        removed = false
        demoShared = true
        val asker = r.from
        // The asker's whole person: its own linked device comes along.
        val devices = if (asker != null) listOfNotNull(TeammateDevice(asker.deviceId, asker.deviceName, asker.deviceKind),
            asker.peer?.takeIf { asker.linked }?.let { TeammateDevice(it.deviceId, it.deviceName, it.deviceKind) }) else listOf(TeammateDevice(newId(), r.request.fromName, r.request.fromKind))
        synchronized(lock) { teammates.add(Teammate(r.personId, r.request.fromName, devices)) }
        emit(CoreEvent.MembersChanged)
        emit(CoreEvent.SyncStatusChanged)
        asker?.finishAsk(r.fromOutId!!, InviteOutcome.JOINED, joinedVia = this)
    }

    /**
     * The member's side of a request (also the demo "someone asks"): returns the number shown,
     * or null when it was answered at once — Busy while another prompt is shown, Declined
     * without a prompt while the asker is muted, AlreadyMember for a teammate.
     */
    fun receiveJoinRequest(fromName: String, kind: DeviceKind, from: FakeCore? = null, fromOutId: ULong? = null, personId: String = newId()): Int? {
        expireJoinRequests()
        val key = from?.deviceId ?: fromName
        val immediate: InviteOutcome? = synchronized(lock) {
            when {
                askIn != null || demoIncoming != null -> InviteOutcome.BUSY
                (declineMute[key] ?: 0) > now() -> InviteOutcome.DECLINED
                teammates.any { it.personId == personId } -> InviteOutcome.ALREADY_MEMBER
                else -> null
            }
        }
        if (immediate != null) { if (from != null && fromOutId != null) from.finishAsk(fromOutId, immediate); return null }
        val req = IncomingJoinRequest(synchronized(lock) { nextJoin++ } + 1000uL, fromName, kind, 58)
        synchronized(lock) { askIn = AskIn(req, from, fromOutId, personId, now() + joinAnswerTimeoutMs) }
        emit(CoreEvent.JoinRequestReceived(req))
        return req.number
    }

    /** Shows a request here as if a nearby device sent one (demo mode, previews, tests). */
    fun simulateIncomingJoinRequest(from: String = "Anna", kind: DeviceKind = DeviceKind.IPHONE): IncomingJoinRequest? {
        receiveJoinRequest(from, kind)
        return synchronized(lock) { askIn?.request }
    }

    /** The asker withdrew (or the request timed out) — demo. */
    fun simulateJoinRequestClosed() {
        val id = synchronized(lock) { askIn?.request?.id.also { askIn = null } } ?: return
        emit(CoreEvent.JoinRequestClosed(id))
    }

    /** Answers this device's own outgoing request (when no [joinTarget] answers it). */
    fun simulateJoinAnswer(outcome: InviteOutcome) {
        val id = synchronized(lock) { askOut?.id } ?: return
        finishAsk(id, outcome)
    }

    /** Times out a request shown here once [joinAnswerTimeoutMs] passed: the asker hears No answer. */
    fun expireJoinRequests() {
        val r = synchronized(lock) { askIn?.takeIf { now() >= it.expiresAt }?.also { askIn = null } } ?: return
        emit(CoreEvent.JoinRequestClosed(r.request.id))
        if (r.from != null && r.fromOutId != null) r.from.finishAsk(r.fromOutId, InviteOutcome.NO_ANSWER)
    }

    private fun withdrawJoinRequest(from: FakeCore, outId: ULong) {
        val r = synchronized(lock) { askIn?.takeIf { it.from === from && it.fromOutId == outId }?.also { askIn = null } } ?: return
        emit(CoreEvent.JoinRequestClosed(r.request.id))
    }

    private fun finishAsk(id: ULong, outcome: InviteOutcome, joinedVia: FakeCore? = null) {
        val out = synchronized(lock) { askOut?.takeIf { it.id == id }?.also { askOut = null } } ?: return
        if (outcome == InviteOutcome.JOINED) {
            hasGroup = true
            removed = false
            demoShared = true
            password = null
            autoPassword = true
            out.name?.let { personName = it }
            if (joinedVia != null) {
                // The member's person shows up as a teammate here.
                val members = listOf(TeammateDevice(joinedVia.deviceId, joinedVia.deviceName, joinedVia.deviceKind))
                synchronized(lock) { teammates.add(Teammate(joinedVia.deviceId, joinedVia.personName, members)) }
            }
            demoNearby = demoNearby.filterNot { it.id == out.nearbyId }
            emit(CoreEvent.MembersChanged)
            emit(CoreEvent.SyncStatusChanged)
            emit(CoreEvent.NearbyChanged)
        }
        emit(CoreEvent.JoinRequestAnswered(id, outcome))
    }

    // Settings and storage

    override suspend fun settings(): Settings = settings

    override suspend fun updateSettings(settings: Settings) {
        val wasPaused = this.settings.syncPaused
        this.settings = settings
        emit(CoreEvent.SyncStatusChanged)
        if (wasPaused && !settings.syncPaused) { flush(); peer?.flush() }
        // Like the core: a bigger limit (or sharing turned back on) starts what now qualifies.
        autoDownloadClips()
    }

    override suspend fun storageReport(): StorageReport {
        val bytes = synchronized(lock) { favs.values.sumOf { it.s.byteSize ?: 0 } }
        return StorageReport(bytes, 0, settings.historyCacheLimitMB.toLong() * 1_048_576, 0, 0, 1_048_576)
    }

    override suspend fun runMaintenance() {}

    override suspend fun counts(): LibraryCounts = synchronized(lock) {
        val live = favs.values.filter { trashed[it.s.id] == null }
        LibraryCounts(
            all = live.size, unsorted = live.count { it.s.collectionId == null },
            byCollection = colls.keys.associateWith { c -> live.count { it.s.collectionId == c } },
            history = clips.size, trash = trashed.size,
        )
    }

    // Helpers

    private fun oneLine(s: String) = s.lines().joinToString(" ")

    private fun seedSample() {
        val t = now()
        val recipes = newId().also { colls[it] = CollectionInfo(it, "Recipes", null, 0, 0, team = true) }
        val trip = newId().also { colls[it] = CollectionInfo(it, "Trip to Lisbon", null, 2, 0) }
        fun f(n: Int, kind: FavoriteKind, title: String, sub: String, coll: String?, body: String? = null, size: Long? = null, file: String? = null) {
            val s = FavoriteSummary(newId(), kind, title, sub, coll, n == 1, if (hasGroup) DeliveryState.SYNCED else DeliveryState.ONLY_HERE,
                if (kind.isTextual) AssetLocalState.NONE else AssetLocalState.LOCAL, size, null, t - n * 3_600_000L)
            favs[s.id] = Fav(s, body = body, filename = file, created = s.updatedAtMs, origin = deviceName)
        }
        f(1, FavoriteKind.TEXT, "Wi-Fi at grandma's", "Network: Garden-5G · Password: sunflower42", null, "Network: Garden-5G\nPassword: sunflower42")
        f(2, FavoriteKind.LINK, "Lemon cake recipe", "https://example.com/lemon-cake", recipes, "https://example.com/lemon-cake")
        f(3, FavoriteKind.IMAGE, "Passport scan", "${CoreText.kindWord(FavoriteKind.IMAGE)} · 1.2 MB", null, size = 1_200_000, file = "passport.jpg")
        f(4, FavoriteKind.FILE, "Flight tickets.pdf", "PDF · 240 KB", trip, size = 240_000, file = "Flight tickets.pdf")
        f(5, FavoriteKind.TEXT, "School pickup", "Tuesdays 15:30, gate B", null, "Tuesdays 15:30, gate B")
        f(6, FavoriteKind.CODE, "Router admin", "ssh admin@192.168.1.1", null, "ssh admin@192.168.1.1")
    }
}
