package com.localpocket.windows.model

import com.localpocket.core.ActivityLog
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.localpocket.core.CoreError
import com.localpocket.core.DeviceInfo
import com.localpocket.core.DeviceKind
import com.localpocket.core.DiscoveryInfo
import com.localpocket.core.FaveCore
import com.localpocket.core.GroupState
import com.localpocket.core.IncomingInvite
import com.localpocket.core.InviteOutcome
import com.localpocket.core.GroupSecret
import com.localpocket.core.IncomingJoinRequest
import com.localpocket.core.OutgoingJoinRequest
import com.localpocket.core.NearbyDevice
import com.localpocket.core.OutgoingInvite
import com.localpocket.core.PeerEndpoint
import com.localpocket.core.PersonGroup
import com.localpocket.windows.f
import com.localpocket.windows.platform.SyncCoordinator
import com.localpocket.windows.platform.lanAddress
import com.localpocket.windows.t

/** "192.168.1.20:52011" → host and port. */
object LocalAddress {
    data class HostPort(val host: String, val port: Int)

    fun parse(s: String): HostPort? {
        val t = s.trim().removePrefix("http://").removePrefix("https://").trimEnd('/')
        if (t.isEmpty()) return null
        val host: String
        val portText: String
        if (t.startsWith("[")) {
            host = t.substringAfter('[').substringBefore(']')
            portText = t.substringAfter("]:", "")
        } else {
            if (t.count { it == ':' } != 1) return null
            host = t.substringBefore(':'); portText = t.substringAfter(':')
        }
        val port = portText.toIntOrNull()?.takeIf { it in 1..65535 } ?: return null
        if (host.isBlank() || host.any { it.isWhitespace() }) return null
        return HostPort(host, port)
    }

    fun ipv4(): String? = lanAddress()?.hostAddress
    fun hostName(): String? = runCatching { java.net.InetAddress.getLocalHost().hostName }.getOrNull()
}

/**
 * Devices screen and onboarding (the Mac's DevicesModel). Devices join only through invitations
 * ("Add my device", "Invite to shared group") and "Ask to join"; nobody types or sees the group
 * password (the core gets a random one). A teammate's devices are removed only as a whole person.
 */
class DevicesModel(private val core: FaveCore, private val toasts: Toasts) {
    var requirePaid: () -> Boolean = { true }
    var sync: SyncCoordinator? = null

    var group by mutableStateOf(GroupState(false, emptyList(), false, false)); private set
    var discovery by mutableStateOf<DiscoveryInfo?>(null); private set
    var versionMismatchDevice by mutableStateOf<String?>(null)
    var memberToRemove by mutableStateOf<DeviceInfo?>(null)
    var startingNewGroup by mutableStateOf(false)
    /** The step after "Create group" (get FaveShare on the other device), until it is closed or another device is linked. */
    var showsGetOther by mutableStateOf(false); private set
    var invitable by mutableStateOf<List<NearbyDevice>>(emptyList()); private set
    var incomingInvite by mutableStateOf<IncomingInvite?>(null)
    var outgoing by mutableStateOf<Outgoing?>(null)
    /** Someone nearby asks to join this PC's shared group (a sheet on the main window). */
    var incomingJoin by mutableStateOf<IncomingJoinRequest?>(null)
    /** The "Ask to join" request this PC sent, while it waits and once it was answered. */
    var outgoingJoin by mutableStateOf<OutgoingJoin?>(null)
    var personToRemove by mutableStateOf<PersonGroup?>(null)
    /** "Stop syncing this PC?" / "Leave the shared group?" confirmations. */
    var confirmLeave by mutableStateOf(false)
    var confirmLeaveShared by mutableStateOf(false)
    /** Addresses for the "enter this PC's address" fallback (overridable in tests). */
    var addressProvider: () -> List<String> = { listOfNotNull(LocalAddress.hostName(), LocalAddress.ipv4()).distinct() }

    data class OutgoingJoin(val request: OutgoingJoinRequest, val model: String, val outcome: InviteOutcome? = null) {
        val id: ULong get() = request.id
    }

    data class Outgoing(val invite: OutgoingInvite, val model: String, val mine: Boolean = false, val outcome: InviteOutcome? = null, val answeredName: String? = null)

