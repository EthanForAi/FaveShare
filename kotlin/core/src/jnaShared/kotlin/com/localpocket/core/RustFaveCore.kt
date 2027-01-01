package com.localpocket.core

import com.localpocket.core.ffi.*
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.asSharedFlow
import java.io.File

/**
 * [FaveCore] over the Rust core through the UniFFI Kotlin bindings (JNA). Mirrors
 * `RustCore.swift`: same checks before calling the core, same friendlier errors for network
 * failures, same extra events after group changes.
 *
 * Start with [RustFaveCore.start]; call [shutdown] before the process ends (or before
 * starting another core on the same data folder).
 */
class RustFaveCore private constructor(
    val node: LocalPocketNode,
    private val hub: EventHub,
    val deviceKind: DeviceKind,
    val dataDir: File,
) : FaveCore {

    enum class Profile { DESKTOP, PHONE }

    data class Options(
        /** null: phones start without network until the monitor says Wi-Fi; desktops with it. */
        val networkAllowed: Boolean? = null,
        /** Fixed listen port (tests, static peers); null = any free port. */
        val listenPort: Int? = null,
        /** Fast timers and relaxed checks for tests (FfiNodeConfig.test_mode). */
        val testMode: Boolean = false,
        /** Model name shown to nearby devices ("Pixel 9", "ThinkPad X1"). */
        val modelName: String? = null,
    )

    override val deviceId: String = node.deviceId()
    override val deviceName: String get() = node.deviceName()

    private val named = NamedFiles(File(dataDir, "named"))

    companion object {
        /**
         * Starts the core in [dataDir] (created if missing). Android: `noBackupFilesDir/LocalPocket`;
         * Windows: `%LOCALAPPDATA%\LocalPocket`; tests: a temp dir. Never the user's real folder in tests.
         */
        fun start(
            dataDir: File,
            deviceName: String,
            kind: DeviceKind,
            secrets: SecretStore,
            profile: Profile? = null,
            options: Options = Options(),
        ): RustFaveCore {
            if (!dataDir.isDirectory && !dataDir.mkdirs()) {
                throw CoreError.Other(CoreText.f("Can't create the data folder: %@", dataDir.path))
            }
            val isPhone = kind == DeviceKind.IPHONE || kind == DeviceKind.IPAD || kind == DeviceKind.ANDROID
            val p = profile ?: if (isPhone) Profile.PHONE else Profile.DESKTOP
            val config = FfiNodeConfig(
                dataDir = dataDir.path, deviceName = deviceName, deviceKind = Map.ffiDeviceKind(kind),
                profile = if (p == Profile.PHONE) FfiProfile.PHONE else FfiProfile.DESKTOP,
                listenPort = options.listenPort?.toUShort(), networkAllowed = options.networkAllowed ?: !isPhone,
                testMode = options.testMode,
            )
            val hub = EventHub()
            val node = try {
                LocalPocketNode.start(config, SecretStoreAdapter(secrets), hub)
            } catch (e: FfiException) {
                throw Map.error(e)
            }
            options.modelName?.let { node.setModelName(it) }
            val core = RustFaveCore(node, hub, kind, dataDir)
            core.named.clean(olderThanMs = 0)
            return core
        }

        /** Core library version (Cargo package version). */
        fun coreVersion(): String = com.localpocket.core.ffi.coreVersion()

        /** Wire protocol version this build speaks. */
        fun protocolVersion(): Int = com.localpocket.core.ffi.protocolVersion().toInt()
    }

    suspend fun shutdown() {
        io { node.shutdown() }
        node.setEventListener(null)
    }

    // Events

    override fun events(): Flow<CoreEvent> = hub.flow

    private fun emit(vararg e: CoreEvent) = hub.emitAll(e.toList())

    // Favorites

    override suspend fun favorites(query: FavoriteQuery): List<FavoriteSummary> {
        val q = FfiFavoriteQuery(
            text = query.text, collectionId = query.collectionId, unsortedOnly = query.unsortedOnly,
            kind = Map.kindFilter(query.kind), offset = maxOf(0, query.offset).toUInt(), limit = maxOf(0, query.limit).toUInt(),
        )
        return ffi { node.favorites(q) }.map(Map::summary)
    }

    override suspend fun favorite(id: String): FavoriteDetail {
        val d = ffi { node.favorite(id) }
        val path = d.filePath?.let { named.path(d.summary.id, it, d.summary.filename) }
        return Map.detail(d, path)
    }

    override suspend fun createText(title: String?, body: String, kind: FavoriteKind, collectionId: String?): String {
        if (!kind.isTextual) throw CoreError.Invalid(CoreText.l("Only text, links and code can be typed in."))
        if (body.isBlank()) {
            throw CoreError.Invalid(if (kind == FavoriteKind.LINK) CoreText.l("Add a link first.") else CoreText.l("Write something first."))
        }
        return ffi { node.createText(Map.ffiKind(kind), title, body, collectionId) }
    }

    override suspend fun importFile(path: String, title: String?, collectionId: String?): SaveResult =
        Map.save(ffi { node.importFile(path, title, collectionId) })
    // TODO(platform agents): schedule a thumbnail (ThumbnailService on Apple) for new imports.

    override suspend fun update(id: String, title: String?, body: String?, notes: String?) {
        refuseBlankLink(id, body)
        ffi { node.update(id, title, body, notes) }
    }

    override suspend fun saveEdit(start: FavoriteDetail, title: String?, body: String?, notes: String?) {
        refuseBlankLink(start.id, body)
        ffi { node.saveEdit(start.id, title, body, notes, start.shownTitles, start.shownBodies) }
    }

    /** The core refuses a blank body with one wording; links get their own, as in createText. */
    private suspend fun refuseBlankLink(id: String, body: String?) {
        if (body == null || body.isNotBlank()) return
        val d = runCatching { io { node.favorite(id) } }.getOrNull()
        if (d?.summary?.kind == FfiFavoriteKind.LINK) throw CoreError.Invalid(CoreText.l("Add a link first."))
    }

    override suspend fun setTags(id: String, tags: List<String>) = ffi { node.setTags(id, tags) }
    override suspend fun move(ids: List<String>, toCollection: String?) = ffi { node.moveFavorites(ids, toCollection) }
    override suspend fun setPinned(id: String, pinned: Boolean) = ffi { node.setPinned(id, pinned) }
    override suspend fun delete(ids: List<String>) = ffi { node.delete(ids) }
    override suspend fun restore(ids: List<String>) = ffi { node.restore(ids) }
    override suspend fun purge(ids: List<String>) = ffi { node.purge(ids) }
    override suspend fun trash(): List<TrashItem> = ffi { node.trash() }.map(Map::trash)

    override suspend fun resolveConflict(favoriteId: String, choice: ConflictChoice) {
        val c = when (choice) {
            ConflictChoice.A -> FfiConflictChoice.A
            ConflictChoice.B -> FfiConflictChoice.B
            ConflictChoice.KEEP_BOTH -> FfiConflictChoice.KEEP_BOTH
        }
        ffi { node.resolveConflict(favoriteId, c) }
    }

    override suspend fun duplicateSuggestions(): List<DuplicateGroup> =
        ffi { node.duplicateSuggestions() }.map { DuplicateGroup(it.key, it.favoriteIds, it.title) }

    // Collections

    override suspend fun collections(): List<CollectionInfo> = ffi { node.collections() }.map(Map::collection)
    override suspend fun createCollection(name: String, parentId: String?): String = ffi { node.createCollection(name, parentId) }
    override suspend fun renameCollection(id: String, name: String) = ffi { node.renameCollection(id, name) }
    override suspend fun setCollectionTeam(id: String, team: Boolean) = ffi { node.setCollectionTeam(id, team) }
    override suspend fun deleteCollection(id: String, deleteContents: Boolean) = ffi { node.deleteCollection(id, deleteContents) }

    // Files on this device

    override suspend fun ensureLocal(favoriteId: String): AssetLocalState {
        val state = ffi { node.ensureLocal(favoriteId) }
        return when (state) {
            is FfiLocalState.Local -> AssetLocalState.LOCAL
            is FfiLocalState.None -> AssetLocalState.NONE
            is FfiLocalState.Remote, is FfiLocalState.Downloading -> {
                // Requested either way; say so when it has to wait for Wi-Fi.
                if (runCatching { io { node.syncStatus() } }.getOrNull()?.phase == FfiSyncPhase.WAITING_FOR_NETWORK) {
                    throw CoreError.NetworkNotAllowed()
                }
                if (state is FfiLocalState.Remote) AssetLocalState.REMOTE else AssetLocalState.DOWNLOADING
            }
        }
    }

    override suspend fun setKeepOffline(favoriteId: String, keep: Boolean) = ffi { node.setKeepOffline(favoriteId, keep) }

    override suspend fun filePath(favoriteId: String): String? {
        val path = ffi { node.filePath(favoriteId) } ?: return null
        val d = runCatching { io { node.favorite(favoriteId) } }.getOrNull()
        return named.path(favoriteId, path, d?.summary?.filename)
    }

    // History

    override suspend fun history(search: String): List<HistoryClip> = ffi { node.history(search, 0u, 5000u) }.map(Map::clip)
    override suspend fun recordClip(clip: NewClip): String? = ffi { node.recordClip(Map.newClip(clip)) }

    override suspend fun favoriteFromHistory(clipId: String): SaveResult =
        Map.save(ffi { node.favoriteFromHistory(clipId, null) })

    override suspend fun saveClips(ids: List<String>, toCollection: String?): SaveClipsResult =
        Map.saveClips(ffi { node.saveClipsToCollection(ids.map { FfiClipToSave(it, null) }, toCollection) })

    override suspend fun unfavoriteClip(id: String): String? = ffi { node.unfavoriteClip(id) }

    override suspend fun setClipPinned(id: String, pinned: Boolean) = ffi { node.setClipPinned(id, pinned) }
    override suspend fun removeClips(ids: List<String>) { ffi { node.removeClips(ids) } }
    override suspend fun clearHistory() { ffi { node.clearHistory() } }

    override suspend fun filesForClipboard(ids: List<String>): List<ClipboardFile> =
        ffi { node.filesForClipboard(ids) }.map { ClipboardFile(it.clipId, it.path, it.named) }

    override suspend fun filesForSentClipboard(ids: List<String>): List<ClipboardFile> =
        ffi { node.filesForSentClipboard(ids) }.map { ClipboardFile(it.clipId, it.path, it.named) }

    override suspend fun clipboardWritten(change: Long) { runCatching { ffi { node.clipboardWritten(change) } } }

    override suspend fun clipboardChanged(change: Long) { runCatching { ffi { node.clipboardChanged(change) } } }

    override suspend fun clipContent(id: String): ClipContent = when (val c = ffi { node.clipContent(id) }) {
        is FfiClipContent.Text -> ClipContent.Text(c.text)
        is FfiClipContent.File -> ClipContent.File(c.path)
        is FfiClipContent.Reference -> {
            // No bookmarks off Apple: the path is the reference.
            if (File(c.path).exists()) ClipContent.File(c.path) else {
                runCatching { io { node.markClipSourceMissing(id, true) } }
                ClipContent.Unavailable
            }
        }
        is FfiClipContent.Unavailable -> ClipContent.Unavailable
    }

    // Group and sync

    override suspend fun groupState(): GroupState {
        val g = ffi { node.groupState() }
        val all = runCatching { io { node.counts() } }.getOrNull()?.all?.let { if (it > Int.MAX_VALUE.toULong()) Int.MAX_VALUE else it.toInt() }
        val members = g.members.filter { it.isThisDevice || !it.removed }.map { m ->
            DeviceInfo(
                id = m.deviceId, name = m.name, kind = Map.deviceKind(m.kind), isThisDevice = m.isThisDevice,
                online = m.isThisDevice || m.online, status = Map.memberStatus(m), favoriteCount = if (m.isThisDevice) all else null,
                statusCode = Map.memberStatusCode(m), pendingChanges = m.pendingChanges.coerceAtMost(Int.MAX_VALUE.toULong()).toInt(),
                personId = m.personId, personName = m.personName,
            )
        }.toMutableList()
        if (members.none { it.isThisDevice }) {
            members.add(0, DeviceInfo(
                deviceId, g.thisName, deviceKind, isThisDevice = true, online = true, status = CoreText.thisDevice,
                favoriteCount = all, statusCode = MemberStatusCode.THIS_DEVICE, personId = g.myPersonId, personName = g.myPersonName,
            ))
        }
        // As on Apple: a device only in a shared group has no password of its own yet.
        val noOwnPassword = g.autoPassword || (g.inShared && g.epoch == null)
        return GroupState(
            hasGroup = g.inGroup && !g.removed, members = members,
            passwordChangeRecommended = g.passwordChangeRecommended && !noOwnPassword, removedFromGroup = g.removed,
            shortCode = g.shortCode, myPersonId = g.myPersonId, myPersonName = g.myPersonName, isTeam = g.isTeam,
            autoPassword = noOwnPassword, inShared = g.inShared,
        )
    }

    override suspend fun createGroup(password: String, personName: String?) {
        ffi { node.createGroup(password, personName) }
        emit(CoreEvent.MembersChanged, CoreEvent.SyncStatusChanged)
    }

    override suspend fun join(endpoint: PeerEndpoint, password: String, joinAs: JoinAs) {
        val a = when (joinAs) {
            is JoinAs.NewPerson -> FfiJoinAs.NewPerson(joinAs.name)
            is JoinAs.MyDevice -> FfiJoinAs.MyDevice(joinAs.code)
        }
        try {
            io { node.join(endpoint.host, endpoint.port.toUShort(), password, a) }
        } catch (e: FfiException) {
            throw when (e) {
                is FfiException.Io, is FfiException.Closed, is FfiException.Timeout -> CoreError.Other(unreachable)
                else -> Map.error(e)
            }
        }
        emit(CoreEvent.MembersChanged, CoreEvent.SyncStatusChanged, CoreEvent.LibraryChanged)
    }

    private val unreachable: String
        get() = CoreText.l("Couldn't reach that device. Make sure it is on the same Wi-Fi and FaveShare is open on it.")

    override suspend fun newDeviceCode(): String = ffi { node.newDeviceCode() }

    override suspend fun setPersonName(name: String) {
        ffi { node.setPersonName(name) }
        emit(CoreEvent.MembersChanged)
    }

    override suspend fun leaveGroup() {
        ffi { node.leaveGroup() }
        emit(CoreEvent.MembersChanged, CoreEvent.SyncStatusChanged)
    }

    override suspend fun removePerson(personId: String) {
        ffi { node.removePerson(personId) }
        emit(CoreEvent.MembersChanged, CoreEvent.SyncStatusChanged)
    }

    override suspend fun newInvite(myDevice: Boolean): Invite {
        val i = ffi { node.newInvite(myDevice) }
        return Invite(i.code, i.myDevice, i.expiresMs, i.port?.toInt())
    }

    override suspend fun joinWithInvite(endpoint: PeerEndpoint, code: String, name: String?) {
        try {
            io { node.joinWithInvite(endpoint.host, endpoint.port.toUShort(), code, name) }
        } catch (e: FfiException) {
            throw when (e) {
                is FfiException.Io, is FfiException.Closed, is FfiException.Timeout -> CoreError.Other(unreachable)
                else -> Map.error(e)
            }
        }
        emit(CoreEvent.MembersChanged, CoreEvent.SyncStatusChanged, CoreEvent.LibraryChanged)
    }

    override suspend fun downloadClip(id: String) {
        ffi { node.downloadClip(id) }
        emit(CoreEvent.HistoryChanged)
    }

    override suspend fun setClipThumbnail(id: String, jpeg: ByteArray) = ffi { node.setClipThumbnail(id, jpeg) }
    override suspend fun clipThumbnail(id: String): ByteArray? = io { runCatching { io { node.clipThumbnail(id) } }.getOrNull() }

    override suspend fun removeMember(deviceId: String) {
        ffi { node.removeMember(deviceId) }
        emit(CoreEvent.MembersChanged, CoreEvent.SyncStatusChanged)
    }

    override suspend fun changePassword(newPassword: String) {
        ffi { node.changePassword(newPassword) }
        emit(CoreEvent.MembersChanged)
    }

    override suspend fun revealPassword(): String? = ffi { node.revealPassword() }

    override suspend fun renameThisDevice(name: String) {
        ffi { node.renameThisDevice(name) }
        emit(CoreEvent.MembersChanged)
    }

    override suspend fun syncStatus(): SyncStatus =
        runCatching { io { node.syncStatus() } }.getOrNull()?.let { Map.syncStatus(it, deviceKind) }
            ?: SyncStatus(SyncPhase.NO_GROUP, 0, 0, 0)

    override suspend fun syncNow() = io { node.syncNow() }

    override suspend fun setNetworkAllowed(allowed: Boolean) {
        io { node.setNetworkAllowed(allowed) }
        emit(CoreEvent.SyncStatusChanged)
    }

    override suspend fun discoveryInfo(): DiscoveryInfo? = io { node.discoveryInfo()?.let(Map::discovery) }

    override suspend fun addPeer(host: String, port: Int) {
        ffi { node.addStaticPeer(host, port.toUShort()) }
        emit(CoreEvent.SyncStatusChanged)
    }

    override suspend fun peersChanged(endpoints: List<PeerEndpoint>) = io { node.peersChanged(endpoints.map(Map::peer)) }

    override suspend fun setForeground(foreground: Boolean) {
        io { node.setForeground(foreground) }
        emit(CoreEvent.SyncStatusChanged)
    }

    // Nearby invites

    override suspend fun nearbyDevices(): List<NearbyDevice> = io { node.nearbyDevices().map(Map::nearby) }

    override suspend fun invite(nearbyId: String, mine: Boolean): OutgoingInvite = try {
        val o = io { node.invite(nearbyId, mine) }
        OutgoingInvite(o.id, o.number.toInt())
    } catch (e: FfiException) {
        throw when (e) {
            is FfiException.Io, is FfiException.Closed, is FfiException.Timeout, is FfiException.NotFound ->
                CoreError.Other(CoreText.l("Couldn't reach that device. Make sure FaveShare is open on it and it is on the same Wi-Fi."))
            else -> Map.error(e)
        }
    }

    override suspend fun cancelInvite(id: ULong) = io { node.cancelInvite(id) }
    override suspend fun pendingInvite(): IncomingInvite? = io { node.pendingInvite()?.let(Map::incoming) }

    override suspend fun answerInvite(id: ULong, accept: Boolean, name: String?) {
        try {
            io { node.answerInvite(id, accept, name) }
        } catch (e: FfiException) {
            throw when (e) {
                is FfiException.NotFound -> CoreError.Other(CoreText.l("The invitation is no longer open. Ask them to invite you again."))
                is FfiException.Io, is FfiException.Closed, is FfiException.Timeout, is FfiException.Protocol ->
                    CoreError.Other(CoreText.l("Couldn't join. Make sure both devices are on the same Wi-Fi and try again."))
                else -> Map.error(e)
            }
        }
        if (accept) emit(CoreEvent.MembersChanged, CoreEvent.SyncStatusChanged, CoreEvent.LibraryChanged, CoreEvent.NearbyChanged)
    }

    override suspend fun leaveSharedGroup() {
        ffi { node.leaveShared() }
        emit(CoreEvent.MembersChanged, CoreEvent.SyncStatusChanged, CoreEvent.NearbyChanged)
    }

    // Ask to join (1.2)

    override suspend fun askToJoin(nearbyId: String, name: String?): OutgoingJoinRequest = try {
        val o = io { node.askToJoin(nearbyId, name) }
        OutgoingJoinRequest(o.id, o.number.toInt())
    } catch (e: FfiException) {
        throw when (e) {
            // Gone, unreachable, or an older FaveShare that does not know the request.
            is FfiException.Io, is FfiException.Closed, is FfiException.Timeout, is FfiException.NotFound, is FfiException.Protocol, is FfiException.Invalid ->
                CoreError.Other(CoreText.l("Couldn't reach that device. Make sure FaveShare is open on it and it is on the same Wi-Fi."))
            else -> Map.error(e)
        }
    }

    override suspend fun cancelJoinRequest(id: ULong) = io { node.cancelJoinRequest(id) }
    override suspend fun pendingJoinRequest(): IncomingJoinRequest? = io { node.pendingJoinRequest()?.let(Map::incomingJoin) }

    override suspend fun answerJoinRequest(id: ULong, accept: Boolean) {
        // NotFound (withdrawn or timed out) maps to CoreError.NotFound, as FakeCore throws.
        ffi { node.answerJoinRequest(id, accept) }
        if (accept) emit(CoreEvent.MembersChanged, CoreEvent.SyncStatusChanged, CoreEvent.NearbyChanged)
    }

    // Send to …

    override suspend fun sendTargets(): List<SendTarget> = ffi { node.sendTargets() }.map(Map::sendTarget)

    override suspend fun sendItems(targetDeviceId: String, items: List<SendItem>, progress: ((Long, Long) -> Unit)?): SendOutcome {
        val cb = progress?.let { p ->
            object : FfiSendProgress {
                override fun progress(done: ULong, total: ULong) {
                    runCatching { p(minOf(done, Long.MAX_VALUE.toULong()).toLong(), minOf(total, Long.MAX_VALUE.toULong()).toLong()) }
                }
            }
        }
        return Map.sendOutcome(ffi { node.sendItems(targetDeviceId, items.map(Map::ffiSendItem), cb) })
    }

    // Desktop clip → phone clipboard

    override suspend fun desktopClipForClipboard(): DesktopClip? = ffi { node.desktopClipForClipboard() }?.let(Map::desktopClip)

    override suspend fun markDesktopClipApplied(id: String) = ffi { node.markDesktopClipApplied(id) }

    override suspend fun takePhoneClipForClipboard(localChangeMs: Long): HistoryClip? =
        runCatching { ffi { node.takePhoneClipForClipboard(localChangeMs.coerceAtLeast(0).toULong()) } }.getOrNull()?.let(Map::clip)

    // Settings and storage

    override suspend fun settings(): Settings = io { runCatching { io { node.settings() } }.getOrNull()?.let(Map::settings) ?: Settings() }

    override suspend fun updateSettings(settings: Settings) {
        ffi { node.updateSettings(Map.ffiSettings(settings)) }
        emit(CoreEvent.SyncStatusChanged)
    }

    override suspend fun storageReport(): StorageReport = Map.storage(ffi { node.storageReport() })

    override suspend fun runMaintenance() {
        ffi { node.runMaintenance() }
        named.clean(olderThanMs = 3_600_000)
    }

    override suspend fun counts(): LibraryCounts = Map.counts(ffi { node.counts() })
}

