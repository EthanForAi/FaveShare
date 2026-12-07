package com.localpocket.windows.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material.icons.filled.*
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.localpocket.core.DeviceInfo
import com.localpocket.core.IncomingInvite
import com.localpocket.core.IncomingJoinRequest
import com.localpocket.core.InviteOutcome
import com.localpocket.core.NearbyDevice
import com.localpocket.core.PeerEndpoint
import com.localpocket.core.PersonGroup
import com.localpocket.shared.theme.Fave
import com.localpocket.shared.theme.FaveShape
import com.localpocket.windows.AppEnv
import com.localpocket.windows.f
import com.localpocket.windows.model.DevicesModel
import com.localpocket.windows.model.Fmt
import com.localpocket.windows.t
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** Devices: my devices, the shared group, nearby invites, ask to join, name, connect by address, leave — or the start page. */
@Composable
fun DevicesScreen(env: AppEnv) {
    val dev = env.devices
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    LaunchedEffect(Unit) { dev.refresh(); dev.reloadNearby() }
    Column(Modifier.fillMaxSize()) {
        ScreenHeader(t("Devices"), trailing = {
            if (dev.group.hasGroup) Pill(t("Sync now"), icon = Icons.Outlined.Sync, enabled = !env.status.isPaused, tag = "devices.syncNow") { scope.launch { env.core.syncNow() } }
        })
        Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState())) {
        Column(Modifier.widthIn(max = 760.dp).padding(start = 20.dp, end = 20.dp, bottom = 18.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Banners(env)
            if (dev.showsStartScreen) Welcome(env)
            else if (dev.showsGetOther) GetOtherDeviceCard(env)
            else {
                val people = dev.group.people
                val others = people.filter { !it.isMe }
                SectionHeader(Icons.Filled.AccountCircle, c.primary, t("My devices"), t("Yours. They get all your favorites, including Only me."))
                for (m in people.firstOrNull { it.isMe }?.devices.orEmpty()) MemberCard(env, m)
                NearbyCard(env, intro = false, mine = true)
                SectionHeader(Icons.Filled.Group, c.mint, t("Shared group"), t("Other people. They see only Team collections, never your Only me favorites."))
                if (others.isEmpty()) Txt(t("No one else yet. Invite someone below under Invite to shared group."), 13f, color = c.muted, modifier = Modifier.padding(horizontal = 4.dp))
                for (p in others) {
                    PersonHeader(env, p)
                    for (m in p.devices) MemberCard(env, m, shared = true)
                }
                if (dev.group.inShared) Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                    Pill(t("Leave shared group…"), tint = c.danger, tag = "devices.leaveShared") { dev.confirmLeaveShared = true }
                }
                NearbyCard(env, intro = false)
                DeviceNameCard(env)
                YourNameCard(env)
                ConnectByAddressCard(env)
                LeaveGroupCard(env)
            }
            NoteBanner(Icons.Outlined.Wifi, c.sky, t("Sync runs only on your own network, encrypted device to device. Your iPhone syncs on Wi-Fi, never on mobile data."))
            Box(Modifier.padding(top = 2.dp, start = 4.dp)) { TrustFootnote() }
        }
        }
    }
}

@Composable
private fun Banners(env: AppEnv) {
    val dev = env.devices
    val c = Fave.colors
    if (dev.networkUnavailable) NoteBanner(Icons.Outlined.WifiOff, c.tang, t("**Not on Wi-Fi or Ethernet.** Sync starts again when this Mac is back on your network."))
    dev.versionMismatchDevice?.let { name ->
        NoteBanner(Icons.Outlined.SystemUpdate, c.tang, f("**Update FaveShare on %@.** Sync with it is paused until both run a compatible version. Nothing is lost.", name)) {
            Pill(t("OK")) { dev.versionMismatchDevice = null }
        }
    }
}