    val thisDevice: DeviceInfo? get() = group.members.firstOrNull { it.isThisDevice }
    val showsStartScreen: Boolean get() = !group.hasGroup || group.removedFromGroup || startingNewGroup
    val others: List<DeviceInfo> get() = group.members.filter { !it.isThisDevice }

    companion object {
        fun joinNames(names: List<String>): String = when (names.size) {
            0 -> ""
            1 -> names[0]
            else -> names.dropLast(1).joinToString(", ") + " & " + names.last()
        }

        /** What accepting an invitation means for my other devices (port of the Mac's leaveWarning). */
        fun leaveWarning(g: GroupState, mine: Boolean): String? {
            if (!g.hasGroup || g.removedFromGroup) return null
            val me = g.myPersonId ?: ""
            val mates = if (g.inShared) g.members.filter { !it.isThisDevice && (it.personId ?: me) != me } else emptyList()
            val leaving = if (mates.isEmpty()) null
                else f("You leave your current shared group and stop syncing with %@. Your own devices stay linked.", joinNames(mates.take(3).map { it.name }))
            if (!mine) return leaving
            // "Add my device": my other devices come along (any number of devices can be linked).
            val own = g.members.filter { !it.isThisDevice && (it.personId ?: me) == me }
            val along = if (own.isEmpty()) null
                else f("Your other devices come along: %@. All your devices stay linked.", joinNames(own.take(3).map { it.name }))
            return listOfNotNull(along, leaving).joinToString(" ").ifEmpty { null }
        }

        /** One of my own devices (no person id counts as mine). */
        fun isMine(d: DeviceInfo, g: GroupState): Boolean {
            val me = g.myPersonId ?: ""
            return (d.personId ?: me) == me
        }

        fun personTitle(p: PersonGroup): String {
            if (p.isMe) return p.name?.let { f("You (%@)", it) } ?: t("You")
            return p.name ?: t("Teammate")
        }

        fun canRemove(p: PersonGroup): Boolean = !p.isMe && p.devices.any { !it.isThisDevice }

        private fun message(e: Throwable): String = (e as? CoreError)?.message?.takeIf { it.isNotBlank() } ?: t("Something went wrong. Try again.")
    }

    suspend fun refresh() {
        runCatching { core.groupState() }.getOrNull()?.let { group = it; if (others.isNotEmpty()) showsGetOther = false }
        discovery = runCatching { core.discoveryInfo() }.getOrNull()
    }

    /** Creates the group (no password to pick). Returns an error message for the form, or null on success. */
    suspend fun createGroup(personName: String? = null): String? {
        ActivityLog.ui("Create group")
        val n = personName?.trim()
        return try {
            core.createGroup(GroupSecret.random(), n?.ifEmpty { null })
            startingNewGroup = false
            showsGetOther = true
            toasts.show(t("Sync group created. Add your iPhone next."), Toasts.Style.SUCCESS)
            refresh()
            null
        } catch (e: Exception) { message(e) }
    }

    fun closeGetOther() {
        ActivityLog.ui("Closed Get FaveShare on your other device")
        showsGetOther = false
    }

    /** Removes one of my own devices (a teammate's devices go only with "Remove <person>"). */
    suspend fun confirmRemove() {
        ActivityLog.ui("Remove device confirmed")
        val d = memberToRemove ?: return
        memberToRemove = null
        if (!isMine(d, group)) return
        try {
            core.removeMember(d.id)
            toasts.show(f("%@ removed from your sync group", d.name))
            refresh()
        } catch (e: Exception) { toasts.show(e) }
    }

    // Discovery

    val shortCode: String? get() = group.shortCode ?: discovery?.txt?.get("c")

    val manualAddresses: List<String>
        get() {
            val port = discovery?.port ?: return emptyList()
            return addressProvider().map { "$it:$port" }
        }

    val networkUnavailable: Boolean get() = sync?.let { !it.networkAllowed.value } ?: false

    val nearby: List<PeerEndpoint> get() = (sync?.discovered?.value ?: emptyList()).sortedWith(compareBy({ it.name }, { it.host }))

    // Nearby invites

    suspend fun reloadNearby() {
        val list = runCatching { core.nearbyDevices() }.getOrDefault(emptyList())
        if (list != invitable) invitable = list
    }

    /** An invitation or a request is on its way: one at a time. */
    val busy: Boolean get() = outgoing != null || outgoingJoin != null