/** Fans core events out to every collector (newest 1024 kept per slow collector, as on Apple). */
internal class EventHub : FfiEventListener {
    private val shared = MutableSharedFlow<CoreEvent>(extraBufferCapacity = 1024, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    val flow: Flow<CoreEvent> = shared.asSharedFlow()

    override fun onEvent(event: FfiEvent) = emitAll(Map.events(event))

    fun emitAll(events: List<CoreEvent>) {
        for (e in events) shared.tryEmit(e)
    }
}

/** Bridges the platform [SecretStore] to the generated callback interface. */
internal class SecretStoreAdapter(private val store: SecretStore) : FfiSecretStore {
    override fun get(key: String): ByteArray? = store.get(key)
    override fun set(key: String, value: ByteArray) = store.set(key, value)
    override fun delete(key: String) = store.delete(key)
}

/**
 * Gives asset files (stored by hash, without a name) their original name under
 * `named/<favoriteId>/<name>`, for share sheets, drag-out and Save as. Hard link, or a copy on
 * volumes without hard links (core `link_or_copy_file`); names are made valid on every platform
 * by the core's `export_file_name`. Falls back to the raw asset path. Mirrors `NamedFiles` (Swift).
 */
internal class NamedFiles(private val root: File) {
    fun path(favoriteId: String, assetPath: String, filename: String?): String {
        val name = exportFileName(filename ?: "", favoriteId)
        val dir = File(root, favoriteId)
        val target = File(dir, name)
        val asset = File(assetPath)
        if (current(target, asset)) return target.path
        // Callers can ask at the same moment (the detail view loading while Copy or Share asks).
        // Each links under a name of its own and moves it into place, which replaces atomically:
        // none deletes another's folder half-way and falls back to the raw asset, which other
        // apps get as a hash-named file without an extension (same fix as the core's History
        // `clip_file_named` and the Swift `NamedFiles`).
        val tmp = File(dir, ".${java.util.UUID.randomUUID()}.tmp")
        try {
            dir.mkdirs()
            linkOrCopyFile(assetPath, tmp.path)
            java.nio.file.Files.move(tmp.toPath(), target.toPath(),
                java.nio.file.StandardCopyOption.REPLACE_EXISTING, java.nio.file.StandardCopyOption.ATOMIC_MOVE)
        } catch (e: Exception) {
            if (!current(target, asset)) return assetPath
        } finally {
            tmp.delete()   // left behind when the move found another link of the same file
        }
        // Links under an older name of this favorite (renamed since).
        dir.listFiles()?.forEach { if (it.name != name && !it.name.startsWith(".")) it.deleteRecursively() }
        return target.path
    }

