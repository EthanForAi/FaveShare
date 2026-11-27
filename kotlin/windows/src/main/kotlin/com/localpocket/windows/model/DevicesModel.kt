package com.localpocket.windows.model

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
import com.localpocket.core.Invite
import com.localpocket.core.InviteOutcome
import com.localpocket.core.JoinAs
import com.localpocket.core.NearbyDevice
import com.localpocket.core.OutgoingInvite
import com.localpocket.core.PeerEndpoint
import com.localpocket.core.PersonGroup
import com.localpocket.windows.f
import com.localpocket.windows.platform.SyncCoordinator
import com.localpocket.windows.platform.lanAddress
import com.localpocket.windows.t
import java.security.SecureRandom

/** Group password strength (the Mac's PasswordStrength: same thresholds, same words). */
enum class PasswordStrength {
    TOO_SHORT, WEAK, FAIR, GOOD, STRONG;

    val label: String
        get() = when (this) {
            TOO_SHORT -> t("Use at least 10 characters")
            WEAK -> t("Weak"); FAIR -> t("Fair"); GOOD -> t("Good"); STRONG -> t("Strong")
        }

    companion object {
        const val MINIMUM_LENGTH = 10

        fun evaluate(pw: String): PasswordStrength {
            if (pw.length < MINIMUM_LENGTH) return TOO_SHORT
            var classes = 0
            if (pw.any { it.isLowerCase() }) classes++
            if (pw.any { it.isUpperCase() }) classes++
            if (pw.any { it.isDigit() }) classes++
            if (pw.any { !it.isLetter() && !it.isDigit() }) classes++
            val unique = pw.lowercase().toSet().size
            if (unique <= 3) return WEAK
            val common = listOf("password", "1234567890", "qwertyuiop", "letmein", "iloveyou", "localpocket")
            if (common.any { pw.lowercase().contains(it) }) return WEAK
            var score = classes + (if (pw.length >= 14) 1 else 0) + (if (pw.length >= 18) 1 else 0)
            if (unique < pw.length / 3) score--
            return when {
                score <= 1 -> WEAK
                score == 2 -> FAIR
                score == 3 -> GOOD
                else -> STRONG
            }
        }

        private val rnd = SecureRandom()
        fun suggestion(): String {
            val a = listOf("sunny", "velvet", "harbor", "maple", "brisk", "amber", "lucky", "quiet", "violet", "minty", "cozy", "swift")
            val b = listOf("kite", "otter", "pocket", "comet", "fern", "pebble", "lantern", "meadow", "falcon", "teacup", "harbor", "willow")
            return "${a[rnd.nextInt(a.size)]}-${b[rnd.nextInt(b.size)]}-${10 + rnd.nextInt(90)}"
        }
    }
}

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

/** Devices screen and onboarding (the Mac's DevicesModel). */
class DevicesModel(private val core: FaveCore, private val toasts: Toasts) {
    var requirePaid: () -> Boolean = { true }
    var sync: SyncCoordinator? = null

    var group by mutableStateOf(GroupState(false, emptyList(), false, false)); private set
    var revealedPassword by mutableStateOf<String?>(null); private set
    var discovery by mutableStateOf<DiscoveryInfo?>(null); private set
    var versionMismatchDevice by mutableStateOf<String?>(null)
    var memberToRemove by mutableStateOf<DeviceInfo?>(null)
    var showChangePassword by mutableStateOf(false)
    var startingNewGroup by mutableStateOf(false)
    var invitable by mutableStateOf<List<NearbyDevice>>(emptyList()); private set
    var incomingInvite by mutableStateOf<IncomingInvite?>(null)
    var outgoing by mutableStateOf<Outgoing?>(null)
    var invite by mutableStateOf<Invite?>(null)
    var personToRemove by mutableStateOf<PersonGroup?>(null)
    /** "Stop syncing this PC?" / "Leave the shared group?" confirmations. */
    var confirmLeave by mutableStateOf(false)
    var confirmLeaveShared by mutableStateOf(false)
    var deviceCode by mutableStateOf<String?>(null); private set
    var deviceCodeExpiresMs by mutableStateOf<Long?>(null); private set
    /** Addresses for the "enter this PC's address" fallback (overridable in tests). */
    var addressProvider: () -> List<String> = { listOfNotNull(LocalAddress.hostName(), LocalAddress.ipv4()).distinct() }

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