    suspend fun invite(d: NearbyDevice, mine: Boolean = false) {
        ActivityLog.ui("Invite ${d.id.take(8)} (${if (mine) "Add my device" else "teammate"})")
        if (!requirePaid() || busy) return
        try {
            val inv = core.invite(d.id, mine)
            outgoing = Outgoing(inv, d.model, mine)
        } catch (e: Exception) {
            toasts.show(e)
            reloadNearby()
        }
    }

    suspend fun cancelOutgoing() {
        ActivityLog.ui("Cancel invitation")
        val o = outgoing
        if (o != null && o.outcome == null) runCatching { core.cancelInvite(o.invite.id) }
        outgoing = null
    }

    fun inviteAnswered(id: ULong, outcome: InviteOutcome, name: String) {
        val o = outgoing ?: return
        if (o.invite.id != id) return
        outgoing = o.copy(outcome = outcome, answeredName = name)
    }

    // Ask to join

    /** Nearby devices whose shared group this PC can ask to join. */
    val joinable: List<NearbyDevice> get() = invitable.filter { it.canAskToJoin }

    private var earlyJoinAnswer: Pair<ULong, InviteOutcome>? = null

    /** Asks a nearby device to let this person join its shared group, as [name] (else my name in the team). */
    suspend fun askToJoin(d: NearbyDevice, name: String? = null) {
        ActivityLog.ui("Ask to join ${d.id.take(8)}")
        if (!requirePaid() || busy) return
        val n = name?.trim()?.takeIf { it.isNotEmpty() } ?: group.myPersonName
        earlyJoinAnswer = null
        try {
            val r = core.askToJoin(d.id, n)
            val early = earlyJoinAnswer?.takeIf { it.first == r.id }?.second
            earlyJoinAnswer = null
            outgoingJoin = OutgoingJoin(r, d.model, early)
            if (early == InviteOutcome.JOINED) startingNewGroup = false
        } catch (e: Exception) {
            toasts.show(e)
            reloadNearby()
        }
    }

    /** [shown]: the request the sheet showed (the model's copy may be gone or newer by the time this runs). */
    suspend fun cancelOutgoingJoin(shown: OutgoingJoin? = null) {
        ActivityLog.ui("Cancel ask to join")
        val o = shown ?: outgoingJoin
        if (o != null && o.outcome == null) runCatching { core.cancelJoinRequest(o.id) }
        if (shown == null || outgoingJoin?.id == shown.id) outgoingJoin = null
    }

    /** The answer to this PC's request (CoreEvent.JoinRequestAnswered). Returns true when it joined. */
    fun joinRequestAnswered(id: ULong, outcome: InviteOutcome): Boolean {
        val o = outgoingJoin
        if (o == null) { earlyJoinAnswer = id to outcome; return false }
        if (o.id != id) return false
        outgoingJoin = o.copy(outcome = outcome)
        if (outcome == InviteOutcome.JOINED) startingNewGroup = false
        return outcome == InviteOutcome.JOINED
    }

    /** Accept (they join as a new person) or decline the request on screen. */
    suspend fun answerJoinRequest(req: IncomingJoinRequest, accept: Boolean) {
        ActivityLog.ui(if (accept) "Accept join request" else "Decline join request")
        if (accept && !requirePaid()) return
        try {
            core.answerJoinRequest(req.id, accept)
            if (incomingJoin?.id == req.id) incomingJoin = null
            if (accept) {
                toasts.show(f("%@ joined your shared group", req.fromName), Toasts.Style.SUCCESS)
                refresh()
            }
        } catch (e: Exception) {
            if (incomingJoin?.id == req.id) incomingJoin = null
            toasts.show(e)
        }
    }

    fun joinOutcomeText(o: InviteOutcome, model: String): String = when (o) {
        InviteOutcome.JOINED -> f("You joined the shared group on %@", model)
        InviteOutcome.DECLINED -> f("%@ said no this time", model)
        InviteOutcome.BUSY -> f("%@ is answering someone else. Try again in a moment.", model)
        InviteOutcome.ALREADY_MEMBER -> t("You're already in this group")
        InviteOutcome.NO_ANSWER -> f("No answer from %@. Make sure FaveShare is open on it, then try again.", model)
        InviteOutcome.FAILED -> f("Couldn't join through %@. Try again.", model)
    }

