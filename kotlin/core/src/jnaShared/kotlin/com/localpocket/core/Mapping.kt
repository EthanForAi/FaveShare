package com.localpocket.core

import com.localpocket.core.ffi.*

// Conversions between the generated FFI records (`Ffi*`) and the models. Mirrors
// apple/Packages/LocalPocketRustCore/.../Mapping.swift line by line; wording goes through
// [CoreText], so it arrives translated once the app installs a translator.

internal object Map {
    private fun ULong.clampInt(): Int = if (this > Int.MAX_VALUE.toULong()) Int.MAX_VALUE else toInt()
    private fun ULong.clampLong(): Long = if (this > Long.MAX_VALUE.toULong()) Long.MAX_VALUE else toLong()

    fun bytes(n: ULong): String = CoreText.bytes(n.clampLong())

    fun oneLine(s: String): String = s.lines().map { it.trim() }.filter { it.isNotEmpty() }.joinToString(" ")

    fun kind(k: FfiFavoriteKind): FavoriteKind = FavoriteKind.valueOf(k.name)
    fun ffiKind(k: FavoriteKind): FfiFavoriteKind = FfiFavoriteKind.valueOf(k.name)
    fun kindFilter(k: KindFilter): FfiKindFilter = FfiKindFilter.valueOf(k.name)
    fun deviceKind(k: FfiDeviceKind): DeviceKind = DeviceKind.valueOf(k.name)
    fun ffiDeviceKind(k: DeviceKind): FfiDeviceKind = FfiDeviceKind.valueOf(k.name)

    fun localState(s: FfiLocalState): AssetLocalState = when (s) {
        is FfiLocalState.None -> AssetLocalState.NONE
        is FfiLocalState.Local -> AssetLocalState.LOCAL
        is FfiLocalState.Remote -> AssetLocalState.REMOTE
        is FfiLocalState.Downloading -> AssetLocalState.DOWNLOADING
    }

    fun delivery(d: FfiDeliveryState): DeliveryState = DeliveryState.valueOf(d.name)

    // Favorites

    fun subtitle(s: FfiFavoriteSummary): String {
        val k = kind(s.kind)
        if (k.isTextual) return oneLine(s.excerpt ?: "")
        val parts = ArrayList<String>()
        when (k) {
            FavoriteKind.IMAGE -> parts.add(CoreText.kindWord(FavoriteKind.IMAGE))
            FavoriteKind.VIDEO -> parts.add(CoreText.kindWord(FavoriteKind.VIDEO))
            else -> {
                val name = s.filename ?: ""
                val ext = if (name.lastIndexOf('.') > 0) name.substringAfterLast('.') else ""
                parts.add(if (ext.isEmpty()) CoreText.kindWord(FavoriteKind.FILE) else ext.uppercase())
            }
        }
        s.info?.takeIf { it.isNotEmpty() }?.let { parts.add(it) }
        s.byteSize?.let { parts.add(bytes(it)) }
        return parts.joinToString(" · ")
    }

    fun summary(s: FfiFavoriteSummary): FavoriteSummary = FavoriteSummary(
        id = s.id, kind = kind(s.kind), title = s.title, subtitle = subtitle(s), collectionId = s.collectionId,
        pinned = s.pinned, delivery = delivery(s.delivery), localState = localState(s.localState),
        byteSize = s.byteSize?.clampLong(), thumbnailPath = s.thumbnailPath, updatedAtMs = s.updatedMs,
    )

    data class Line(val code: DeliveryCode, val text: String, val ok: Boolean)

