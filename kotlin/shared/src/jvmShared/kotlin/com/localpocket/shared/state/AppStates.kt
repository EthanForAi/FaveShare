package com.localpocket.shared.state

import com.localpocket.core.*
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/**
 * History (never synced): search (debounced), pin, remove, clear, star to save, and recording
 * a clip (the Paste button; the Windows clipboard watcher). Saving is gated by [canAdd].
 * History → Favorites: the star on a favorited clip removes the favorite (a Team one after
 * [teamConfirm]; Undo restores it), "Save to collection" saves one clip or the selection
 * ([Ui.selecting]). Reloads on HistoryChanged and LibraryChanged (the star follows a favorite
 * deleted or restored in Favorites or on another device).
 */
class HistoryState(
    core: FaveCore,
    scope: CoroutineScope,
    private val searchDebounceMs: Long = 250,
    private val canAdd: () -> Boolean = { true },
) : StateHolder(core, scope) {
    data class Ui(
        val search: String = "", val clips: List<HistoryClip> = emptyList(), val loaded: Boolean = false,
        /** Selection mode (Android long-press; batch "Save to collection"). */
        val selecting: Boolean = false,
        val selected: Set<String> = emptySet(),
    )

    /**
     * The last History → Favorites message: [success] = all saved (else a warning), [undoFavoriteId]
     * = Undo restores that favorite ([undo]).
     */
    data class Notice(val text: String, val success: Boolean = true, val undoFavoriteId: String? = null)

    private val _ui = MutableStateFlow(Ui())
    val ui: StateFlow<Ui> = _ui.asStateFlow()

    private val _notice = MutableStateFlow<String?>(null)
    /** "Saved to Favorites" / "Saved. Also in “X”." after starring a clip. */
    val notice: StateFlow<String?> = _notice.asStateFlow()

    private val _paywall = MutableStateFlow(false)
    val paywallRequested: StateFlow<Boolean> = _paywall.asStateFlow()

    private val _saveNotice = MutableStateFlow<Notice?>(null)
    /** Message after "Save to collection" or the star turned off (with Undo). */
    val saveNotice: StateFlow<Notice?> = _saveNotice.asStateFlow()

    private val _teamConfirm = MutableStateFlow<HistoryClip?>(null)
    /** A Team favorite waits for "Remove for everyone" ([confirmUnfavorite]) or Cancel ([cancelUnfavorite]). */
    val teamConfirm: StateFlow<HistoryClip?> = _teamConfirm.asStateFlow()

    private var searchJob: Job? = null

    init {
        reloadOn({ it == CoreEvent.HistoryChanged || it == CoreEvent.LibraryChanged }) { reload() }
    }

    suspend fun reload() {
        val q = _ui.value.search
        val clips = core.history(q.trim())
        _ui.update {
            if (it.search != q) it
            else {
                // Clips removed meanwhile leave the selection (a search keeps hidden ones selected).
                val kept = if (q.isEmpty()) it.selected.intersect(clips.map { c -> c.id }.toSet()) else it.selected
                it.copy(clips = clips, loaded = true, selected = kept)
            }
        }
    }

    fun setSearch(text: String) {
        _ui.update { it.copy(search = text) }
        searchJob?.cancel()
        searchJob = scope.launch {
            delay(searchDebounceMs)
            try { reload() } catch (e: CoreError) { fail(e.message) }
        }
    }

    /** Records a clip (returns its id; null for a repeat of the latest clip or with History off). */
    suspend fun record(clip: NewClip): String? = attempt { core.recordClip(clip) }

    fun setPinned(id: String, pinned: Boolean) = action { core.setClipPinned(id, pinned) }
    fun remove(ids: List<String>) = action { core.removeClips(ids) }
    /** Clears everything except pinned clips. */
    fun clear() = action { core.clearHistory() }
    fun download(id: String) = action { core.downloadClip(id) }
    suspend fun content(id: String): ClipContent? = attempt { core.clipContent(id) }

    /** Star: save the clip to Favorites. */
    suspend fun save(id: String): SaveResult? {
        val c = _ui.value.clips.firstOrNull { it.id == id }
        if (c != null && c.sourceMissing) { fail(CoreError.SourceMissing().message); return null }
        if (!canAdd()) { _paywall.value = true; return null }
        val r = attempt { core.favoriteFromHistory(id) } ?: return null
        _notice.value = r.alreadyIn?.let { CoreText.f("Saved. Also in “%@”.", it) } ?: CoreText.l("Saved to Favorites")
        return r
    }

    fun clearNotice() { _notice.value = null; _saveNotice.value = null }
    fun dismissPaywall() { _paywall.value = false }

    // History → Favorites

    /**
     * The star: saves a clip that is not a favorite ([save]); on a favorite it removes it, at
     * once for Only me, after [teamConfirm] for a Team favorite.
     */
    suspend fun star(clip: HistoryClip) {
        if (!clip.favorited) { save(clip.id); return }
        if (clip.favoriteTeam) { _teamConfirm.value = clip; return }
        unfavorite(clip)
    }

    /** The star turned off: the favorite goes to Recently Deleted (not paywalled). Returns its id. */
    suspend fun unfavorite(clip: HistoryClip): String? {
        val fav = attempt { core.unfavoriteClip(clip.id) } ?: return null
        _saveNotice.value = Notice(SaveClipsText.removed, success = true, undoFavoriteId = fav)
        _notice.value = SaveClipsText.removed
        return fav
    }

    /** "Remove for everyone" on the Team confirmation. */
    suspend fun confirmUnfavorite(): String? {
        val c = _teamConfirm.value ?: return null
        _teamConfirm.value = null
        return unfavorite(c)
    }

    fun cancelUnfavorite() { _teamConfirm.value = null }

    /** Undo after the star was turned off: restores the favorite. */
    fun undo(favoriteId: String) = action {
        core.restore(listOf(favoriteId))
        if (_saveNotice.value?.undoFavoriteId == favoriteId) _saveNotice.value = null
    }

    /**
     * "Save to collection" for [ids] (`collectionId` null = Unsorted, named [collectionName]).
     * Gated like the star. Leaves selection mode. Returns the toast, or null when gated or failed.
     */
    suspend fun saveToCollection(ids: List<String>, collectionId: String?, collectionName: String?): SaveClipsText.Toast? {
        if (ids.isEmpty()) return null
        if (!canAdd()) { _paywall.value = true; return null }
        val clips = _ui.value.clips
        val from = ids.firstNotNullOfOrNull { id -> clips.firstOrNull { it.id == id }?.takeIf { it.receivedFile?.downloaded == false }?.fromDevice }
        val r = attempt { core.saveClips(ids, collectionId) } ?: return null
        val toast = SaveClipsText.toast(r, if (collectionId == null) null else collectionName, from)
        _saveNotice.value = Notice(toast.text, success = toast.allSaved)
        _notice.value = toast.text
        exitSelection()
        return toast
    }

    /** "Save to collection" on one row: not offered for a clip still on another device. */
    fun canSaveToCollection(clip: HistoryClip): Boolean = clip.receivedFile?.downloaded != false

    // Selection mode

    fun startSelection(id: String? = null) = _ui.update { it.copy(selecting = true, selected = if (id != null) setOf(id) else emptySet()) }
    fun toggleSelected(id: String) = _ui.update {
        it.copy(selecting = true, selected = if (id in it.selected) it.selected - id else it.selected + id)
    }
    fun exitSelection() = _ui.update { it.copy(selecting = false, selected = emptySet()) }
    /** "%lld selected" for the selection bar. */
    val selectionTitle: String get() = SaveClipsText.selected(_ui.value.selected.size)
}