        /** The warning before accepting an invitation that moves this PC to another group. */
        fun leaveWarning(g: GroupState, mine: Boolean): String? {
            if (!g.hasGroup || g.removedFromGroup) return null
            if (mine) {
                val others = g.members.filter { !it.isThisDevice }
                if (others.isEmpty()) return null
                return f("This Mac leaves its current group first and stops syncing with %@. To link your own devices again, use Add my device.", joinNames(others.take(3).map { it.name }))
            }
            if (!g.inShared) return null
            val me = g.myPersonId ?: ""
            val mates = g.members.filter { !it.isThisDevice && (it.personId ?: me) != me }
            if (mates.isEmpty()) return null
            return f("You leave your current shared group and stop syncing with %@. Your own devices stay linked.", joinNames(mates.take(3).map { it.name }))
        }

        /** "Valid for 9:58", or null once expired. */
        fun validFor(expiresAtMs: Long, nowMs: Long): String? {
            if (expiresAtMs <= nowMs) return null
            val left = ((expiresAtMs - nowMs) / 1000).toInt()
            return f("Valid for %lld:%@", left / 60, "%02d".format(left % 60))
        }

        fun personTitle(p: PersonGroup): String {
            if (p.isMe) return p.name?.let { f("You (%@)", it) } ?: t("You")
            return p.name ?: t("Teammate")
        }

        fun canRemove(p: PersonGroup): Boolean = !p.isMe && p.devices.any { !it.isThisDevice }