@Composable
private fun SectionHeader(icon: androidx.compose.ui.graphics.vector.ImageVector, tint: Color, title: String, subtitle: String) {
    Row(Modifier.padding(top = 10.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Box(Modifier.size(26.dp).background(tint.copy(alpha = 0.10f), RoundedCornerShape(6.dp)), contentAlignment = Alignment.Center) { Ic(icon, tint, 14.dp) }
        Column(verticalArrangement = Arrangement.spacedBy(1.dp)) {
            Txt(title, 14f, FontWeight.SemiBold)
            Txt(subtitle, 12f, color = Fave.colors.muted)
        }
    }
}

@Composable
private fun PersonHeader(env: AppEnv, p: PersonGroup) {
    val c = Fave.colors
    val title = DevicesModel.personTitle(p)
    val color = if (p.isMe) c.primary else c.ink
    Row(Modifier.fillMaxWidth().padding(top = 6.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        Ic(if (p.isMe) Icons.Filled.Person else Icons.Outlined.Person, color, 13.dp)
        Txt(title, 13f, FontWeight.SemiBold, color)
        Txt(f("· %lld devices", p.devices.size), 12f, color = c.muted)
        Spacer(Modifier.weight(1f))
        if (DevicesModel.canRemove(p)) Pill(f("Remove %@…", title), PillKind.TEXT, tint = c.danger, tag = "devices.removePerson.${p.id}") { env.devices.personToRemove = p }
    }
}

@Composable
private fun MemberCard(env: AppEnv, m: DeviceInfo, shared: Boolean = false) {
    val c = Fave.colors
    val shape = RoundedCornerShape(FaveShape.radiusL)
    Row(Modifier.fillMaxWidth().background(c.surface, shape).border(1.dp, c.line, shape).padding(12.dp).testTag("member.${m.name}"),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        val tint = if (m.isThisDevice) c.primary else if (m.online) c.ink else c.muted
        Box(Modifier.size(38.dp).background(c.surface2, RoundedCornerShape(9.dp)).border(1.dp, c.line, RoundedCornerShape(9.dp)), contentAlignment = Alignment.Center) { Ic(m.kind.icon(), tint, 18.dp) }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                Txt(m.name, 13.5f, FontWeight.SemiBold, maxLines = 1)
                Box(Modifier.background(c.surface2, RoundedCornerShape(4.dp)).border(1.dp, c.line, RoundedCornerShape(4.dp)).padding(horizontal = 5.dp, vertical = 1.dp)) {
                    Txt(if (shared) t("Team") else t("My device"), 10f, FontWeight.SemiBold, c.muted)
                }
            }
            val sub = if (m.isThisDevice) t("This Mac") + (m.favoriteCount?.let { f(" · %lld favorites", it) } ?: "") else Fmt.memberLine(m)
            Txt(sub, 12f, color = c.muted)
        }
        if (m.isThisDevice) StatusDotPill(t("Here"), c.primary)
        else {
            StatusDotPill(if (m.online) t("Online") else t("Away"), if (m.online) c.mint else c.tang)
            // A teammate's device goes only with its person ("Remove <person>…" above it).
            if (!shared) Pill(t("Remove"), tag = "member.remove.${m.name}") { env.devices.memberToRemove = m }
        }
    }
}

@Composable
private fun RowCard(content: @Composable RowScope.() -> Unit) {
    val c = Fave.colors
    val shape = RoundedCornerShape(FaveShape.radiusL)
    Row(Modifier.fillMaxWidth().background(c.surface, shape).border(1.dp, c.line, shape).padding(14.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp), content = content)
}

/** This PC's own name. Each device names itself; the team name below is the shared one. */
@Composable
private fun DeviceNameCard(env: AppEnv) {
    val dev = env.devices
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    var name by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var editing by remember { mutableStateOf(false) }
    val current = dev.thisDeviceName
    fun save() { val n = name; scope.launch { error = dev.renameThisDevice(n); if (error == null) { editing = false; name = "" } } }
    RowCard {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Txt(t("Device name"), 15f, FontWeight.SemiBold)
            Txt(t("Just this device. Your other devices keep their own names."), 13f, color = c.muted)
            error?.let { Txt(it, 12f, FontWeight.SemiBold, c.danger) }
        }
        if (editing) {
            Field(name, { name = it }, t("Name"), Modifier.width(160.dp), tag = "devices.deviceName", onSubmit = ::save)
            Pill(t("Save"), enabled = name.isNotBlank(), tag = "devices.deviceName.save") { save() }
        } else {
            Txt(current, 14f, FontWeight.SemiBold, modifier = Modifier.testTag("devices.deviceNameValue"))
            Pill(t("Change…"), tag = "devices.changeDeviceName") { name = current; error = null; editing = true }
        }
    }
}