    fun deliveryLine(status: FfiDeviceStatus, isThisDevice: Boolean, conflict: Boolean): Line {
        fun line(code: DeliveryCode, ok: Boolean) = Line(code, CoreText.delivery(code), ok)
        if (conflict && !isThisDevice) return line(DeliveryCode.DIFFERENT_VERSION, false)
        return when (status) {
            is FfiDeviceStatus.SavedHere -> line(DeliveryCode.SAVED_HERE, true)
            is FfiDeviceStatus.DownloadsWhenOpened -> line(DeliveryCode.DOWNLOADS_WHEN_OPENED, true)
            is FfiDeviceStatus.Downloading -> {
                val pct = if (status.total > 0uL) (status.have.toDouble() / status.total.toDouble() * 100).toInt() else 0
                Line(DeliveryCode.DOWNLOADING, CoreText.delivery(DeliveryCode.DOWNLOADING, pct), false)
            }
            is FfiDeviceStatus.UpToDate -> line(DeliveryCode.UP_TO_DATE, true)
            is FfiDeviceStatus.Sending -> line(DeliveryCode.SENDING, false)
            is FfiDeviceStatus.WaitingForNetwork -> line(DeliveryCode.WAITING_FOR_WIFI, false)
            is FfiDeviceStatus.Paused -> line(DeliveryCode.PAUSED, false)
            is FfiDeviceStatus.Offline -> line(DeliveryCode.OFFLINE, false)
            is FfiDeviceStatus.UpdateRequired -> line(DeliveryCode.UPDATE_REQUIRED, false)
        }
    }

    /** One card at a time: body first, then title, then the file. */
    fun conflict(cs: List<FfiConflict>): ConflictInfo? {
        val order = mapOf("body" to 0, "title" to 1, "asset" to 2)
        val c = cs.minByOrNull { order[it.field] ?: 9 } ?: return null
        fun v(s: FfiConflictSide) = ConflictVersion(s.deviceName, s.editedMs, s.text)
        return ConflictInfo(c.field, v(c.a), v(c.b))
    }

    fun detail(d: FfiFavoriteDetail, filePath: String?): FavoriteDetail {
        val conflict = conflict(d.conflicts)
        val lines = d.deliveryLines.map { l ->
            val (code, text, ok) = deliveryLine(l.status, l.isThisDevice, conflict != null)
            DeviceDelivery(l.deviceId, l.name, deviceKind(l.kind), l.isThisDevice, text, ok, code)
        }
        return FavoriteDetail(
            summary = summary(d.summary), body = d.body, notes = d.notes, tags = d.tags,
            filename = d.summary.filename, mime = d.summary.mime, info = d.summary.info, filePath = filePath,
            keepOffline = d.keepOffline, createdAtMs = d.summary.createdMs, originDeviceName = d.originName,
            deliveries = lines, conflict = conflict, team = d.team, addedBy = d.addedBy,
        )
    }

    fun save(r: FfiSaveResult): SaveResult = SaveResult(r.favoriteId, r.alreadyIn?.let { it.collectionName ?: CoreText.unsorted })

    fun trash(t: FfiTrashItem): TrashItem = TrashItem(t.id, kind(t.kind), t.title, t.deletedMs, t.daysLeft.toInt())

    fun collection(c: FfiCollection): CollectionInfo =
        CollectionInfo(c.id, c.name, c.parentId, c.color.toInt(), c.count.clampInt(), c.team)

    // History

    fun storedAs(c: FfiHistoryClip): String = when (val s = c.storedAs) {
        is FfiStoredAs.Text -> if (c.kind == FfiFavoriteKind.LINK) CoreText.storedTextBytes(s.bytes.clampLong())
            else CoreText.storedTextCharacters(c.text.codePointCount(0, c.text.length))
        is FfiStoredAs.Reference -> if (c.sourceMissing) CoreText.storedReferenceMissing else CoreText.storedReference
        is FfiStoredAs.NameOnly -> CoreText.storedNameOnly
        is FfiStoredAs.CachedCopy -> CoreText.storedCachedCopy(bytes(s.bytes))
        is FfiStoredAs.Expired -> CoreText.storedExpired
    }

    fun clip(c: FfiHistoryClip): HistoryClip {
        val k = kind(c.kind)
        val text = if (c.text.isEmpty() && !k.isTextual)
            (if (k == FavoriteKind.IMAGE) CoreText.kindWord(FavoriteKind.IMAGE) else CoreText.kindWord(FavoriteKind.FILE)) else c.text
        return HistoryClip(
            id = c.id, kind = k, text = text, sourceApp = c.sourceApp, copiedAtMs = c.copiedMs,
            byteSize = c.byteSize?.clampLong(), storedAs = storedAs(c), pinned = c.pinned,
            sourceMissing = c.sourceMissing, favorited = c.favoritedAs != null, nameOnly = c.storedAs is FfiStoredAs.NameOnly,
            fromDevice = c.fromDeviceName,
            receivedFile = c.receivedFile?.let { ReceivedFile(it.requested, it.downloaded, it.expiresMs) },
            mime = c.mime,
            sent = c.sent,
            favoriteTeam = c.favoriteTeam,
        )
    }