        private fun message(e: Throwable): String = (e as? CoreError)?.message?.takeIf { it.isNotBlank() } ?: t("Something went wrong. Try again.")
    }

    suspend fun refresh() {
        runCatching { core.groupState() }.getOrNull()?.let { g ->
            val known = group.members.map { it.id }.toSet()
            if (invite != null && group.hasGroup) {
                g.members.firstOrNull { it.id !in known && !it.isThisDevice }?.let { joined ->
                    invite = null
                    toasts.show(f("%@ joined the group", joined.name), Toasts.Style.SUCCESS)
                }
            }
            group = g
            if (!g.hasGroup) revealedPassword = null
        }
        discovery = runCatching { core.discoveryInfo() }.getOrNull()
    }

    suspend fun toggleReveal() {
        if (revealedPassword != null) { revealedPassword = null; return }
        try {
            revealedPassword = core.revealPassword()
            if (revealedPassword == null) toasts.show(t("The password wasn't typed on this Mac, so it can't be shown. You can set a new one."))
        } catch (e: Exception) { toasts.show(e) }
    }

    suspend fun createGroup(password: String, personName: String? = null): String? {
        if (PasswordStrength.evaluate(password) == PasswordStrength.TOO_SHORT) return PasswordStrength.TOO_SHORT.label
        val n = personName?.trim()
        return try {
            core.createGroup(password, n?.ifEmpty { null })
            startingNewGroup = false
            revealedPassword = null
            toasts.show(t("Sync group created. Add your iPhone next."), Toasts.Style.SUCCESS)
            refresh()
            null
        } catch (e: Exception) { message(e) }
    }

    suspend fun changePassword(password: String): String? {
        if (PasswordStrength.evaluate(password) == PasswordStrength.TOO_SHORT) return PasswordStrength.TOO_SHORT.label
        return try {
            core.changePassword(password)
            showChangePassword = false
            revealedPassword = null
            toasts.show(t("Group password changed"), Toasts.Style.SUCCESS)
            refresh()
            null
        } catch (e: Exception) { message(e) }
    }

    suspend fun confirmRemove() {
        val d = memberToRemove ?: return
        memberToRemove = null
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

    suspend fun invite(d: NearbyDevice, mine: Boolean = false) {
        if (!requirePaid()) return
        try {
            val inv = core.invite(d.id, mine)
            outgoing = Outgoing(inv, d.model, mine)
        } catch (e: Exception) {
            toasts.show(e)
            reloadNearby()
        }
    }

    suspend fun cancelOutgoing() {
        val o = outgoing
        if (o != null && o.outcome == null) runCatching { core.cancelInvite(o.invite.id) }
        outgoing = null
    }

    fun inviteAnswered(id: ULong, outcome: InviteOutcome, name: String) {
        val o = outgoing ?: return
        if (o.invite.id != id) return
        outgoing = o.copy(outcome = outcome, answeredName = name)
    }

    suspend fun answerInvite(inv: IncomingInvite, accept: Boolean, name: String): String? {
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

    // Codes, leaving, removing people

    fun inviteUrl(): String? {
        val inv = invite ?: return null
        val host = LocalAddress.ipv4() ?: LocalAddress.hostName() ?: return null
        return inv.url(host)
    }

    suspend fun makeInvite(myDevice: Boolean) {
        if (!requirePaid()) return
        try { invite = core.newInvite(myDevice) } catch (e: Exception) { toasts.show(e) }
    }

    suspend fun joinWithCode(endpoint: PeerEndpoint, code: String, name: String?): String? {
        if (!requirePaid()) return t("Syncing needs a FaveShare subscription.")
        if (code.count { it.isLetterOrDigit() } < 8) return t("Type the 8-character code the other device shows.")
        return try {
            core.joinWithInvite(endpoint, code, name)
            startingNewGroup = false
            toasts.show(t("Joined. Your favorites are on their way."), Toasts.Style.SUCCESS)
            refresh()
            null
        } catch (e: Exception) { message(e) }
    }

    suspend fun leaveGroup() {
        try {
            core.leaveGroup()
            invite = null
            toasts.show(t("This Mac stopped syncing. Its favorites stay here."))
            refresh()
        } catch (e: Exception) { toasts.show(e) }
    }

    suspend fun leaveShared() {
        try {
            core.leaveSharedGroup()
            refresh()
            toasts.show(t("You left the shared group. Your devices are still linked."))
        } catch (e: Exception) { toasts.show(e) }
    }

    suspend fun confirmRemovePerson() {
        val p = personToRemove ?: return
        personToRemove = null
        try {
            core.removePerson(p.id)
            toasts.show(f("%@ removed from the group", p.name ?: t("Teammate")))
            refresh()
        } catch (e: Exception) { toasts.show(e) }
    }

    suspend fun makeDeviceCode() {
        try {
            deviceCode = core.newDeviceCode()
            deviceCodeExpiresMs = System.currentTimeMillis() + 10 * 60_000
        } catch (e: Exception) { toasts.show(e) }
    }

    suspend fun setPersonName(name: String): String? {
        val n = name.trim()
        if (n.isEmpty()) return t("Type your name.")
        return try {
            core.setPersonName(n)
            refresh()
            toasts.show(f("Teammates now see you as %@", group.myPersonName ?: n), Toasts.Style.SUCCESS)
            null
        } catch (e: Exception) { message(e) }
    }

    suspend fun join(endpoint: PeerEndpoint, password: String, joinAs: JoinAs): String? {
        if (!requirePaid()) return t("Syncing needs a FaveShare subscription.")
        if (password.isEmpty()) return t("Type the group password.")
        if (joinAs is JoinAs.MyDevice && joinAs.code.isBlank()) return t("Type the code your other device shows under Devices › Add my device.")
        return try {
            core.join(endpoint, password, joinAs)
            startingNewGroup = false
            toasts.show(t("Joined. Your favorites are on their way."), Toasts.Style.SUCCESS)
            refresh()
            null
        } catch (e: Exception) { message(e) }
    }

    fun endpointFor(address: String): PeerEndpoint? =
        LocalAddress.parse(address)?.let { PeerEndpoint(it.host, it.port, it.host, DeviceKind.OTHER, null, null) }

    suspend fun connect(address: String): String? {
        val a = LocalAddress.parse(address) ?: return t("Type the address as shown on the other device, like 192.168.1.20:52011.")
        return try {
            core.addPeer(a.host, a.port)
            toasts.show(f("Connecting to %@…", a.host))
            null
        } catch (e: Exception) { message(e) }
    }
}