/**
 * Devices screen: people and their devices (status lines from MemberStatusCode), sync status,
 * nearby devices, invitations and "Ask to join", and the member actions. Devices join only by
 * invitation ("Add my device", "Invite to shared group") or "Ask to join"; a teammate's devices
 * are removed only as a whole person. Reloads on MembersChanged, SyncStatusChanged and
 * NearbyChanged; tracks invitation and join-request events.
 */
class DevicesState(core: FaveCore, scope: CoroutineScope) : StateHolder(core, scope) {
    data class Ui(
        val group: GroupState? = null,
        val people: List<PersonGroup> = emptyList(),
        val sync: SyncStatus? = null,
        val nearby: List<NearbyDevice> = emptyList(),
        /** An invitation waiting on this device. */
        val incoming: IncomingInvite? = null,
        /** The invitation this device sent and its answer once it arrives. */
        val outgoing: OutgoingInvite? = null,
        val outgoingAnswer: InviteOutcome? = null,
        /** Someone nearby asks to join this device's shared group. */
        val incomingJoin: IncomingJoinRequest? = null,
        /** The "Ask to join" request this device sent, and its answer once it arrives. */
        val outgoingJoin: OutgoingJoinRequest? = null,
        val outgoingJoinAnswer: InviteOutcome? = null,
        val removedFromGroup: Boolean = false,
        /** Internal: the id an answer arrived for before [askToJoin] returned. */
        val earlyJoinAnswer: ULong? = null,
    ) {
        /** Nearby devices whose shared group this device can ask to join. */
        val joinable: List<NearbyDevice> get() = nearby.filter { it.canAskToJoin }
        /** An invitation or a request is on its way: one at a time. */
        val busy: Boolean get() = (outgoing != null && outgoingAnswer == null) || (outgoingJoin != null && outgoingJoinAnswer == null)
    }