    /** Counts the per-clip outcomes of `saveClipsToCollection`. */
    fun saveClips(out: List<FfiClipSave>): SaveClipsResult {
        var saved = 0; var moved = 0; var there = 0; var notDl = 0; var missing = 0; var failed = 0
        val ids = ArrayList<String>()
        for (o in out) when (val x = o.outcome) {
            is FfiClipSaveOutcome.Saved -> { saved++; ids += x.result.favoriteId }
            is FfiClipSaveOutcome.Moved -> { moved++; ids += x.favoriteId }
            is FfiClipSaveOutcome.AlreadyThere -> { there++; ids += x.favoriteId }
            FfiClipSaveOutcome.NotDownloaded -> notDl++
            FfiClipSaveOutcome.SourceMissing, FfiClipSaveOutcome.NotFound -> missing++
            is FfiClipSaveOutcome.Failed -> failed++
        }
        return SaveClipsResult(saved, moved, there, notDl, missing, failed, ids)
    }

    fun newClip(c: NewClip): FfiNewClip {
        val content: FfiClipInput = when (val x = c.content) {
            is NewClip.Content.Text -> FfiClipInput.Text(x.text)
            is NewClip.Content.Link -> FfiClipInput.Link(x.text)
            is NewClip.Content.Code -> FfiClipInput.Code(x.text)
            is NewClip.Content.ImageData -> FfiClipInput.Image(x.bytes, x.mime)
            is NewClip.Content.File -> {
                val size = if (x.nameOnly) null else java.io.File(x.path).takeIf { it.isFile }?.length()?.toULong()
                FfiClipInput.File(x.path, null, x.nameOnly, size)
            }
        }
        return FfiNewClip(content, c.sourceApp)
    }

    // Group and sync

    fun memberStatus(m: FfiMember): String {
        if (!m.isThisDevice && (m.status is FfiDeviceStatus.SavedHere || m.status is FfiDeviceStatus.DownloadsWhenOpened)) {
            return if (m.online) CoreText.l("Nearby") else CoreText.l("Not nearby")
        }
        return CoreText.member(memberStatusCode(m), m.online, m.pendingChanges.clampInt())
    }

    fun memberStatusCode(m: FfiMember): MemberStatusCode {
        if (m.isThisDevice) return MemberStatusCode.THIS_DEVICE
        return when (m.status) {
            is FfiDeviceStatus.UpToDate -> MemberStatusCode.UP_TO_DATE
            is FfiDeviceStatus.Sending -> MemberStatusCode.SENDING
            is FfiDeviceStatus.WaitingForNetwork -> MemberStatusCode.WAITING_FOR_NETWORK
            is FfiDeviceStatus.Paused -> MemberStatusCode.PAUSED
            is FfiDeviceStatus.Offline -> MemberStatusCode.OFFLINE
            is FfiDeviceStatus.UpdateRequired -> MemberStatusCode.UPDATE_REQUIRED
            is FfiDeviceStatus.Downloading -> MemberStatusCode.RECEIVING
            is FfiDeviceStatus.SavedHere, is FfiDeviceStatus.DownloadsWhenOpened ->
                if (m.online) MemberStatusCode.CONNECTED else MemberStatusCode.OFFLINE
        }
    }

    /** Desktops (Mac, Windows) say "Offline" where phones say "Waiting for Wi-Fi". */
    fun syncStatus(s: FfiSyncStatus, kind: DeviceKind): SyncStatus {
        val desktop = kind == DeviceKind.MAC || kind == DeviceKind.WINDOWS
        val phase = when (s.phase) {
            FfiSyncPhase.NO_GROUP, FfiSyncPhase.REMOVED_FROM_GROUP -> SyncPhase.NO_GROUP
            FfiSyncPhase.PAUSED -> SyncPhase.PAUSED
            FfiSyncPhase.WAITING_FOR_NETWORK -> if (desktop) SyncPhase.OFFLINE else SyncPhase.WAITING_FOR_WIFI
            FfiSyncPhase.OFFLINE -> SyncPhase.OFFLINE
            FfiSyncPhase.SYNCING -> SyncPhase.SYNCING
            FfiSyncPhase.UP_TO_DATE -> SyncPhase.IDLE
        }
        return SyncStatus(phase, s.onlinePeers.toInt(), s.totalPeers.toInt(), s.pendingChanges.clampInt())
    }