@Composable
private fun YourNameCard(env: AppEnv) {
    val dev = env.devices
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    var name by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var editing by remember { mutableStateOf(false) }
    val current = dev.group.myPersonName
    fun save() { val n = name; scope.launch { error = dev.setPersonName(n); if (error == null) { editing = false; name = "" } } }
    RowCard {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Txt(t("Your name in the team"), 15f, FontWeight.SemiBold)
            Txt(t("One name for all your devices. Teammates see it next to your devices and on favorites you add to Team collections."), 13f, color = c.muted)
            error?.let { Txt(it, 12f, FontWeight.SemiBold, c.danger) }
        }
        if (editing || current == null) {
            Field(name, { name = it }, t("Your name"), Modifier.width(160.dp), tag = "devices.personName", onSubmit = ::save)
            Pill(t("Save"), enabled = name.isNotBlank(), tag = "devices.personName.save") { save() }
        } else {
            Txt(current, 14f, FontWeight.SemiBold)
            Pill(t("Change…"), tag = "devices.personName.change") { name = current; editing = true }
        }
    }
}

@Composable
private fun LeaveGroupCard(env: AppEnv) {
    val c = Fave.colors
    RowCard {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Txt(t("Stop syncing this Mac"), 15f, FontWeight.SemiBold)
            Txt(t("This Mac stops syncing with your other devices and your team, and keeps its favorites. Your other devices keep syncing with each other."), 13f, color = c.muted)
        }
        Pill(t("Stop syncing…"), tint = c.danger, tag = "devices.leave") { env.devices.confirmLeave = true }
    }
}

/** Nearby devices to invite (Add my device / Invite to shared group). */
@Composable
fun NearbyCard(env: AppEnv, intro: Boolean, mine: Boolean = false) {
    val dev = env.devices
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    LaunchedEffect(Unit) { dev.reloadNearby() }
    Card(if (mine) t("Add my device") else t("Invite to shared group"), 14.dp, Modifier.testTag(if (mine) "nearby.mine" else "nearby.invite")) {
        Txt(when {
            mine -> t("Link another of your own devices on this network. Click Add, then tap Accept on that device. Everything syncs, including Only me.")
            intro -> t("Open FaveShare on their iPhone or Mac, on the same network, and click Invite. They tap Accept there.")
            else -> t("Share Team collections with someone on this network. Click Invite; they tap Accept on their device.")
        }, 13f, color = c.muted)
        when {
            dev.networkUnavailable -> Txt(t("Connect to Wi-Fi or Ethernet to see devices nearby."), 12f, color = c.muted)
            // No spinner: discovery keeps running and devices appear here when they come online.
            dev.invitable.isEmpty() -> {
                Txt(t("No new devices nearby. Open FaveShare on the other device, on the same network."), 12f, color = c.muted, modifier = Modifier.testTag("nearby.empty"))
                if (mine) GetAppHelp(env)
            }
            else -> for (d in dev.invitable) NearbyRow(env, d, mine)
        }
    }
}

