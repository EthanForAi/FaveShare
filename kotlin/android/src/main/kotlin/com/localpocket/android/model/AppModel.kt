package com.localpocket.android.model

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.localpocket.android.l10n.t
import com.localpocket.android.l10n.tf
import com.localpocket.android.platform.PastedContent
import com.localpocket.android.platform.SyncControl
import com.localpocket.core.*
import com.localpocket.core.ActivityLog
import com.localpocket.shared.state.FaveAppState
import com.localpocket.shared.state.SentItems
import com.localpocket.shared.state.SubscriptionState
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.withLock

enum class AppTab { FAVORITES, HISTORY, DEVICES, SETTINGS }

/** Where onboarding starts. */
enum class OnboardingEntry { WELCOME, REMOVED }

enum class ToastTone { OK, SUN, WARN, ERROR, INFO, MUTED }

/** A short message at the top of the screen, optionally with an action ("Undo"). */
data class Toast(val message: String, val tone: ToastTone = ToastTone.OK, val actionTitle: String? = null, val action: (() -> Unit)? = null) {
    val id: Long = next++

    private companion object { var next = 1L }
}

/** The "Ask to join" request this phone sent, while it waits and once it was answered. `model`: what the Nearby list called the device. */
data class OutgoingJoin(val request: OutgoingJoinRequest, val model: String, val outcome: InviteOutcome? = null) {
    val id: ULong get() = request.id
}

/** The invitation this phone sent, while it waits and once it was answered. */
data class Outgoing(val invite: OutgoingInvite, val model: String, val mine: Boolean = false, val outcome: InviteOutcome? = null, val answeredName: String? = null)

/**
 * App-wide state (port of the iPhone AppModel). The UI holds no business rules: it observes the
 * core through events and sends commands. Compose snapshot state, so screens recompose on change;
 * usable without a composition in JVM tests.
 */