    private val _ui = MutableStateFlow(Ui())
    val ui: StateFlow<Ui> = _ui.asStateFlow()

    init {
        reloadOn({ it == CoreEvent.MembersChanged || it == CoreEvent.SyncStatusChanged || it == CoreEvent.NearbyChanged }) { reload() }
        scope.launch(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) {
            core.events().collect { e ->
                when (e) {
                    is CoreEvent.InviteReceived -> _ui.update { it.copy(incoming = e.invite) }
                    is CoreEvent.InviteClosed -> _ui.update { if (it.incoming?.id == e.id) it.copy(incoming = null) else it }
                    is CoreEvent.InviteAnswered -> _ui.update { if (it.outgoing?.id == e.id) it.copy(outgoingAnswer = e.outcome) else it }
                    is CoreEvent.JoinRequestReceived -> _ui.update { it.copy(incomingJoin = e.request) }
                    is CoreEvent.JoinRequestClosed -> _ui.update { if (it.incomingJoin?.id == e.id) it.copy(incomingJoin = null) else it }
                    is CoreEvent.JoinRequestAnswered -> {
                        // The answer can come before askToJoin returns: keep it for the id.
                        _ui.update { if (it.outgoingJoin == null || it.outgoingJoin.id == e.id) it.copy(outgoingJoinAnswer = e.outcome, earlyJoinAnswer = e.id) else it }
                    }
                    is CoreEvent.RemovedFromGroup -> _ui.update { it.copy(removedFromGroup = true) }
                    else -> {}
                }
            }
        }
    }

    suspend fun reload() {
        val g = core.groupState()
        val s = core.syncStatus()
        val n = core.nearbyDevices()
        val inv = core.pendingInvite()
        val join = core.pendingJoinRequest()
        _ui.update { it.copy(group = g, people = g.people, sync = s, nearby = n, incoming = inv, incomingJoin = join, removedFromGroup = g.removedFromGroup) }
    }

    fun renameThisDevice(name: String) = action { core.renameThisDevice(name) }
    fun setPersonName(name: String) = action { core.setPersonName(name) }

    /** One of my own devices (no person id counts as mine). */
    fun isMine(d: DeviceInfo): Boolean = isMine(d, _ui.value.group)

    /** Removes another of MY devices. A teammate's device is refused here: remove the whole person. */
    fun removeMember(deviceId: String) {
        val d = _ui.value.group?.members?.firstOrNull { it.id == deviceId }
        if (d != null && !isMine(d)) return
        action { core.removeMember(deviceId) }
    }

    /** "Remove <person>": every device of a teammate. */
    fun removePerson(personId: String) = action { core.removePerson(personId) }
    fun leaveGroup() = action { core.leaveGroup() }
    fun leaveSharedGroup() = action { core.leaveSharedGroup() }
    fun addPeer(host: String, port: Int) = action { core.addPeer(host, port) }

