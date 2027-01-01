package com.localpocket.core

import kotlinx.coroutines.flow.Flow

/**
 * Everything the apps need from the core. Mirrors `LocalPocketCore.swift` one to one (same
 * operations, same rules); Swift `async throws` → `suspend` throwing [CoreError],
 * `AsyncStream<CoreEvent>` → [Flow].
 *
 * Two implementations:
 * - `FakeCore` (`:shared`): in memory, for state-holder tests and Compose previews; two can be
 *   linked to simulate sync.
 * - `RustFaveCore` (this module, JVM and Android): the real Rust core through UniFFI.
 *
 * Every function may be called from any coroutine. Lists are small pages; re-query after events.
 */
interface FaveCore {
    /** This device's id and name. */
    val deviceId: String
    val deviceName: String

    /** Core events. Each collector gets its own stream; cancel the collector to stop. */
    fun events(): Flow<CoreEvent>

    // Favorites
    suspend fun favorites(query: FavoriteQuery): List<FavoriteSummary>
    suspend fun favorite(id: String): FavoriteDetail
    suspend fun createText(title: String?, body: String, kind: FavoriteKind, collectionId: String?): String
    /** Copies the file into the asset store (streamed, hashed, de-duplicated). */
    suspend fun importFile(path: String, title: String?, collectionId: String?): SaveResult
    suspend fun update(id: String, title: String?, body: String?, notes: String?)
    /**
     * [update] for an edit that took a while. [start] is the favorite as it was when the edit began:
     * a title or text another device wrote since is kept as a conflict, not replaced.
     */
    suspend fun saveEdit(start: FavoriteDetail, title: String?, body: String?, notes: String?)
    suspend fun setTags(id: String, tags: List<String>)
    suspend fun move(ids: List<String>, toCollection: String?)
    suspend fun setPinned(id: String, pinned: Boolean)
    /** Moves to Recently Deleted on every group device. */
    suspend fun delete(ids: List<String>)
    suspend fun restore(ids: List<String>)
    /** Permanently delete items that are already in Recently Deleted. */
    suspend fun purge(ids: List<String>)
    suspend fun trash(): List<TrashItem>
    suspend fun resolveConflict(favoriteId: String, choice: ConflictChoice)
    suspend fun duplicateSuggestions(): List<DuplicateGroup>

    // Collections
    suspend fun collections(): List<CollectionInfo>
    suspend fun createCollection(name: String, parentId: String?): String
    suspend fun renameCollection(id: String, name: String)
    /** Share a collection (and its sub-collections and favorites) with the team, or make it Only me again. */
    suspend fun setCollectionTeam(id: String, team: Boolean)
    /** `deleteContents == false` moves the favorites to Unsorted. */
    suspend fun deleteCollection(id: String, deleteContents: Boolean)

    // Files on this device
    /**
     * Start downloading a favorite's file (phone on-demand). Progress arrives as events. Returns
     * the state right after the request: LOCAL (or NONE for text) means nothing will download.
     */
    suspend fun ensureLocal(favoriteId: String): AssetLocalState
    suspend fun setKeepOffline(favoriteId: String, keep: Boolean)
    /** Path of the complete local file (under its original name where possible), or null. */
    suspend fun filePath(favoriteId: String): String?

    // History (never synced)
    suspend fun history(search: String): List<HistoryClip>
    /** Returns the clip id, or null if it repeated the latest clip (its time is updated). */
    suspend fun recordClip(clip: NewClip): String?
    suspend fun favoriteFromHistory(clipId: String): SaveResult
    /**
     * "Save to collection…" from History, for one clip or a selection (`collectionId` null =
     * Unsorted; a Team collection shares them with the team). New favorites land in the
     * collection; clips that are already favorites move there; images or files still on another
     * device are skipped ([SaveClipsResult.notDownloaded]). Throws only when the collection is gone.
     */
    suspend fun saveClips(ids: List<String>, toCollection: String?): SaveClipsResult = throw CoreError.NotFound()
    /**
     * The star turned off in History: the clip's favorite goes to Recently Deleted on every device
     * that has it (a Team favorite leaves teammates' devices too), like Delete in Favorites.
     * Returns its id for Undo ([restore]), or null when it was not a favorite.
     */
    suspend fun unfavoriteClip(id: String): String? = null
    suspend fun setClipPinned(id: String, pinned: Boolean)
    suspend fun removeClips(ids: List<String>)
    suspend fun clearHistory()