    suspend fun answerInvite(inv: IncomingInvite, accept: Boolean, name: String): String? {
        ActivityLog.ui(if (accept) "Accept invitation" else "Decline invitation")
        if (accept && !requirePaid()) return t("Syncing needs a FaveShare subscription.")
        val n = name.trim()
        return try {
            core.answerInvite(inv.id, accept, n.ifEmpty { null })
            if (incomingInvite?.id == inv.id) incomingInvite = null
            if (accept) {
                startingNewGroup = false
                toasts.show(if (inv.mine) f("This Mac is now linked with %@", inv.fromName) else f("You joined %@'s shared group", inv.personName ?: inv.fromName), Toasts.Style.SUCCESS)
                refresh()
            }
            null
        } catch (e: Exception) {
            if (incomingInvite?.id == inv.id) incomingInvite = null
            toasts.show(e)
            null
        }
    }

    fun outcomeText(o: InviteOutcome, name: String, mine: Boolean = false): String = when (o) {
        InviteOutcome.JOINED -> if (mine) f("%@ is now one of your devices", name) else f("%@ joined your shared group", name)
        InviteOutcome.DECLINED -> f("%@ said no this time", name)
        InviteOutcome.BUSY -> f("%@ is answering another invitation. Try again in a moment.", name)
        InviteOutcome.ALREADY_MEMBER -> f("%@ is already in your group", name)
        InviteOutcome.NO_ANSWER -> f("No answer from %@. Make sure FaveShare is open on it, then try again.", name)
        InviteOutcome.FAILED -> f("%@ couldn't be added. Try again.", name)
    }

    // Leaving, removing people

    suspend fun leaveGroup() {
        ActivityLog.ui("Leave group")
        try {
            core.leaveGroup()
            toasts.show(t("This Mac stopped syncing. Its favorites stay here."))
            refresh()
        } catch (e: Exception) { toasts.show(e) }
    }

    suspend fun leaveShared() {
        ActivityLog.ui("Leave shared group")
        try {
            core.leaveSharedGroup()
            refresh()
            toasts.show(t("You left the shared group. Your devices are still linked."))
        } catch (e: Exception) { toasts.show(e) }
    }

    suspend fun confirmRemovePerson() {
        ActivityLog.ui("Remove person confirmed")
        val p = personToRemove ?: return
        personToRemove = null
        try {
            core.removePerson(p.id)
            toasts.show(f("%@ removed from the group", p.name ?: t("Teammate")))
            refresh()
        } catch (e: Exception) { toasts.show(e) }
    }

    /** This PC's own name (each device names itself): its member name, else the name the core started with. */
    val thisDeviceName: String get() = group.members.firstOrNull { it.isThisDevice }?.name ?: core.deviceName

    /** Renames this PC only (never the team name). Returns an error message, or null on success. */
    suspend fun renameThisDevice(name: String): String? {
        ActivityLog.ui("Rename this device")
        val n = name.trim()
        if (n.isEmpty()) return t("Give this device a name.")
        return try {
            core.renameThisDevice(n)
            // The core cleans the name (64 characters, 128 bytes): say the name it kept.
            refresh()
            toasts.show(f("This PC is now “%@”", thisDeviceName), Toasts.Style.SUCCESS)
            null
        } catch (e: Exception) { message(e) }
    }

    suspend fun setPersonName(name: String): String? {
        ActivityLog.ui("Set your name")
        val n = name.trim()
        if (n.isEmpty()) return t("Type your name.")
        return try {
            core.setPersonName(n)
            refresh()
            toasts.show(f("Teammates now see you as %@", group.myPersonName ?: n), Toasts.Style.SUCCESS)
            null
        } catch (e: Exception) { message(e) }
    }

    fun endpointFor(address: String): PeerEndpoint? =
        LocalAddress.parse(address)?.let { PeerEndpoint(it.host, it.port, it.host, DeviceKind.OTHER, null, null) }

    suspend fun connect(address: String): String? {
        ActivityLog.ui("Connect to an address")
        val a = LocalAddress.parse(address) ?: return t("Type the address as shown on the other device, like 192.168.1.20:52011.")
        return try {
            core.addPeer(a.host, a.port)
            toasts.show(f("Connecting to %@…", a.host))
            null
        } catch (e: Exception) { message(e) }
    }
}