@Composable
private fun NearbyRow(env: AppEnv, d: NearbyDevice, mine: Boolean) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    Row(Modifier.fillMaxWidth().background(c.surface2.copy(alpha = 0.5f), RoundedCornerShape(FaveShape.radiusM)).padding(10.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Box(Modifier.size(38.dp).background(c.surface2, RoundedCornerShape(9.dp)).border(1.dp, c.line, RoundedCornerShape(9.dp)), contentAlignment = Alignment.Center) { Ic(d.kind.icon(), c.ink, 18.dp) }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Txt(d.model, 13.5f, FontWeight.SemiBold)
            Txt(listOfNotNull(d.shortCode?.let { f("Code %@", it) }, if (d.inOtherGroup) t("In another group") else null).joinToString(" · "), 12f, color = c.muted)
        }
        // It is in another shared group: this person can ask to join that one instead.
        if (!mine && d.canAskToJoin) Pill(t("Ask to join"), enabled = !env.devices.busy, tag = "nearby.askToJoin.${d.id}") { scope.launch { env.devices.askToJoin(d) } }
        Pill(if (mine) t("Add") else t("Invite"), PillKind.PRIMARY, enabled = !env.devices.busy, tag = if (mine) "nearby.add.${d.id}" else "nearby.invite.${d.id}") {
            scope.launch { env.devices.invite(d, mine) }
        }
    }
}

@Composable
fun NumberBadge(text: String) {
    val c = Fave.colors
    Box(Modifier.background(c.primarySoft, RoundedCornerShape(FaveShape.radiusL)).padding(horizontal = 22.dp, vertical = 4.dp).testTag("invite.number").semantics { contentDescription = f("Number %@", text) }) {
        Txt(text, 44f, FontWeight.Bold, c.primary, letterSpacing = 6f)
    }
}

/** Waiting for the other device to answer a nearby invitation. */
@Composable
fun InvitingSheet(env: AppEnv, o: DevicesModel.Outgoing) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    Sheet({}, 380, tag = "inviting", dismissible = o.outcome != null) {
        Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(14.dp)) {
            val outcome = o.outcome
            if (outcome != null) {
                val ok = outcome == InviteOutcome.JOINED
                Ic(if (ok) Icons.Filled.CheckCircle else Icons.Filled.Info, if (ok) c.mint else c.tang, 40.dp)
                Box(Modifier.tagged("inviting.result")) { Txt(env.devices.outcomeText(outcome, o.answeredName ?: o.model, o.mine), 15f, FontWeight.SemiBold) }
                Pill(t("Done"), PillKind.PRIMARY, tag = "inviting.done") { env.devices.outgoing = null }
            } else {
                CircularProgressIndicator(Modifier.size(22.dp), color = c.primary, strokeWidth = 2.dp)
                Txt(f("Waiting for %@…", o.model), 15f, FontWeight.SemiBold)
                NumberBadge(o.invite.numberText)
                Txt(f("Check that %@ shows the same number. If it doesn't, cancel.", o.model), 13f, color = c.muted)
                Pill(t("Cancel invitation"), tag = "inviting.cancel") { env.scope.launch { env.devices.cancelOutgoing() } }
            }
        }
    }
}

/** An invitation from a nearby device. */
@Composable
fun InvitePromptSheet(env: AppEnv, inv: IncomingInvite) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    var name by remember { mutableStateOf(env.devices.group.myPersonName ?: "") }
    var working by remember { mutableStateOf(false) }
    fun answer(accept: Boolean) { working = true; env.scope.launch { env.devices.answerInvite(inv, accept, name); working = false } }
    Sheet({ answer(false) }, 420, tag = "invitePrompt", dismissible = !working) {
        Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Ic(inv.fromKind.icon(), c.primary, 30.dp)
            Box(Modifier.tagged("invite.title")) {
                Txt(if (inv.mine) f("%@ wants to add this Mac as one of its own devices", inv.fromName) else f("%@ invites you to join their shared group", inv.fromName), 16f, FontWeight.SemiBold)
            }
            if (inv.people.isNotEmpty() && !inv.mine) Txt(f("Team: %@", DevicesModel.joinNames(inv.people)), 13f, color = c.muted)
            NumberBadge(inv.numberText)
            Txt(if (inv.mine) f("Check that %@ shows the same number. Accept only if it is your own device and the number matches.", inv.fromName)
                else f("Check that %@ shows the same number. Accept only if it does.", inv.fromName), 13f, color = c.muted)
            if (inv.mine) NoteBanner(Icons.Outlined.Sync, c.primary, t("Both devices then share all favorites, including Only me."))
            else NoteBanner(Icons.Filled.Lock, c.mint, t("You'll share only Team collections. Your Only me favorites stay on your devices."))
            DevicesModel.leaveWarning(env.devices.group, inv.mine)?.let { NoteBanner(Icons.Outlined.CallSplit, c.tang, it, Modifier.testTag("invite.leaveWarning")) }
            if (!inv.mine) Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Txt(t("Your name in the team"), 12f, FontWeight.SemiBold)
                Field(name, { name = it }, t("Your name"), Modifier.fillMaxWidth(), tag = "invite.name")
            }
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Pill(t("Decline"), enabled = !working, tag = "invite.decline") { answer(false) }
                Spacer(Modifier.weight(1f))
                Pill(t("Accept"), PillKind.PRIMARY, enabled = !working, tag = "invite.accept") { answer(true) }
            }
        }
    }
}