    fun discovery(d: FfiDiscoveryInfo): DiscoveryInfo = DiscoveryInfo(d.serviceType, d.instanceName, d.port.toInt(), d.txt)

    fun peer(p: PeerEndpoint): FfiPeer = FfiPeer(
        host = p.host, port = p.port.toUShort(), shortCode = p.shortCode, groupTag = p.groupTag, sharedTag = p.sharedTag,
        instanceName = p.instanceName, kind = p.kind.wireName, model = p.name, invites = p.acceptsInvites, joinRequests = p.acceptsJoinRequests,
    )

    // Nearby invites

    fun nearby(d: FfiNearbyDevice): NearbyDevice = NearbyDevice(d.id, d.model, deviceKind(d.kind), d.shortCode, d.inOtherGroup, d.canAskToJoin)

    fun incoming(i: FfiIncomingInvite): IncomingInvite =
        IncomingInvite(i.id, i.fromName, deviceKind(i.fromKind), i.personName, i.people, i.number.toInt(), i.mine)

    fun incomingJoin(r: FfiIncomingJoinRequest): IncomingJoinRequest =
        IncomingJoinRequest(r.id, r.fromName, deviceKind(r.fromKind), r.number.toInt())

    fun outcome(o: FfiInviteOutcome): InviteOutcome = InviteOutcome.valueOf(o.name)

    // Send to …

    fun sendTarget(t: FfiSendTarget): SendTarget = SendTarget(t.deviceId, t.name, deviceKind(t.kind), t.online, t.lastSeenMs)

    fun ffiSendItem(i: SendItem): FfiSendItem = FfiSendItem(ffiKind(i.kind), i.name, i.mime, i.text, i.path, i.thumb)

    fun sendOutcome(o: FfiSendOutcome): SendOutcome = when (o) {
        is FfiSendOutcome.Sent -> SendOutcome.Sent(o.stored.toInt(), o.failed.toInt())
        is FfiSendOutcome.Refused -> SendOutcome.Refused(SendRefusal.valueOf(o.reason.name), o.needed.clampLong())
    }

    fun desktopClip(d: FfiDesktopClip): DesktopClip = DesktopClip(clip(d.clip), desktopClipAction(d.action))

    fun desktopClipAction(a: FfiDesktopClipAction): DesktopClipAction = when (a) {
        is FfiDesktopClipAction.Text -> DesktopClipAction.Text
        is FfiDesktopClipAction.Ready -> DesktopClipAction.Ready(a.path)
        is FfiDesktopClipAction.Downloading -> DesktopClipAction.Downloading
        is FfiDesktopClipAction.TooBig -> DesktopClipAction.TooBig
    }

    // Settings and storage

    fun settings(s: FfiSettings): Settings = Settings(
        historyEnabled = s.historyEnabled, historyRetentionDays = s.historyRetentionDays.toInt(),
        historyCacheLimitMB = s.historyCacheLimitMb.clampInt(), skipConcealed = s.skipConcealed,
        excludedApps = s.excludedApps, phoneAutoDownloadMB = s.phoneAutoDownloadMb.coerceIn(Int.MIN_VALUE.toLong(), Int.MAX_VALUE.toLong()).toInt(),
        checkClipboardOnOpen = s.checkClipboardOnOpen, syncPaused = s.syncPaused,
        clipboardSync = s.clipboardSync, clipFileMinutes = s.clipFileMinutes.toInt(),
        sentToClipboard = s.sentToClipboard, desktopClipToClipboard = s.desktopClipToClipboard,
    )