class AppModel(
    val core: FaveCore,
    val scope: CoroutineScope,
    val sync: SyncControl,
    val subscription: SubscriptionState,
    /** Clipboard on open (Android: only while visible); null in tests. */
    private val readClipboardIfChanged: ((skipSensitive: Boolean) -> PastedContent?)? = null,
    /** After a clip with a file was recorded: make its small preview (thumbnail ≤ 24 KB). */
    private val attachClipThumbnail: (suspend (String) -> Unit)? = null,
    /** After an import: make thumbnails for new files. */
    val afterImport: () -> Unit = {},
    /** This phone's model ("Pixel 9"): the name it gets when its own name is blank or "Android". */
    private val modelName: String = "Android",
    private val toastMs: Long = 2600,
    /**
     * "Send to …" arrivals: puts the plan on the clipboard through the same path as History's Copy
     * (marked as our own write, so the next open does not record it again). True if written.
     */
    private val writeSentToClipboard: (suspend (SentItems.Plan) -> Boolean)? = null,
    /** Clock for the desktop-clip window (tests move it). */
    private val now: () -> Long = System::currentTimeMillis,
    private val desktopClipWindowMs: Long? = DesktopClipboard.WINDOW_MS,
) {
    val states = FaveAppState(core, scope, subscription)

    var groupState by mutableStateOf<GroupState?>(null)
    var syncStatus by mutableStateOf(SyncStatus(SyncPhase.IDLE, 0, 0, 0))
    var settings by mutableStateOf(Settings())
    var collections by mutableStateOf<List<CollectionInfo>>(emptyList())
    var counts by mutableStateOf<LibraryCounts?>(null)
    var libraryVersion by mutableIntStateOf(0)
    var historyVersion by mutableIntStateOf(0)
    /** favoriteId → 0…1 while downloading. */
    val transfers = mutableStateMapOf<String, Double>()
    val pausedTransfers = mutableStateMapOf<String, TransferPauseReason>()
    private val requestedDownloads = HashSet<String>()
    val arrived = mutableStateListOf<String>()
    var toast by mutableStateOf<Toast?>(null)
    /** Set to open the "Add my device" sheet on the Devices tab (from a toast). */
    var addMineRequested by mutableStateOf(false)
    private var tabState by mutableStateOf(AppTab.FAVORITES)
    var tab: AppTab
        get() = tabState
        set(v) { if (v != tabState) ActivityLog.screen("tab ${v.name.lowercase()}"); tabState = v }
    /** Detail screens on the Favorites stack (favorite ids). */
    val favoritesPath = mutableStateListOf<String>()
    private var addSheetState by mutableStateOf(false)
    var showAddSheet: Boolean
        get() = addSheetState
        set(v) { if (v && !addSheetState) ActivityLog.screen("Add sheet"); addSheetState = v }
    private var onboardingState by mutableStateOf<OnboardingEntry?>(null)
    var onboarding: OnboardingEntry?
        get() = onboardingState
        set(v) { if (v != onboardingState) ActivityLog.screen(if (v == null) "onboarding closed" else "onboarding ${v.name.lowercase()}"); onboardingState = v }
    var nearby by mutableStateOf<List<NearbyDevice>>(emptyList())
    var incomingInvite by mutableStateOf<IncomingInvite?>(null)
    var outgoing by mutableStateOf<Outgoing?>(null)
    /** Someone nearby asks to join this phone's shared group (a sheet over everything). */
    var incomingJoin by mutableStateOf<IncomingJoinRequest?>(null)
    /** The "Ask to join" request this phone sent. */
    var outgoingJoin by mutableStateOf<OutgoingJoin?>(null)
    var started by mutableStateOf(false)

    val networkAllowed: Boolean get() = sync.networkAllowed.value

    private var startJob: Job? = null

    /** True when paid features may be used: always on Android, which is free (design D12, no paywall). */
    fun requirePaid(): Boolean = subscription.allowsPaidFeatures

    // Lifecycle

    /** First launch work; safe to call more than once (every caller waits for the first run). */
    suspend fun start(forceOnboarding: Boolean = false) {
        val j = startJob ?: scope.launch { performStart(forceOnboarding) }.also { startJob = it }
        j.join()
    }

    private suspend fun performStart(forceOnboarding: Boolean) {
        scope.launch(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) { core.events().collect { handle(it) } }
        reloadAll()
        if (forceOnboarding || groupState?.hasGroup == false) onboarding = OnboardingEntry.WELCOME
        if (groupState?.removedFromGroup == true) onboarding = OnboardingEntry.REMOVED
        started = true
    }

    /** The app became visible (also right after launch). */
    suspend fun didBecomeActive() {
        ActivityLog.info("life", "became active")
        start()
        if (onboarding == null) {
            // First, before invites and nearby: what was just copied on my computer should be ready to paste as soon
            // as possible. My own copy first: the core keeps it if it is newer than the computer's.
            checkClipboardOnOpen()
            armDesktopClip()
        }
        if (incomingInvite == null) incomingInvite = core.pendingInvite()
        if (incomingJoin == null) incomingJoin = runCatching { core.pendingJoinRequest() }.getOrNull()
        reloadNearby()
    }

    /** The app went to the background: a clip still downloading is left for the next open. */
    fun didEnterBackground() { desktopArmedUntil = 0 }

    // Desktop clip → this phone's clipboard (the core decides which clip and whether it was applied)

    private var desktopArmedUntil = 0L
    private val desktopLock = kotlinx.coroutines.sync.Mutex()
    private var desktopDownloadingShown: String? = null

    /** True while a clip copied on my computer may still be put on the clipboard (while the app is open). */
    val desktopClipArmed: Boolean get() = now() < desktopArmedUntil

    /** On open: try now, then on every History change while the app is open (or for the test window). */
    suspend fun armDesktopClip() {
        if (writeSentToClipboard == null) return
        desktopArmedUntil = desktopClipWindowMs?.let { now() + it } ?: Long.MAX_VALUE
        desktopDownloadingShown = null
        applyDesktopClip()
    }

    /** Asks the core and writes the clipboard; again on every History change while armed. */
    suspend fun applyDesktopClip() = desktopLock.withLock {
        if (!desktopClipArmed || onboarding != null) return@withLock
        val writer = writeSentToClipboard ?: return@withLock
        val d = try { core.desktopClipForClipboard() } catch (e: CoreError) { ActivityLog.warn("clip", "desktop clip: ${e.message}"); null } ?: return@withLock
        ActivityLog.info("clip", "desktop clip ${DesktopClipboard.logDescription(d)}")
        val from = d.clip.fromDevice ?: t("your computer")
        when (d.action) {
            DesktopClipAction.Downloading -> if (desktopDownloadingShown != d.clip.id) {
                desktopDownloadingShown = d.clip.id
                show(tf("Getting what you copied on %@…", from), ToastTone.SUN)
            }
            DesktopClipAction.TooBig -> {
                show(tf("What you copied on %@ is too big to get automatically. Download it in History.", from), ToastTone.WARN)
                markDesktopApplied(d.clip.id)
            }
            else -> {
                val plan = DesktopClipboard.plan(core, d)
                val ok = plan != null && runCatching { writer(plan) }.getOrDefault(false)
                ActivityLog.info("clip", "desktop clip ${d.clip.id.take(8)} → ${if (ok) "written" else "not written"}")
                if (ok) {
                    markDesktopApplied(d.clip.id)
                    show(SentItems.toast(listOf(d.clip), 1, from, true, { t(it) }, { k, a -> tf(k, *a) }), ToastTone.SUN)
                }
            }
        }
    }

    /** Stays armed: the next copy on the computer lands too (the core never repeats this one). */
    private suspend fun markDesktopApplied(id: String) {
        try { core.markDesktopClipApplied(id) } catch (e: CoreError) { ActivityLog.warn("clip", "desktop clip mark applied: ${e.message}") }
    }

    // Events

    fun handle(e: CoreEvent) {
        when (e) {
            CoreEvent.LibraryChanged -> { libraryVersion++; scope.launch { reloadCollections(); reloadCounts() } }
            CoreEvent.HistoryChanged -> { historyVersion++; if (desktopClipArmed) scope.launch { applyDesktopClip() } }
            CoreEvent.MembersChanged -> scope.launch { reloadGroup() }
            CoreEvent.SyncStatusChanged -> scope.launch { syncStatus = core.syncStatus() }
            is CoreEvent.SentItemsArrived -> scope.launch { sentArrived(e) }
            // An address entered by hand reached a device of another group (it never syncs from
            // there). The action opens "Add my device" on the Devices tab.
            is CoreEvent.PeerInOtherGroup -> show(tf("The device at %@ is in another group. Add it with Add my device.", e.host),
                ToastTone.WARN, t("Add my device")) {
                ActivityLog.ui("Tapped Add my device (device in another group)")
                tab = AppTab.DEVICES
                addMineRequested = true
            }
            is CoreEvent.ItemArrived -> {
                arrived.add(e.id)
                libraryVersion++
                show(tf("“%@” arrived from %@", e.title, e.fromDevice), ToastTone.SUN)
                scope.launch { delay(2200); arrived.remove(e.id) }
            }
            is CoreEvent.TransferProgress -> {
                val fid = e.favoriteId
                if (fid != null && e.total > 0) { transfers[fid] = minOf(1.0, e.done.toDouble() / e.total); pausedTransfers.remove(fid) }
            }
            is CoreEvent.TransferFinished -> {
                // No favorite: a History clip (they download by themselves; the row shows it) or a
                // file this phone sent. Quiet when it worked.
                var requested = false
                e.favoriteId?.let { transfers.remove(it); pausedTransfers.remove(it); requested = requestedDownloads.remove(it) }
                libraryVersion++
                if (requested || !e.ok) {
                    show(if (e.ok) t("Downloaded and checked. Ready offline.") else t("The download didn't finish. It will try again."),
                        if (e.ok) ToastTone.OK else ToastTone.WARN)
                }
            }
            is CoreEvent.TransferPaused -> {
                var requested = e.favoriteId == null
                e.favoriteId?.let { transfers.remove(it); pausedTransfers[it] = e.reason; requested = it in requestedDownloads }
                libraryVersion++
                if (requested) when (val r = e.reason) {
                    is TransferPauseReason.NoSpace -> show(tf("Download paused. Free up %@ on this iPhone.", Fmt.bytes(r.neededBytes)), ToastTone.WARN)
                    TransferPauseReason.NetworkNotAllowed -> show(t("Download paused until you're on Wi-Fi."), ToastTone.WARN)
                    TransferPauseReason.Disconnected -> {}
                }
            }
            is CoreEvent.VersionMismatch -> show(tf("Update FaveShare on %@ to keep syncing.", e.deviceName), ToastTone.WARN)
            CoreEvent.RemovedFromGroup -> scope.launch {
                reloadGroup()
                if (groupState?.removedFromGroup == true) onboarding = OnboardingEntry.REMOVED
            }
            CoreEvent.NearbyChanged -> scope.launch { reloadNearby() }
            is CoreEvent.InviteReceived -> incomingInvite = e.invite
            is CoreEvent.InviteClosed -> if (incomingInvite?.id == e.id) incomingInvite = null
            is CoreEvent.InviteAnswered -> {
                val o = outgoing
                if (o != null && o.invite.id == e.id) {
                    outgoing = o.copy(outcome = e.outcome, answeredName = e.name)
                    if (e.outcome == InviteOutcome.JOINED) {
                        scope.launch { reloadGroup(); reloadNearby() }
                        if (onboarding != null) onboarding = null
                    }
                }
            }
            is CoreEvent.JoinRequestReceived -> incomingJoin = e.request
            is CoreEvent.JoinRequestClosed -> if (incomingJoin?.id == e.id) incomingJoin = null
            is CoreEvent.JoinRequestAnswered -> {
                val o = outgoingJoin
                if (o != null && o.id == e.id) {
                    outgoingJoin = o.copy(outcome = e.outcome)
                    if (e.outcome == InviteOutcome.JOINED) {
                        scope.launch { reloadAll(); reloadNearby() }
                        // Asked from the welcome screen: this phone is in the shared group now.
                        if (onboarding != null) onboarding = null
                    }
                } else if (o == null) earlyJoinAnswer = e.id to e.outcome
            }
        }
    }

    /** An answer that arrived before askToJoin returned (fast "busy" / "declined"). */
    private var earlyJoinAnswer: Pair<ULong, InviteOutcome>? = null

    // Nearby invites

    suspend fun reloadNearby() {
        val list = runCatching { core.nearbyDevices() }.getOrDefault(emptyList())
        if (list != nearby) nearby = list
    }

    suspend fun invite(d: NearbyDevice, mine: Boolean = false) {
        ActivityLog.ui("Invite ${d.id.take(8)} (${if (mine) "Add my device" else "teammate"})")
        if (!requirePaid() || busy) return
        try {
            outgoing = Outgoing(core.invite(d.id, mine), d.model, mine)
        } catch (e: CoreError) { showError(e); reloadNearby() }
    }

    suspend fun cancelOutgoing(shown: Outgoing? = null) {
        val o = shown ?: outgoing
        ActivityLog.ui("Cancel invitation")
        if (o != null && o.outcome == null) runCatching { core.cancelInvite(o.invite.id) }
        if (shown == null || outgoing?.invite?.id == shown.invite.id) outgoing = null
    }

    suspend fun answerInvite(inv: IncomingInvite, accept: Boolean, name: String): Boolean {
        ActivityLog.ui(if (accept) "Accept invitation" else "Decline invitation")
        val n = name.trim()
        return try {
            core.answerInvite(inv.id, accept, n.ifEmpty { null })
            if (incomingInvite?.id == inv.id) incomingInvite = null
            if (!accept) return true
            reloadAll()
            onboarding = null
            tab = AppTab.DEVICES
            show(if (inv.mine) tf("This iPhone is now linked with %@", inv.fromName) else tf("You joined %@'s shared group", inv.personName ?: inv.fromName))
            true
        } catch (e: CoreError) {
            if (incomingInvite?.id == inv.id) incomingInvite = null
            showError(e)
            false
        }
    }

    // Ask to join

    /** Nearby devices whose shared group this phone can ask to join. */
    val joinable: List<NearbyDevice> get() = nearby.filter { it.canAskToJoin }

    /** An invitation or a request is on its way: one at a time. */
    val busy: Boolean get() = outgoing != null || outgoingJoin != null

    /** Ask a nearby member to let this person join its shared group, as [name] (else my name in the team). */
    suspend fun askToJoin(d: NearbyDevice, name: String? = null) {
        ActivityLog.ui("Ask to join ${d.id.take(8)}")
        if (!requirePaid() || busy) return
        val n = name?.trim()?.takeIf { it.isNotEmpty() } ?: groupState?.myPersonName
        earlyJoinAnswer = null
        try {
            val r = core.askToJoin(d.id, n)
            val early = earlyJoinAnswer?.takeIf { it.first == r.id }?.second
            earlyJoinAnswer = null
            outgoingJoin = OutgoingJoin(r, d.model, early)
        } catch (e: CoreError) { showError(e); reloadNearby() }
    }

    /** [shown]: the request the sheet showed (closing the sheet may already have cleared [outgoingJoin]). */
    suspend fun cancelOutgoingJoin(shown: OutgoingJoin? = null) {
        val o = shown ?: outgoingJoin
        ActivityLog.ui("Cancel ask to join")
        if (o != null && o.outcome == null) runCatching { core.cancelJoinRequest(o.id) }
        if (shown == null || outgoingJoin?.id == shown.id) outgoingJoin = null
    }

    /** Accept (they join as a new person) or decline the request on screen. True when handled. */
    suspend fun answerJoinRequest(req: IncomingJoinRequest, accept: Boolean): Boolean {
        ActivityLog.ui(if (accept) "Accept join request" else "Decline join request")
        if (accept && !requirePaid()) return false
        return try {
            core.answerJoinRequest(req.id, accept)
            if (incomingJoin?.id == req.id) incomingJoin = null
            if (accept) { reloadGroup(); show(tf("%@ joined your shared group", req.fromName)) }
            true
        } catch (e: CoreError) {
            if (incomingJoin?.id == req.id) incomingJoin = null
            showError(e)
            false
        }
    }

    /** What the asking screen says when the answer came. */
    fun joinOutcomeText(o: InviteOutcome, model: String): String = when (o) {
        InviteOutcome.JOINED -> tf("You joined the shared group on %@", model)
        InviteOutcome.DECLINED -> tf("%@ said no this time", model)
        InviteOutcome.BUSY -> tf("%@ is answering someone else. Try again in a moment.", model)
        InviteOutcome.ALREADY_MEMBER -> t("You're already in this group")
        InviteOutcome.NO_ANSWER -> tf("No answer from %@. Make sure FaveShare is open on it, then try again.", model)
        InviteOutcome.FAILED -> tf("Couldn't join through %@. Try again.", model)
    }

    /** Creates the group: no password to pick (the core gets a random one nobody needs). Returns an error message, or null. */
    suspend fun createGroup(personName: String?): String? = try {
        ActivityLog.ui("Create group")
        core.createGroup(GroupSecret.random(), personName?.trim()?.takeIf { it.isNotEmpty() })
        reloadGroup()
        null
    } catch (e: CoreError) { (e.message?.takeIf { it.isNotBlank() } ?: t("Something went wrong. Try again.")).also { ActivityLog.shown(it) } }

    fun outcomeText(o: InviteOutcome, name: String, mine: Boolean = false): String = when (o) {
        InviteOutcome.JOINED -> if (mine) tf("%@ is now one of your devices", name) else tf("%@ joined your shared group", name)
        InviteOutcome.DECLINED -> tf("%@ said no this time", name)
        InviteOutcome.BUSY -> tf("%@ is answering another invitation. Try again in a moment.", name)
        InviteOutcome.ALREADY_MEMBER -> tf("%@ is already in your group", name)
        InviteOutcome.NO_ANSWER -> tf("No answer from %@. Make sure FaveShare is open on it, then try again.", name)
        InviteOutcome.FAILED -> tf("%@ couldn't be added. Try again.", name)
    }

    // Reloads

    suspend fun reloadAll() {
        settings = core.settings()
        syncStatus = core.syncStatus()
        reloadGroup()
        reloadCollections()
        reloadCounts()
    }

    suspend fun reloadCounts() { runCatching { core.counts() }.getOrNull()?.let { if (it != counts) counts = it } }

    suspend fun reloadCollections() { runCatching { core.collections() }.getOrNull()?.let { if (it != collections) collections = it } }

    suspend fun reloadGroup() {
        val wasInGroup = groupState?.hasGroup == true
        groupState = runCatching { core.groupState() }.getOrNull()
        syncStatus = core.syncStatus()
        val g = groupState
        if (wasInGroup && g != null && !g.hasGroup && !g.removedFromGroup && onboarding == null) onboarding = OnboardingEntry.WELCOME
        if (g != null && !g.hasGroup && !g.removedFromGroup && onboarding == OnboardingEntry.REMOVED) onboarding = OnboardingEntry.WELCOME
        nameThisDeviceIfGeneric()
    }

    /** Gives the phone its model as name when the name is blank or "Android". Never uses the team name. */
    private suspend fun nameThisDeviceIfGeneric() {
        val g = groupState ?: return
        if (!g.hasGroup) return
        val me = g.members.firstOrNull { it.isThisDevice } ?: return
        val name = DeviceNames.replacementForGeneric(me.name, modelName) ?: return
        runCatching { core.renameThisDevice(name) }
    }

    // Commands

    /** Devices › one of my devices › Remove from group. A teammate's devices go only with "Remove <person>". */
    suspend fun removeDevice(d: DeviceInfo) {
        ActivityLog.ui("Remove device ${d.id.take(8)}")
        if (!isMine(d, groupState)) return
        try { core.removeMember(d.id); show(tf("%@ removed from your sync group", d.name), ToastTone.ERROR) } catch (e: CoreError) { showError(e) }
    }

    /** Devices › "Remove <person>…": every device of a teammate. */
    suspend fun removePerson(p: PersonGroup) {
        ActivityLog.ui("Remove person ${p.id.take(8)}")
        try {
            core.removePerson(p.id)
            reloadGroup()
        } catch (e: CoreError) { showError(e) }
    }

    suspend fun setCollectionTeam(c: CollectionInfo, team: Boolean) {
        ActivityLog.ui("Collection ${c.id.take(8)} set to ${if (team) "Team" else "Only me"}")
        try {
            core.setCollectionTeam(c.id, team)
            reloadCollections()
            show(if (team) tf("“%@” is shared with your team", c.name) else tf("“%@” is Only me now", c.name))
        } catch (e: CoreError) { showError(e) }
    }

    suspend fun renameThisDevice(raw: String) {
        ActivityLog.ui("Rename this device")
        val name = raw.trim()
        if (name.isEmpty()) return
        try { core.renameThisDevice(name); reloadGroup(); show(tf("This iPhone is now “%@”", name)) } catch (e: CoreError) { showError(e) }
    }

    suspend fun createCollection(raw: String): String? {
        ActivityLog.ui("Create collection")
        val name = raw.trim()
        if (name.isEmpty()) return null
        return try {
            val id = core.createCollection(name, null)
            reloadCollections()
            show(tf("Collection “%@” created", name))
            id
        } catch (e: CoreError) { showError(e); null }
    }

    /** Reads the clipboard once when the app opens, only if it changed. */
    suspend fun checkClipboardOnOpen() {
        val read = readClipboardIfChanged ?: return
        if (!settings.checkClipboardOnOpen || !settings.historyEnabled) return
        val c = read(settings.skipConcealed) ?: return
        ActivityLog.info("clip", "clipboard changed on open: ${c.logDescription()}")
        recordClip(c, quiet = true)
    }

    /** From the Paste button. */
    suspend fun recordPasted(c: PastedContent) { ActivityLog.ui("Paste into History: ${c.logDescription()}"); recordClip(c, quiet = false) }

    private suspend fun recordClip(c: PastedContent, quiet: Boolean) {
        try {
            val id = core.recordClip(c.asClip())
            historyVersion++
            ActivityLog.info("clip", if (id != null) "clip recorded ${id.take(8)} ${c.logDescription()}" else "clip skipped (duplicate or History off)")
            if (id != null && c is PastedContent.FileCopy) attachClipThumbnail?.invoke(id)
        } catch (e: CoreError) { if (!quiet) showError(e) else ActivityLog.warn("clip", "record failed: ${e.message}") }
    }

    suspend fun syncNow() {
        ActivityLog.ui("Sync now")
        sync.syncNow()
        syncStatus = core.syncStatus()
    }

    fun updateSettings(change: (Settings) -> Settings) {
        val s = change(settings)
        ActivityLog.settingsDiff(settings, s).forEach { ActivityLog.ui("Setting $it") }
        settings = s
        scope.launch { try { core.updateSettings(s) } catch (e: CoreError) { showError(e) } }
    }

    /** "Saved. On its way to your Mac." with honest wording for offline / no group. */
    fun savedMessage(): String {
        val other = groupState?.members?.firstOrNull { !it.isThisDevice } ?: return t("Saved to Favorites")
        if (!networkAllowed) return tf("Saved. It will reach your %@ on Wi-Fi.", other.name)
        if (!other.online) return tf("Saved. It reaches your %@ when it's nearby.", other.name)
        return tf("Saved. On its way to your %@.", other.name)
    }

    fun otherDeviceName(): String = groupState?.members?.firstOrNull { !it.isThisDevice }?.name ?: t("Mac")

    suspend fun delete(id: String) {
        ActivityLog.ui("Delete ${id.take(8)}")
        try {
            core.delete(listOf(id))
            show(t("Deleted on both devices"), ToastTone.ERROR, t("Undo")) { ActivityLog.ui("Undo delete"); scope.launch { runCatching { core.restore(listOf(id)) } } }
        } catch (e: CoreError) { showError(e) }
    }

    // History → Favorites

    /** History selection mode (long-press a row): the selected clip ids, or null when not selecting. */
    var historySelection by mutableStateOf<Set<String>?>(null)
    /** A Team favorite whose star was turned off: waits for "Remove for everyone" or Cancel. */
    var historyTeamConfirm by mutableStateOf<HistoryClip?>(null)

    fun startHistorySelection(id: String) { historySelection = setOf(id) }
    fun toggleHistorySelected(id: String) {
        val s = historySelection ?: emptySet()
        historySelection = if (id in s) s - id else s + id
    }
    fun exitHistorySelection() { historySelection = null }

    /**
     * The star on a History clip: saves a clip that is not a favorite (paywalled); on a favorite it
     * removes it, at once for Only me, after [historyTeamConfirm] for a Team favorite.
     */
    suspend fun starClip(clip: HistoryClip) {
        if (clip.favorited) {
            if (clip.favoriteTeam) historyTeamConfirm = clip else unfavoriteClip(clip)
            return
        }
        if (clip.sourceMissing) { showError(CoreError.SourceMissing()); return }
        if (!requirePaid()) return
        try {
            val r = core.favoriteFromHistory(clip.id)
            show(r.alreadyIn?.let { tf("Saved. Also in “%@”.", it) } ?: savedMessage(), ToastTone.SUN)
        } catch (e: CoreError) { showError(e) }
    }

    /** The star turned off (not paywalled): the favorite goes to Recently Deleted; Undo restores it. */
    suspend fun unfavoriteClip(clip: HistoryClip) {
        ActivityLog.ui("Unfavorite clip ${clip.id.take(8)}")
        try {
            val fav = core.unfavoriteClip(clip.id) ?: return
            historyVersion++
            show(SaveClipsText.removed, ToastTone.SUN, t("Undo")) {
                ActivityLog.ui("Undo unfavorite")
                scope.launch { runCatching { core.restore(listOf(fav)) } }
            }
        } catch (e: CoreError) { showError(e) }
    }

    /**
     * "Save to collection" for History clips (`collection` null = Unsorted), paywalled like the
     * star; leaves selection mode. [clips] are the rows on screen (for the device a skipped clip is on).
     */
    suspend fun saveClipsTo(ids: List<String>, collection: CollectionInfo?, clips: List<HistoryClip> = emptyList()) {
        if (ids.isEmpty() || !requirePaid()) return
        ActivityLog.ui("Save ${ids.size} clip(s) to a collection")
        val from = ids.firstNotNullOfOrNull { id -> clips.firstOrNull { it.id == id }?.takeIf { it.receivedFile?.downloaded == false }?.fromDevice }
        try {
            val r = core.saveClips(ids, collection?.id)
            val toast = SaveClipsText.toast(r, collection?.name, from)
            historySelection = null
            historyVersion++
            show(toast.text, if (toast.allSaved) ToastTone.SUN else ToastTone.WARN)
        } catch (e: CoreError) { showError(e) }
    }

    /** Moves a favorite to another collection (null = Unsorted) and says where it went. */
    suspend fun moveFavorite(id: String, to: CollectionInfo?) {
        ActivityLog.ui("Move ${id.take(8)} to ${to?.id?.take(8) ?: "Unsorted"}")
        try { core.move(listOf(id), to?.id); show(tf("Moved to “%@”", to?.name ?: t("Unsorted"))) } catch (e: CoreError) { showError(e) }
    }

    suspend fun setPinned(id: String, pinned: Boolean) {
        ActivityLog.ui("${if (pinned) "Pin" else "Unpin"} ${id.take(8)}")
        try { core.setPinned(id, pinned); show(if (pinned) t("Pinned on all your devices") else t("Unpinned"), ToastTone.SUN) } catch (e: CoreError) { showError(e) }
    }

    /** Asks the core for a favorite's file (phone on-demand); progress and the result arrive as events. */
    suspend fun download(id: String) {
        ActivityLog.ui("Download ${id.take(8)}")
        if (!requirePaid()) return
        if (!networkAllowed) { show(t("Downloads wait for Wi-Fi."), ToastTone.WARN); return }
        requestedDownloads.add(id)
        pausedTransfers.remove(id)
        if (id !in transfers) transfers[id] = 0.0
        try {
            val state = core.ensureLocal(id)
            var local = state == AssetLocalState.LOCAL || state == AssetLocalState.NONE
            if (!local) local = runCatching { core.favorite(id).summary.localState == AssetLocalState.LOCAL }.getOrDefault(false)
            if (local) { transfers.remove(id); requestedDownloads.remove(id); libraryVersion++ }
        } catch (e: CoreError) {
            transfers.remove(id); requestedDownloads.remove(id); showError(e)
        }
    }

    suspend fun setKeepOffline(id: String, keep: Boolean, isRemote: Boolean) {
        ActivityLog.ui("Keep offline ${id.take(8)} $keep")
        try {
            core.setKeepOffline(id, keep)
        } catch (e: CoreError.NetworkNotAllowed) {
            show(t("Kept offline. It downloads on Wi-Fi."), ToastTone.WARN); return
        } catch (e: CoreError) { showError(e); return }
        if (keep && isRemote) {
            if (networkAllowed) download(id) else show(t("Kept offline. It downloads on Wi-Fi."), ToastTone.WARN)
        }
        libraryVersion++
    }

    /** Manual address (multicast blocked): remember the device and connect to it. */
    suspend fun connect(endpoint: PeerEndpoint) {
        ActivityLog.ui("Connect to an address")
        try {
            core.addPeer(endpoint.host, endpoint.port)
            core.syncNow()
            show(tf("Connecting to %@:%@…", endpoint.host, endpoint.port.toString()), ToastTone.INFO)
        } catch (e: CoreError) { showError(e) }
    }

    /** Add sheet › Paste / share sheet text → a favorite right away. */
    suspend fun saveFavorite(c: PastedContent, collectionId: String?, message: String = t("Pasted into Favorites")): Boolean {
        ActivityLog.ui("Save to Favorites: ${c.logDescription()}")
        if (!requirePaid()) return false
        return try {
            when (c) {
                is PastedContent.Text -> core.createText(null, c.text, if (TextClassifier.looksLikeCode(c.text)) FavoriteKind.CODE else FavoriteKind.TEXT, collectionId)
                is PastedContent.Link -> core.createText(null, c.url, FavoriteKind.LINK, collectionId)
                is PastedContent.FileCopy -> { core.importFile(c.path, null, collectionId); afterImport() }
            }
            show(message)
            true
        } catch (e: CoreError) { showError(e); false }
    }

    /** Photo picker / files → core import (streamed and hashed by the core). [paths] are temporary copies. */
    suspend fun importFiles(paths: List<String>, collectionId: String?, photos: Boolean): Int {
        ActivityLog.ui("Import ${paths.size} ${if (photos) "photos/videos" else "files"}")
        if (!requirePaid()) return 0
        if (photos) show(if (paths.size == 1) t("Saving in full quality…") else tf("Saving %lld items in full quality…", paths.size), ToastTone.INFO)
        var saved = 0
        for (p in paths) {
            try {
                val r = core.importFile(p, null, collectionId)
                saved++
                r.alreadyIn?.let { show(tf("Already saved in “%@”. Added here too.", it)) }
            } catch (e: CoreError) { showError(e) }
        }
        if (saved > 0) {
            afterImport()
            if (photos) show(if (saved == 1) t("Photo saved in full quality") else tf("%lld items saved in full quality", saved))
            else show(savedMessage())
        }
        return saved
    }

    suspend fun finishOnboarding() {
        ActivityLog.ui("Finish onboarding")
        onboarding = null
        tab = AppTab.FAVORITES
        favoritesPath.clear()
        reloadAll()
        libraryVersion++
        sync.refreshAdvertisement()
        syncNow()
    }

    /** protocol-send §8: History refreshed; the items on the clipboard when the setting is on; a toast either way. */
    suspend fun sentArrived(e: CoreEvent.SentItemsArrived) {
        historyVersion++
        ActivityLog.info("send", "${e.clipIds.size} sent items arrived")
        val on = runCatching { core.settings() }.getOrDefault(settings).sentToClipboard
        val clips = SentItems.load(core, e.clipIds)
        val writer = writeSentToClipboard
        val copied = on && writer != null && clips.isNotEmpty() && runCatching { writer(SentItems.plan(core, clips)) }.getOrDefault(false)
        show(SentItems.toast(clips, e.clipIds.size, e.fromName, copied, { t(it) }, { k, a -> tf(k, *a) }), ToastTone.SUN)
    }

    // Toasts

    fun show(message: String, tone: ToastTone = ToastTone.OK, actionTitle: String? = null, action: (() -> Unit)? = null) {
        if (tone == ToastTone.ERROR || tone == ToastTone.WARN) ActivityLog.shown(message)
        val t = Toast(message, tone, actionTitle, action)
        toast = t
        scope.launch {
            delay(if (actionTitle == null) toastMs else toastMs * 45 / 26)
            if (toast?.id == t.id) toast = null
        }
    }

    fun showError(e: Throwable) = show(e.message?.takeIf { it.isNotBlank() } ?: t("Something went wrong. Try again."), ToastTone.ERROR)

    companion object {
        /** One of my own devices (no person id counts as mine). A teammate's devices go only with "Remove <person>". */
        fun isMine(d: DeviceInfo, g: GroupState?): Boolean {
            val me = g?.myPersonId ?: ""
            return (d.personId ?: me) == me
        }
    }
}
