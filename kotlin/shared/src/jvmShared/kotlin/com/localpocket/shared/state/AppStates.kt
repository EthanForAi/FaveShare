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
 */
class HistoryState(
    core: FaveCore,
    scope: CoroutineScope,
    private val searchDebounceMs: Long = 250,
    private val canAdd: () -> Boolean = { true },
) : StateHolder(core, scope) {
    data class Ui(val search: String = "", val clips: List<HistoryClip> = emptyList(), val loaded: Boolean = false)

    private val _ui = MutableStateFlow(Ui())
    val ui: StateFlow<Ui> = _ui.asStateFlow()

    private val _notice = MutableStateFlow<String?>(null)
    /** "Saved to Favorites" / "Saved. Also in “X”." after starring a clip. */
    val notice: StateFlow<String?> = _notice.asStateFlow()

    private val _paywall = MutableStateFlow(false)
    val paywallRequested: StateFlow<Boolean> = _paywall.asStateFlow()

    private var searchJob: Job? = null

    init {
        reloadOn({ it == CoreEvent.HistoryChanged }) { reload() }
    }

    suspend fun reload() {
        val q = _ui.value.search
        val clips = core.history(q.trim())
        _ui.update { if (it.search != q) it else it.copy(clips = clips, loaded = true) }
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

    fun clearNotice() { _notice.value = null }
    fun dismissPaywall() { _paywall.value = false }
}

/**
 * Devices screen: people and their devices (status lines from MemberStatusCode), sync status,
 * nearby devices and invitations, and the member / password actions. Reloads on
 * MembersChanged, SyncStatusChanged and NearbyChanged; tracks invitation events.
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
        val removedFromGroup: Boolean = false,
    )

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
        _ui.update { it.copy(group = g, people = g.people, sync = s, nearby = n, incoming = inv ?: it.incoming?.takeIf { false }, removedFromGroup = g.removedFromGroup) }
    }

    fun renameThisDevice(name: String) = action { core.renameThisDevice(name) }
    fun setPersonName(name: String) = action { core.setPersonName(name) }
    fun removeMember(deviceId: String) = action { core.removeMember(deviceId) }
    fun removePerson(personId: String) = action { core.removePerson(personId) }
    fun changePassword(newPassword: String) = action { core.changePassword(newPassword) }
    suspend fun revealPassword(): String? = attempt { core.revealPassword() }
    fun leaveGroup() = action { core.leaveGroup() }
    fun leaveSharedGroup() = action { core.leaveSharedGroup() }
    suspend fun newDeviceCode(): String? = attempt { core.newDeviceCode() }
    suspend fun newInvite(myDevice: Boolean): Invite? = attempt { core.newInvite(myDevice) }
    fun addPeer(host: String, port: Int) = action { core.addPeer(host, port) }

    /** Invites a nearby device; the answer arrives in [Ui.outgoingAnswer]. */
    suspend fun invite(nearbyId: String, mine: Boolean): OutgoingInvite? {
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
        val retentionChoices = listOf(7, 30, 90, 0)
        val cacheLimitChoicesMB = listOf(200, 500, 1024, 2048)
        val autoDownloadChoicesMB = listOf(5, 20, 100, -1)
    }
}

/**
 * Onboarding: create a group (password ≥ 10, optional person name) or join one (pick a device
 * or scan / type an invite, then the password, then "I'm new to this team" with a name or "Add
 * my device" with the code the other device shows). Mirrors the Apple onboarding steps.
 */
class OnboardingState(core: FaveCore, scope: CoroutineScope) : StateHolder(core, scope) {
    enum class Step { WELCOME, CREATE, PICK_DEVICE, PASSWORD, WHO, DEVICE_CODE, INVITE_NAME, WORKING, DONE }

    data class Ui(
        val step: Step = Step.WELCOME,
        val endpoint: PeerEndpoint? = null,
        val invite: ScannedInvite? = null,
        val password: String = "",
        val attemptsLeft: Int? = null,
        /** Seconds to wait after too many wrong passwords. */
        val retryAfterSeconds: Int? = null,
    )

    private val _ui = MutableStateFlow(Ui())
    val ui: StateFlow<Ui> = _ui.asStateFlow()

    private fun go(step: Step) = _ui.update { it.copy(step = step) }

    fun startCreate() = go(Step.CREATE)
    fun startJoin() = go(Step.PICK_DEVICE)