/**
 * For a device already in this group that discovery can't find (a network that blocks it):
 * connect to it by address. It doesn't let a new device join; that takes an invitation.
 */
@Composable
private fun ConnectByAddressCard(env: AppEnv) {
    val dev = env.devices
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    var showConnect by remember { mutableStateOf(false) }
    var address by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    fun connect() { val a = address; scope.launch { error = dev.connect(a); if (error == null) { address = ""; showConnect = false } } }
    Column(Modifier.padding(horizontal = 4.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Pill(if (showConnect) t("Hide") else t("Connect to a device by address…"), PillKind.TEXT, tag = "devices.connectToggle") { showConnect = !showConnect }
        if (showConnect) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                Field(address, { address = it }, "192.168.1.20:52011", Modifier.weight(1f), mono = true, tag = "devices.address", onSubmit = ::connect)
                Pill(t("Connect"), enabled = address.isNotBlank(), tag = "devices.connect") { connect() }
            }
            Txt(t("For a device already in this group that Bonjour can't find (for example on a network that blocks it)."), 12f, color = c.muted)
            dev.manualAddresses.lastOrNull()?.let { Box(Modifier.tagged("devices.myAddress")) { Txt(f("This Mac's address: %@", it), 12f, color = c.muted, family = Mono) } }
            error?.let { Txt(it, 12f, FontWeight.SemiBold, c.danger) }
        }
    }
}

/** First run: nearby devices in a shared group, each with "Ask to join". Someone there taps Accept and this person joins as a new person (all of their devices with it). */
@Composable
fun AskToJoinCard(env: AppEnv) {
    val dev = env.devices
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    var name by remember { mutableStateOf(dev.group.myPersonName ?: "") }
    LaunchedEffect(Unit) { dev.reloadNearby() }
    Card(t("Ask to join"), 14.dp, Modifier.testTag("askJoin")) {
        Txt(t("Join someone's shared group on this network. Click Ask to join; they tap Accept on their device."), 13f, color = c.muted)
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Txt(t("Your name in the team"), 12f, FontWeight.SemiBold)
            Field(name, { name = it }, t("Your name"), Modifier.fillMaxWidth(), tag = "askJoin.name")
        }
        when {
            dev.networkUnavailable -> Txt(t("Connect to Wi-Fi or Ethernet to see devices nearby."), 12f, color = c.muted)
            dev.joinable.isEmpty() -> Txt(t("No shared group nearby. Open FaveShare on a device in it, on the same network."), 12f, color = c.muted, modifier = Modifier.testTag("askJoin.empty"))
            else -> for (d in dev.joinable) Row(Modifier.fillMaxWidth().background(c.surface2.copy(alpha = 0.5f), RoundedCornerShape(FaveShape.radiusM)).padding(10.dp),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Box(Modifier.size(38.dp).background(c.surface2, RoundedCornerShape(9.dp)).border(1.dp, c.line, RoundedCornerShape(9.dp)), contentAlignment = Alignment.Center) { Ic(d.kind.icon(), c.ink, 18.dp) }
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Txt(d.model, 13.5f, FontWeight.SemiBold)
                    d.shortCode?.let { Txt(f("Code %@", it), 12f, color = c.muted) }
                }
                val n = name
                Pill(t("Ask to join"), PillKind.PRIMARY, enabled = !dev.busy, tag = "askJoin.ask.${d.id}") { scope.launch { dev.askToJoin(d, n) } }
            }
        }
    }
}