    fun ffiSettings(s: Settings): FfiSettings = FfiSettings(
        historyEnabled = s.historyEnabled, historyRetentionDays = maxOf(0, s.historyRetentionDays).toUInt(),
        historyCacheLimitMb = maxOf(0, s.historyCacheLimitMB).toULong(), skipConcealed = s.skipConcealed,
        excludedApps = s.excludedApps, phoneAutoDownloadMb = s.phoneAutoDownloadMB.toLong(),
        checkClipboardOnOpen = s.checkClipboardOnOpen, syncPaused = s.syncPaused,
        clipboardSync = s.clipboardSync, clipFileMinutes = maxOf(1, s.clipFileMinutes).toUInt(),
        sentToClipboard = s.sentToClipboard, desktopClipToClipboard = s.desktopClipToClipboard,
    )

    fun storage(r: FfiStorageReport): StorageReport = StorageReport(
        r.favoritesBytes.clampLong(), r.historyCacheBytes.clampLong(), r.historyCacheLimitBytes.clampLong(),
        r.trashBytes.clampLong(), r.partialBytes.clampLong(), r.databaseBytes.clampLong(),
    )

    fun counts(c: FfiCounts): LibraryCounts = LibraryCounts(
        c.all.clampInt(), c.unsorted.clampInt(), c.byCollection.mapValues { it.value.clampInt() }, c.history.clampInt(), c.trash.clampInt(),
    )

    // Events

    fun events(e: FfiEvent): List<CoreEvent> = when (e) {
        is FfiEvent.LibraryChanged -> listOf(CoreEvent.LibraryChanged)
        is FfiEvent.SentItemsArrived -> listOf(CoreEvent.HistoryChanged, CoreEvent.SentItemsArrived(e.from, e.fromName, e.clipIds))
        is FfiEvent.PeerInOtherGroup -> listOf(CoreEvent.PeerInOtherGroup(e.address))
        is FfiEvent.HistoryChanged -> listOf(CoreEvent.HistoryChanged)
        is FfiEvent.MembersChanged -> listOf(CoreEvent.MembersChanged)
        is FfiEvent.ItemArrived -> listOf(CoreEvent.ItemArrived(e.id, e.title, e.fromName))
        is FfiEvent.DeliveryChanged -> listOf(CoreEvent.LibraryChanged, CoreEvent.SyncStatusChanged)
        is FfiEvent.PeerStatus -> listOf(CoreEvent.SyncStatusChanged, CoreEvent.MembersChanged)
        is FfiEvent.TransferProgress ->
            if (e.isThumbnail) emptyList() else listOf(CoreEvent.TransferProgress(e.favoriteId, e.done.clampLong(), e.total.clampLong()))
        is FfiEvent.TransferFinished ->
            if (e.isThumbnail) listOf(CoreEvent.LibraryChanged)
            else listOf(CoreEvent.TransferFinished(e.favoriteId, e.ok), CoreEvent.LibraryChanged, CoreEvent.SyncStatusChanged)
        is FfiEvent.TransferPaused -> {
            val r = when (e.reason) {
                FfiPauseReason.NO_SPACE -> TransferPauseReason.NoSpace(e.needed.clampLong())
                FfiPauseReason.NETWORK_NOT_ALLOWED -> TransferPauseReason.NetworkNotAllowed
                FfiPauseReason.DISCONNECTED -> TransferPauseReason.Disconnected
            }
            listOf(CoreEvent.TransferPaused(e.favoriteId, r), CoreEvent.LibraryChanged, CoreEvent.SyncStatusChanged)
        }
        is FfiEvent.VersionMismatch -> listOf(CoreEvent.VersionMismatch(e.peerName), CoreEvent.SyncStatusChanged)
        is FfiEvent.RemovedFromGroup -> listOf(CoreEvent.RemovedFromGroup, CoreEvent.MembersChanged, CoreEvent.SyncStatusChanged)
        is FfiEvent.JoinAttemptFailed -> listOf(CoreEvent.MembersChanged)
        is FfiEvent.NearbyChanged -> listOf(CoreEvent.NearbyChanged)
        is FfiEvent.InviteReceived -> listOf(CoreEvent.InviteReceived(incoming(e.invite)))
        is FfiEvent.InviteClosed -> listOf(CoreEvent.InviteClosed(e.id))
        is FfiEvent.InviteAnswered -> {
            val out = outcome(e.outcome)
            if (out == InviteOutcome.JOINED) listOf(
                CoreEvent.InviteAnswered(e.id, out, e.name), CoreEvent.MembersChanged, CoreEvent.SyncStatusChanged, CoreEvent.NearbyChanged,
            ) else listOf(CoreEvent.InviteAnswered(e.id, out, e.name))
        }
        is FfiEvent.JoinRequestReceived -> listOf(CoreEvent.JoinRequestReceived(incomingJoin(e.request)))
        // Closed after an Accept too: the asker is in the shared group now.
        is FfiEvent.JoinRequestClosed -> listOf(CoreEvent.JoinRequestClosed(e.id), CoreEvent.MembersChanged, CoreEvent.SyncStatusChanged)
        is FfiEvent.JoinRequestAnswered -> {
            val out = outcome(e.outcome)
            if (out == InviteOutcome.JOINED) listOf(
                CoreEvent.JoinRequestAnswered(e.id, out), CoreEvent.MembersChanged, CoreEvent.SyncStatusChanged, CoreEvent.LibraryChanged, CoreEvent.NearbyChanged,
            ) else listOf(CoreEvent.JoinRequestAnswered(e.id, out))
        }
    }