    // Group and sync
    suspend fun groupState(): GroupState
    /**
     * `personName`: what teammates will see for this person. The apps pass a random [password]
     * ([GroupSecret.random]); nobody types or sees it (joining is by invitation or Ask to join).
     */
    suspend fun createGroup(password: String, personName: String? = null)
    /** Join as a new person, or as another of my devices with the code my other device shows. */
    suspend fun join(endpoint: PeerEndpoint, password: String, joinAs: JoinAs)
    /** A one-time "Add my device" code (valid 10 minutes). */
    suspend fun newDeviceCode(): String
    suspend fun setPersonName(name: String)
    /** Leave the group on this device only (teammates see it removed; favorites stay). */
    suspend fun leaveGroup()
    /** Remove every device of a teammate (`personId` from [DeviceInfo.personId]). */
    suspend fun removePerson(personId: String)
    /** A one-time invite for a QR code: `myDevice` = "Add my device", else "Invite family". */
    suspend fun newInvite(myDevice: Boolean): Invite
    /** Join with the invite code another device shows, without the password. */
    suspend fun joinWithInvite(endpoint: PeerEndpoint, code: String, name: String?)
    /** Download an image or file copied on another of your devices (a tap in History). */
    suspend fun downloadClip(id: String)
    /** Stores a small JPEG preview (≤ 24 KB) of an image, video or file clip. */
    suspend fun setClipThumbnail(id: String, jpeg: ByteArray)
    suspend fun clipThumbnail(id: String): ByteArray?
    /** Remove another of MY devices. A teammate's device is refused: use [removePerson]. */
    suspend fun removeMember(deviceId: String)
    suspend fun changePassword(newPassword: String)
    /** The plain password, only on devices where it was typed. */
    suspend fun revealPassword(): String?
    suspend fun renameThisDevice(name: String)
    suspend fun syncStatus(): SyncStatus
    suspend fun syncNow()
    /** From the platform network monitor: true on Wi-Fi (and Ethernet on desktops). */
    suspend fun setNetworkAllowed(allowed: Boolean)
    /** What to advertise over DNS-SD; null while sync is not allowed. */
    suspend fun discoveryInfo(): DiscoveryInfo?
    /** DNS-SD results; the core decides which are group members and connects. */
    suspend fun peersChanged(endpoints: List<PeerEndpoint>)
    /** The app moved to background / foreground (phone lifecycle). */
    suspend fun setForeground(foreground: Boolean)

    // Settings and storage
    suspend fun settings(): Settings
    suspend fun updateSettings(settings: Settings)
    suspend fun storageReport(): StorageReport
    /** Run cleanup now (history retention, cache cap, trash purge, orphaned temp files). */
    suspend fun runMaintenance()

    // Contract v1.1
    suspend fun counts(): LibraryCounts
    /** The content of a history clip, for copying it again. */
    suspend fun clipContent(id: String): ClipContent

    // Clipboard batches (docs/batch-clipboard.md)
    /**
     * The received files of [ids] to put on the clipboard as one batch, in that order, each under its
     * real name (unique within the batch). Text clips, clips not from another device and files not
     * here are left out. Write them, then call [clipboardWritten].
     */
    suspend fun filesForClipboard(ids: List<String>): List<ClipboardFile> {
        val all = history("").associateBy { it.id }
        return ids.mapNotNull { id ->
            val c = all[id]?.takeIf { !it.kind.isTextual && it.fromDevice != null } ?: return@mapNotNull null
            (clipContent(id) as? ClipContent.File)?.let { ClipboardFile(id, it.path, true) }
        }
    }
    /**
     * For items that were just sent here: like [filesForClipboard], but when the batch on the clipboard
     * also came from sends within the last minute, the new files join it and the whole batch comes back
     * (earlier files first), so items shared one at a time paste together.
     */
    suspend fun filesForSentClipboard(ids: List<String>): List<ClipboardFile> = filesForClipboard(ids)
    /** The newest batch is on the clipboard; [change] is the clipboard's sequence number right after. */
    suspend fun clipboardWritten(change: Long) {}
    /**
     * The clipboard is at [change] (every change the app notices, and once at start). Another number
     * than the batch's own write starts its 15-minute grace period.
     */
    suspend fun clipboardChanged(change: Long) {}
    /** Connect to a device by address (manual entry when multicast is blocked). Kept across restarts. */
    suspend fun addPeer(host: String, port: Int)