    /** Back one step (system back on Android). */
    fun back() = _ui.update {
        it.copy(step = when (it.step) {
            Step.CREATE, Step.PICK_DEVICE -> Step.WELCOME
            Step.PASSWORD, Step.INVITE_NAME -> Step.PICK_DEVICE
            Step.WHO -> Step.PASSWORD
            Step.DEVICE_CODE -> Step.WHO
            else -> it.step
        })
    }

    /** Creates the group; DONE on success, stays on CREATE with [error] otherwise. */
    suspend fun create(password: String, personName: String?) {
        if (password.length < 10) { fail(CoreText.l("Use at least 10 characters.")); return }
        clearError()
        go(Step.WORKING)
        val ok = attempt { core.createGroup(password, personName?.takeIf { it.isNotBlank() }) } != null
        go(if (ok) Step.DONE else Step.CREATE)
    }

    /** A device from the nearby list or typed by address. */
    fun pickDevice(endpoint: PeerEndpoint) = _ui.update { it.copy(endpoint = endpoint, invite = null, step = Step.PASSWORD) }

    /** A scanned or typed invite link: joins without the password. False when the link is not an invite. */
    fun useInvite(link: String): Boolean {
        val inv = ScannedInvite.parse(link.trim()) ?: run { fail(CoreText.l("That isn't a FaveShare code.")); return false }
        clearError()
        _ui.update { it.copy(invite = inv, endpoint = inv.endpoint, step = if (inv.myDevice) Step.WORKING else Step.INVITE_NAME) }
        if (inv.myDevice) scope.launch { joinWithInvite(null) }
        return true
    }

    suspend fun joinWithInvite(name: String?) {
        val inv = _ui.value.invite ?: return
        go(Step.WORKING)
        val ok = attempt { core.joinWithInvite(inv.endpoint, inv.code, name?.takeIf { it.isNotBlank() }) } != null
        go(if (ok) Step.DONE else if (inv.myDevice) Step.PICK_DEVICE else Step.INVITE_NAME)
    }

    fun enterPassword(password: String) {
        _ui.update { it.copy(password = password, step = Step.WHO) }
    }

    fun chooseMyDevice() = go(Step.DEVICE_CODE)

    /** "I'm new to this team" with my name. */
    suspend fun joinAsNewPerson(name: String?) = join(JoinAs.NewPerson(name?.takeIf { it.isNotBlank() }), Step.WHO)

    /** "Add my device" with the code my other device shows. */
    suspend fun joinAsMyDevice(code: String) = join(JoinAs.MyDevice(code.trim()), Step.DEVICE_CODE)

    private suspend fun join(joinAs: JoinAs, from: Step) {
        val ep = _ui.value.endpoint ?: return
        clearError()
        go(Step.WORKING)
        try {
            core.join(ep, _ui.value.password, joinAs)
            _ui.update { it.copy(step = Step.DONE, attemptsLeft = null, retryAfterSeconds = null) }
        } catch (e: CoreError.WrongPassword) {
            fail(e.message)
            _ui.update { it.copy(step = Step.PASSWORD, attemptsLeft = e.attemptsLeft) }
        } catch (e: CoreError.TooManyAttempts) {
            fail(e.message)
            _ui.update { it.copy(step = Step.PASSWORD, retryAfterSeconds = e.retryAfterSeconds) }
        } catch (e: CoreError.WrongDeviceCode) {
            fail(e.message)
            go(Step.DEVICE_CODE)
        } catch (e: CoreError) {
            fail(e.message)
            go(from)
        }
    }
}

/**
 * Subscription gating (design D12), the Kotlin side of `Subscription.swift`: unsubscribed =
 * view and share only; adding and sync need [allowsPaidFeatures]. The store is behind
 * [Billing] (Google Play Billing on Android: TODO android agent). Windows and unlocked debug
 * builds pass `alwaysUnlocked = true` and never ask a store.
 */
class SubscriptionState(val alwaysUnlocked: Boolean, forced: State? = null, private val billing: Billing? = null) {
    sealed interface State {
        data object Checking : State
        data class Active(val expiresAtMs: Long?, val inTrial: Boolean) : State
        data object Inactive : State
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
    val allowsPaidFeatures: Boolean get() = alwaysUnlocked || _state.value != State.Inactive

    val isInTrial: Boolean get() = (_state.value as? State.Active)?.inTrial == true

    fun start(scope: CoroutineScope) {
        if (started || alwaysUnlocked) return
        started = true
        val b = billing ?: run { _state.value = State.Inactive; return }
        scope.launch { b.updates().collect { refresh() } }
        scope.launch { refresh() }
    }

    suspend fun refresh() {
        if (alwaysUnlocked || forcedFixed) return
        _state.value = billing?.entitlement() ?: State.Inactive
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