    /** Invites a nearby device; the answer arrives in [Ui.outgoingAnswer]. */
    suspend fun invite(nearbyId: String, mine: Boolean): OutgoingInvite? {
        if (_ui.value.busy) return null
        _ui.update { it.copy(outgoing = null, outgoingAnswer = null) }
        val o = attempt { core.invite(nearbyId, mine) } ?: return null
        _ui.update { it.copy(outgoing = o, outgoingAnswer = it.outgoingAnswer) }
        return o
    }

    fun cancelInvite() {
        val o = _ui.value.outgoing ?: return
        _ui.update { it.copy(outgoing = null, outgoingAnswer = null) }
        action { core.cancelInvite(o.id) }
    }

    fun answer(accept: Boolean, name: String? = null) {
        val i = _ui.value.incoming ?: return
        action {
            core.answerInvite(i.id, accept, name)
            _ui.update { it.copy(incoming = null) }
        }
    }

    // Ask to join

    /**
     * Asks a nearby device ([NearbyDevice.canAskToJoin]) to let this person join its shared
     * group, as [name] (else my name in the team). The answer arrives in [Ui.outgoingJoinAnswer].
     */
    suspend fun askToJoin(nearbyId: String, name: String? = null): OutgoingJoinRequest? {
        if (_ui.value.busy) return null
        val n = name?.trim()?.takeIf { it.isNotEmpty() } ?: _ui.value.group?.myPersonName
        _ui.update { it.copy(outgoingJoin = null, outgoingJoinAnswer = null, earlyJoinAnswer = null) }
        val r = attempt { core.askToJoin(nearbyId, n) } ?: return null
        _ui.update { if (it.earlyJoinAnswer == r.id) it.copy(outgoingJoin = r) else it.copy(outgoingJoin = r, outgoingJoinAnswer = null) }
        return r
    }

    /** Withdraws the request (if still waiting) and closes it. */
    fun cancelJoinRequest() {
        val r = _ui.value.outgoingJoin ?: return
        val waiting = _ui.value.outgoingJoinAnswer == null
        _ui.update { it.copy(outgoingJoin = null, outgoingJoinAnswer = null) }
        if (waiting) action { core.cancelJoinRequest(r.id) }
    }

    /** Accept (they join as a new teammate) or decline the request on screen. */
    fun answerJoinRequest(accept: Boolean) {
        val r = _ui.value.incomingJoin ?: return
        action {
            try {
                core.answerJoinRequest(r.id, accept)
            } finally {
                _ui.update { if (it.incomingJoin?.id == r.id) it.copy(incomingJoin = null) else it }
            }
            if (accept) reload()
        }
    }

    companion object {
        /** One of my own devices (no person id counts as mine); a teammate's go only with "Remove <person>". */
        fun isMine(d: DeviceInfo, g: GroupState?): Boolean {
            val me = g?.myPersonId ?: ""
            return (d.personId ?: me) == me
        }

        /** What the asking screen says when the answer came (as on Apple). */
        fun joinOutcomeText(o: InviteOutcome, model: String): String = when (o) {
            InviteOutcome.JOINED -> CoreText.f("You joined the shared group on %@", model)
            InviteOutcome.DECLINED -> CoreText.f("%@ said no this time", model)
            InviteOutcome.BUSY -> CoreText.f("%@ is answering someone else. Try again in a moment.", model)
            InviteOutcome.ALREADY_MEMBER -> CoreText.l("You're already in this group")
            InviteOutcome.NO_ANSWER -> CoreText.f("No answer from %@. Make sure FaveShare is open on it, then try again.", model)
            InviteOutcome.FAILED -> CoreText.f("Couldn't join through %@. Try again.", model)
        }
    }
}

/** Sync status line and the platform hooks that feed the core (network monitor, lifecycle). */
class SyncState(core: FaveCore, scope: CoroutineScope) : StateHolder(core, scope) {
    private val _status = MutableStateFlow<SyncStatus?>(null)
    val status: StateFlow<SyncStatus?> = _status.asStateFlow()