/** The asking side: the number to compare, then the answer. */
@Composable
fun AskingToJoinSheet(env: AppEnv, o: DevicesModel.OutgoingJoin) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    Sheet({}, 380, tag = "asking", dismissible = o.outcome != null) {
        Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(14.dp)) {
            val outcome = o.outcome
            if (outcome != null) {
                val ok = outcome == InviteOutcome.JOINED
                Ic(if (ok) Icons.Filled.CheckCircle else Icons.Filled.Info, if (ok) c.mint else c.tang, 40.dp)
                Box(Modifier.tagged("asking.result")) { Txt(env.devices.joinOutcomeText(outcome, o.model), 15f, FontWeight.SemiBold) }
                Pill(t("Done"), PillKind.PRIMARY, tag = "asking.done") { env.devices.outgoingJoin = null }
            } else {
                CircularProgressIndicator(Modifier.size(22.dp), color = c.primary, strokeWidth = 2.dp)
                Txt(f("Waiting for someone on %@…", o.model), 15f, FontWeight.SemiBold)
                NumberBadge(o.request.numberText)
                Txt(f("Check that %@ shows the same number. If it doesn't, cancel.", o.model), 13f, color = c.muted)
                Pill(t("Cancel request"), tag = "asking.cancel") { env.scope.launch { env.devices.cancelOutgoingJoin(o) } }
            }
        }
    }
}

/**
 * The member's side: who asks, the number, Accept or Decline. Actions run in the app's scope: the
 * core closes the request while Accept is still working, which removes this sheet and would
 * cancel work started in the sheet's own scope.
 */
@Composable
fun JoinRequestPromptSheet(env: AppEnv, req: IncomingJoinRequest) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    var working by remember(req.id) { mutableStateOf(false) }
    fun answer(accept: Boolean) { working = true; env.scope.launch { env.devices.answerJoinRequest(req, accept); working = false } }
    Sheet({ answer(false) }, 420, tag = "joinRequest", dismissible = !working) {
        Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Ic(req.fromKind.icon(), c.primary, 30.dp)
            Box(Modifier.tagged("joinRequest.title")) { Txt(f("%@ wants to join your shared group", req.fromName), 16f, FontWeight.SemiBold) }
            NumberBadge(req.numberText)
            Txt(t("Check that their device shows the same number. Accept only if it does."), 13f, color = c.muted)
            NoteBanner(Icons.Filled.Lock, c.mint, t("They'll see only Team collections, never your Only me favorites."))
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Pill(t("Decline"), enabled = !working, tag = "joinRequest.decline") { answer(false) }
                Spacer(Modifier.weight(1f))
                Pill(t("Accept"), PillKind.PRIMARY, enabled = !working, tag = "joinRequest.accept") { answer(true) }
            }
        }
    }
}

// MARK: Start page (no group yet, left, or removed)

private enum class WelcomeMode { HOME, ADD_MINE, INVITE, ASK_TO_JOIN, CREATE }