    private fun current(target: File, asset: File): Boolean =
        target.isFile && target.length() == asset.length() && target.lastModified() >= asset.lastModified()

    /** Removes links older than [olderThanMs] (they keep deleted assets' bytes alive otherwise). */
    fun clean(olderThanMs: Long) {
        val limit = System.currentTimeMillis() - olderThanMs
        root.listFiles()?.forEach { if (olderThanMs == 0L || it.lastModified() < limit) it.deleteRecursively() }
    }
}

/** In-memory [SecretStore] for tests and previews (lost when the process ends). */
class MemorySecretStore : SecretStore {
    private val map = HashMap<String, ByteArray>()
    override fun get(key: String): ByteArray? = synchronized(map) { map[key]?.copyOf() }
    override fun set(key: String, value: ByteArray) { synchronized(map) { map[key] = value.copyOf() } }
    override fun delete(key: String) { synchronized(map) { map.remove(key) } }
}

/**
 * File-backed [SecretStore] for development builds and tests (one file per key under [dir]).
 * Not for production: Android uses the Keystore and Windows DPAPI (design §4).
 */
class FileSecretStore(private val dir: File) : SecretStore {
    init { dir.mkdirs() }
    private fun file(key: String) = File(dir, key.map { if (it.isLetterOrDigit() || it in "-_.") it else '_' }.joinToString(""))
    @Synchronized override fun get(key: String): ByteArray? = file(key).takeIf { it.isFile }?.readBytes()
    @Synchronized override fun set(key: String, value: ByteArray) {
        val tmp = File(dir, ".${file(key).name}.tmp")
        tmp.writeBytes(value)
        if (!tmp.renameTo(file(key))) { file(key).delete(); tmp.renameTo(file(key)) }
    }
    @Synchronized override fun delete(key: String) { file(key).delete() }
}