    init {
        reloadOn({ it == CoreEvent.SyncStatusChanged || it == CoreEvent.MembersChanged }) { reload() }
    }

    suspend fun reload() { _status.value = core.syncStatus() }

    /** From the platform network monitor (Wi-Fi / Ethernet). */
    fun networkChanged(allowed: Boolean) = action { core.setNetworkAllowed(allowed) }
    /** Android lifecycle (ProcessLifecycleOwner); Windows is always foreground. */
    fun foregroundChanged(foreground: Boolean) = action { core.setForeground(foreground) }
    fun syncNow() = action { core.syncNow() }
    /** DNS-SD browse results. */
    fun peersChanged(endpoints: List<PeerEndpoint>) = action { core.peersChanged(endpoints) }
}

/** Settings with the core's defaults, edited by transform; storage report and cleanup. */
class SettingsState(core: FaveCore, scope: CoroutineScope) : StateHolder(core, scope) {
    private val _settings = MutableStateFlow<Settings?>(null)
    val settings: StateFlow<Settings?> = _settings.asStateFlow()
    private val _storage = MutableStateFlow<StorageReport?>(null)
    val storage: StateFlow<StorageReport?> = _storage.asStateFlow()

    init {
        reloadOn({ false }) { reload() }
    }

    suspend fun reload() { _settings.value = core.settings() }

    /** Applies [change] to the current settings and saves them; the shown value follows the core. */
    fun update(change: (Settings) -> Settings) = action {
        val next = change(_settings.value ?: core.settings())
        core.updateSettings(next)
        _settings.value = core.settings()
    }

    fun loadStorage() = action { _storage.value = core.storageReport() }
    fun runMaintenance() = action { core.runMaintenance(); _storage.value = core.storageReport() }

    companion object {
        /** The choices the Apple apps offer. */
        val retentionChoices = listOf(1, 7, 30, 90, 0)
        val cacheLimitChoicesMB = listOf(200, 500, 1024, 2048)
        val autoDownloadChoicesMB = listOf(5, 20, 100, -1)
    }
}

/**
 * Onboarding: "Add my device" / "Invite to shared group" (nearby invitations), "Ask to join" a
 * shared group nearby, or "This is my first device" (create a group: an optional person name;
 * no password to pick, the core gets a random one nobody needs). Mirrors the Apple onboarding.
 */
class OnboardingState(core: FaveCore, scope: CoroutineScope) : StateHolder(core, scope) {
    enum class Step { WELCOME, CREATE, ADD_MINE, INVITE, ASK_TO_JOIN, WORKING, DONE }

    data class Ui(val step: Step = Step.WELCOME, val created: Boolean = false)

    private val _ui = MutableStateFlow(Ui())
    val ui: StateFlow<Ui> = _ui.asStateFlow()

    private fun go(step: Step) = _ui.update { it.copy(step = step) }

    fun startCreate() = go(Step.CREATE)
    fun startAddMine() = go(Step.ADD_MINE)
    fun startInvite() = go(Step.INVITE)
    fun startAskToJoin() = go(Step.ASK_TO_JOIN)

    /** Back one step (system back on Android). */
    fun back() = _ui.update {
        it.copy(step = when (it.step) {
            Step.CREATE, Step.ADD_MINE, Step.INVITE, Step.ASK_TO_JOIN -> Step.WELCOME
            else -> it.step
        })
    }

    /** Creates the group with a random internal password; DONE on success, stays on CREATE with [error] otherwise. */
    suspend fun create(personName: String?) {
        clearError()
        go(Step.WORKING)
        val ok = attempt { core.createGroup(GroupSecret.random(), personName?.trim()?.takeIf { it.isNotEmpty() }) } != null
        _ui.update { it.copy(step = if (ok) Step.DONE else Step.CREATE, created = ok) }
    }

    /** An invitation was accepted or a join request answered with Joined: onboarding is over. */
    fun joined() = _ui.update { it.copy(step = Step.DONE, created = false) }
}