@Composable
fun Welcome(env: AppEnv) {
    val dev = env.devices
    val c = Fave.colors
    var mode by remember { mutableStateOf(WelcomeMode.HOME) }
    Column(Modifier.widthIn(max = 560.dp).testTag("welcome"), verticalArrangement = Arrangement.spacedBy(14.dp)) {
        if (dev.group.removedFromGroup) NoteBanner(Icons.Outlined.PersonOff, c.tang, t("**This Mac was removed from its group.** Favorites saved here stay on this Mac."), Modifier.testTag("welcome.removedNotice"))
        if (mode == WelcomeMode.HOME) {
            PocketMark(56.dp)
            Txt(t("Your favorites on your Mac and iPhone"), 26f, FontWeight.Bold)
            Txt(t("Save the text, photos and files you reuse. They sync over your own Wi-Fi. No account, no cloud."), 14f, color = c.muted)
            Column(Modifier.padding(vertical = 4.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Feature(Icons.Filled.Star, c.sun, t("Keep what you reuse, in collections"))
                Feature(Icons.Outlined.Wifi, c.mint, t("Syncs device to device, encrypted"))
                Feature(Icons.Filled.IosShare, c.primary, t("Share to WeChat, WhatsApp, Mail in two taps"))
            }
            Column(Modifier.padding(top = 4.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Choice(t("Add my device"), Icons.Outlined.Devices, true, "welcome.addMine") { mode = WelcomeMode.ADD_MINE }
                Choice(t("Invite to shared group"), Icons.Outlined.PersonAdd, false, "welcome.invite") { mode = WelcomeMode.INVITE }
                Choice(t("Ask to join"), Icons.Outlined.WavingHand, false, "welcome.askToJoin") { mode = WelcomeMode.ASK_TO_JOIN }
            }
            Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) { Pill(t("This is my first device"), PillKind.TEXT, tag = "welcome.firstDevice") { mode = WelcomeMode.CREATE } }
        } else Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Pill(t("Back"), PillKind.TEXT, Icons.AutoMirrored.Outlined.ArrowBack, tag = "welcome.back") { mode = WelcomeMode.HOME }
            when (mode) {
                WelcomeMode.ADD_MINE -> NearbyCard(env, intro = true, mine = true)
                WelcomeMode.INVITE -> NearbyCard(env, intro = true)
                WelcomeMode.ASK_TO_JOIN -> AskToJoinCard(env)
                WelcomeMode.CREATE -> CreateGroupCard(env)
                else -> {}
            }
        }
    }
}

@Composable
private fun Feature(icon: androidx.compose.ui.graphics.vector.ImageVector, tint: Color, text: String) {
    val c = Fave.colors
    Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(30.dp).background(c.surface, RoundedCornerShape(8.dp)).border(1.dp, c.line, RoundedCornerShape(8.dp)), contentAlignment = Alignment.Center) { Ic(icon, tint, 15.dp) }
        Txt(text, 13.5f, FontWeight.Medium)
    }
}

@Composable
private fun Choice(title: String, icon: androidx.compose.ui.graphics.vector.ImageVector, prominent: Boolean, tag: String, onClick: () -> Unit) {
    val c = Fave.colors
    val shape = RoundedCornerShape(FaveShape.radiusM)
    Row(Modifier.fillMaxWidth().heightIn(min = 40.dp).clip(shape).background(if (prominent) c.primary else c.surface, shape)
        .then(if (prominent) Modifier else Modifier.border(1.dp, c.line, shape)).clickable(onClick = onClick).testTag(tag),
        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally), verticalAlignment = Alignment.CenterVertically) {
        Ic(icon, if (prominent) c.onPrimary else c.ink, 16.dp)
        Txt(title, 14f, FontWeight.SemiBold, if (prominent) c.onPrimary else c.ink)
    }
}

@Composable
fun CreateGroupCard(env: AppEnv) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    var name by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    fun create() { if (busy) return; busy = true; val n = name; scope.launch { error = env.devices.createGroup(n); busy = false } }
    Card(padding = 16.dp, modifier = Modifier.testTag("createGroup")) {
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
            PocketMark(40.dp)
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Txt(t("Create your sync group"), 17f, FontWeight.SemiBold)
                Txt(t("Then add your other devices and invite family from Devices."), 13f, color = c.muted)
            }
        }
        Field(name, { name = it }, t("Your name (optional, for a team)"), Modifier.fillMaxWidth(), tag = "create.personName", onSubmit = ::create)
        error?.let { Txt(it, 13f, FontWeight.SemiBold, c.danger) }
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Txt(t("Your favorites go to all your devices. Teammates only see collections you share with the team."), 12f, color = c.muted, modifier = Modifier.weight(1f))
            if (env.devices.startingNewGroup) Pill(t("Cancel")) { env.devices.startingNewGroup = false }
            Pill(t("Create group"), PillKind.PRIMARY, enabled = !busy, tag = "create.submit") { create() }
        }
    }
}