    // Errors

    fun error(e: FfiException): CoreError = when (e) {
        is FfiException.NoSpace -> CoreError.NoSpace(e.needed.clampLong())
        is FfiException.SourceMissing -> CoreError.SourceMissing()
        is FfiException.NotFound -> CoreError.NotFound()
        is FfiException.Corrupt -> CoreError.Corrupt()
        is FfiException.WrongPassword -> CoreError.WrongPassword(e.attemptsLeft?.toInt())
        is FfiException.WrongDeviceCode -> CoreError.WrongDeviceCode()
        is FfiException.TooManyAttempts -> CoreError.TooManyAttempts(e.retryAfterSecs.clampInt())
        is FfiException.VersionMismatch -> CoreError.VersionMismatch()
        is FfiException.NotMember -> CoreError.NotMember()
        is FfiException.NoGroup -> CoreError.NoGroup()
        is FfiException.NetworkNotAllowed -> CoreError.NetworkNotAllowed()
        is FfiException.Closed -> CoreError.Other(CoreText.l("The connection closed. Try again."))
        is FfiException.Timeout -> CoreError.Other(CoreText.l("The other device didn't answer in time. Try again."))
        is FfiException.Invalid -> CoreError.Invalid(friendly(e.detail))
        is FfiException.Io -> CoreError.Other(e.detail)
        is FfiException.Db -> CoreError.Other(e.detail)
        is FfiException.Protocol -> CoreError.Other(e.detail)
        is FfiException.Crypto -> CoreError.Other(e.detail)
        is FfiException.Internal -> CoreError.Other(e.detail)
    }

    fun friendly(detail: String): String {
        val d = detail.lowercase()
        return when {
            "password must have at least" in d -> CoreText.l("Use at least 10 characters.")
            "empty favorite" in d -> CoreText.l("Write something first.")
            "already in a group" in d -> CoreText.l("This device is already in a sync group.")
            "empty collection name" in d -> CoreText.l("Give the collection a name.")
            "empty device name" in d -> CoreText.l("Give this device a name.")
            else -> detail
        }
    }
}

/**
 * Runs an FFI call, turning [FfiException] into [CoreError]. The call runs on Dispatchers.IO so
 * the UniFFI future callback (a Rust thread attached by JNA) only ever *dispatches* the resume:
 * a caller on an undispatched context (Unconfined, Compose test effects) would otherwise run its
 * next FFI call inside that callback, and ART aborts when JNA detaches the thread ("attempting to
 * detach while still running code"; found by the Android instrumentation tests).
 */
internal suspend inline fun <T> ffi(crossinline body: suspend () -> T): T =
    kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
        try { body() } catch (e: FfiException) { throw Map.error(e) }
    }

/** A direct FFI call that maps no errors; same dispatching rule as [ffi]. */
internal suspend inline fun <T> io(crossinline body: suspend () -> T): T =
    kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) { body() }