    // Nearby invites (1.1)
    suspend fun nearbyDevices(): List<NearbyDevice>
    suspend fun invite(nearbyId: String, mine: Boolean): OutgoingInvite
    suspend fun cancelInvite(id: ULong)
    suspend fun pendingInvite(): IncomingInvite?
    suspend fun answerInvite(id: ULong, accept: Boolean, name: String?)
    /** Leave the shared group with all of my devices; they stay linked (My devices). */
    suspend fun leaveSharedGroup()

    // Ask to join (1.2)
    /**
     * Ask a nearby device ([NearbyDevice.canAskToJoin]) to let this person join its shared group
     * as a new person named [name]. Returns once it shows the request; the answer arrives as
     * [CoreEvent.JoinRequestAnswered]. Joining moves my whole person (all my devices).
     */
    suspend fun askToJoin(nearbyId: String, name: String?): OutgoingJoinRequest
    /** Withdraw a request this device sent. */
    suspend fun cancelJoinRequest(id: ULong)
    /** The request waiting here for an answer, if any. */
    suspend fun pendingJoinRequest(): IncomingJoinRequest?
    /** Accept (admit the asker's person as a new teammate) or decline. NotFound if it is gone. */
    suspend fun answerJoinRequest(id: ULong, accept: Boolean)

    // Send to … (docs/protocol-send.md)
    /** My other devices I can send to, computers first. Teammates are never targets. */
    suspend fun sendTargets(): List<SendTarget>
    /**
     * Sends [items] (1–100) straight to [targetDeviceId]'s History. [progress] gets (bytes done,
     * bytes total) from a core thread. Throws [CoreError] when the device can't be reached or a
     * file is gone ([CoreError.SourceMissing]); a "no" from the device is [SendOutcome.Refused].
     */
    suspend fun sendItems(targetDeviceId: String, items: List<SendItem>, progress: ((Long, Long) -> Unit)? = null): SendOutcome

    // Desktop clip → phone clipboard
    /**
     * On a phone opening: the clip just copied on one of my computers to put on this phone's
     * clipboard, or null. For a file not here yet this starts its download and answers
     * [DesktopClipAction.Downloading]; ask again when History changes.
     */
    suspend fun desktopClipForClipboard(): DesktopClip?
    /** After writing the clipboard (or showing the "too big" hint): never apply this clip again. */
    suspend fun markDesktopClipApplied(id: String)

    // Phone copy → computer clipboard
    /**
     * On a computer, on every History change: the text, link or code just copied on one of my
     * phones to put on the clipboard, or null (rule in the core, `lp_store::phone_clip`). It is
     * remembered as applied before it is returned: write it once, marked as FaveShare's own
     * write. [localChangeMs]: when the app last noticed a clipboard change here that was not its
     * own write (Unix ms), 0 when none since it started.
     */
    suspend fun takePhoneClipForClipboard(localChangeMs: Long): HistoryClip? = null
}

/**
 * Device-only secret storage the platform provides (Android Keystore, Windows DPAPI, a file
 * store in tests). Mirrors `FfiSecretStore`; called from core threads, must be thread-safe and
 * must never sync or back up the values.
 *
 * TODO(android agent): `KeystoreSecretStore` (AES-256-GCM key in Android Keystore wrapping
 * each secret, ciphertext under noBackupFilesDir). TODO(windows agent): `DpapiSecretStore`
 * (CryptProtectData, files in %LOCALAPPDATA%\LocalPocket\secrets). Design §4.
 */
interface SecretStore {
    fun get(key: String): ByteArray?
    fun set(key: String, value: ByteArray)
    fun delete(key: String)
}