/**
 * Subscription gating (design D12), the Kotlin side of `Subscription.swift`: unsubscribed =
 * view and share only; adding and sync need [allowsPaidFeatures]. The store is behind
 * [Billing] (Google Play Billing on Android: TODO android agent). Windows and unlocked debug
 * builds pass `alwaysUnlocked = true` and never ask a store.
 */
class SubscriptionState(val alwaysUnlocked: Boolean, forced: State? = null, private val billing: Billing? = null,
                        /** Store reviewer access (Android Play builds); null elsewhere. */ val review: ReviewUnlock? = null) {
    sealed interface State {
        data object Checking : State
        data class Active(val expiresAtMs: Long?, val inTrial: Boolean) : State
        data object Inactive : State
        /** Unlocked by a store review code until [untilMs] (end of the built-in day, UTC). */
        data class Review(val untilMs: Long) : State
    }

    /** The store, as the app sees it. No server: the store library's purchase state is trusted. */
    interface Billing {
        /** The current entitlement for [MONTHLY_ID]. */
        suspend fun entitlement(): State
        /** Emits when purchases change (bought, renewed, refunded). */
        fun updates(): Flow<Unit>
        suspend fun restore()
    }

    companion object {
        const val MONTHLY_ID = "com.localpocket.faveshare.monthly"
        const val PRIVACY_URL = "https://faveshare.wiseengage.ai/privacy.html"

        /** `LP_SUBSCRIPTION=active|trial|inactive` (tests, screenshots); anything else = null. */
        fun forcedState(value: String?): State? = when (value?.lowercase()) {
            "active" -> State.Active(null, false)
            "trial" -> State.Active(null, true)
            "inactive" -> State.Inactive
            else -> null
        }
    }

    private val forcedFixed = forced != null
    private val _state = MutableStateFlow(forced ?: if (alwaysUnlocked) State.Active(null, false) else State.Checking)
    val state: StateFlow<State> = _state.asStateFlow()
    private var started = forcedFixed

    /** True while checking (no flash of the paywall) and when active; false only when known inactive. */
    val allowsPaidFeatures: Boolean get() = alwaysUnlocked || when (_state.value) {
        State.Inactive -> false
        // Re-checked every time: after the review date the paid features lock until refresh() asks the store.
        is State.Review -> review?.activeUntilMs() != null
        else -> true
    }

    val isInTrial: Boolean get() = (_state.value as? State.Active)?.inTrial == true

    fun start(scope: CoroutineScope) {
        if (started || alwaysUnlocked) return
        started = true
        val b = billing ?: run { _state.value = review?.activeUntilMs()?.let { State.Review(it) } ?: State.Inactive; return }
        scope.launch { b.updates().collect { refresh() } }
        scope.launch { refresh() }
    }

    suspend fun refresh() {
        if (alwaysUnlocked || forcedFixed) return
        val store = billing?.entitlement() ?: State.Inactive
        _state.value = if (store is State.Active) store else review?.activeUntilMs()?.let { State.Review(it) } ?: store
    }

    /** Checks a review code; on success the state becomes [State.Review] at once. */
    suspend fun submitReviewCode(input: String): ReviewUnlock.Result {
        val r = review?.submit(input) ?: ReviewUnlock.Result.Unavailable
        if (r is ReviewUnlock.Result.Unlocked && !forcedFixed && !alwaysUnlocked) refresh()
        return r
    }

    suspend fun restore() {
        billing?.restore()
        refresh()
    }
}

/**
 * Every state holder for one core, wired to one [SubscriptionState] — what an app creates at
 * start (Android: in an Application-scoped holder; Windows: in main()).
 */
class FaveAppState(val core: FaveCore, scope: CoroutineScope, val subscription: SubscriptionState) {
    private val paid: () -> Boolean = { subscription.allowsPaidFeatures }
    val favorites = FavoritesState(core, scope, canAdd = paid)
    val collections = CollectionsState(core, scope)
    val trash = TrashState(core, scope)
    val history = HistoryState(core, scope, canAdd = paid)
    val devices = DevicesState(core, scope)
    val sync = SyncState(core, scope)
    val settings = SettingsState(core, scope)
    val onboarding = OnboardingState(core, scope)
}
