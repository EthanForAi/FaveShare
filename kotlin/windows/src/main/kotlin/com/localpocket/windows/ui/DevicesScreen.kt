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
import com.localpocket.core.InviteOutcome
import com.localpocket.core.JoinAs
import com.localpocket.core.NearbyDevice
import com.localpocket.core.PeerEndpoint
import com.localpocket.core.PersonGroup
import com.localpocket.shared.theme.Fave
import com.localpocket.shared.theme.FaveShape
import com.localpocket.windows.AppEnv
import com.localpocket.windows.f
import com.localpocket.windows.model.DevicesModel
import com.localpocket.windows.model.Fmt
import com.localpocket.windows.model.PasswordStrength
import com.localpocket.windows.t
import io.nayuki.qrcodegen.QrCode
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** Devices: my devices, the shared group, nearby invites, name, password, add a device, leave — or the start page. */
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
        Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(start = 20.dp, end = 20.dp, bottom = 18.dp).widthIn(max = 720.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Banners(env)
            if (dev.showsStartScreen) Welcome(env)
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
                    var confirm by remember { mutableStateOf(false) }
                    Pill(t("Leave shared group…"), tint = c.danger, tag = "devices.leaveShared") { confirm = true }
                    if (confirm) ConfirmDialog(t("Leave the shared group?"), t("All your devices leave together and stay linked to each other. The others keep what they already have."),
                        listOf(DialogButton(t("Leave shared group"), true, "confirm.leaveShared") { confirm = false; scope.launch { dev.leaveShared() } }), { confirm = false })
                }
                NearbyCard(env, intro = false)
                YourNameCard(env)
                if (!dev.group.autoPassword) PasswordCard(env)
                AddDeviceCard(env)
                LeaveGroupCard(env)
            }
            NoteBanner(Icons.Outlined.Wifi, c.sky, t("Sync runs only on your own network, encrypted device to device. Your iPhone syncs on Wi-Fi, never on mobile data."))
            Box(Modifier.padding(top = 2.dp, start = 4.dp)) { TrustFootnote() }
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
    if (dev.group.passwordChangeRecommended && dev.group.hasGroup) NoteBanner(Icons.Filled.Warning, c.tang, t("A device was removed. Change the password so it cannot rejoin.")) {
        Pill(t("Change it"), PillKind.PRIMARY) { dev.showChangePassword = true }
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
        if (DevicesModel.canRemove(p)) Pill(t("Remove person…"), PillKind.TEXT, tag = "person.remove.$title") { env.devices.personToRemove = p }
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
            Pill(t("Remove"), tag = "member.remove.${m.name}") { env.devices.memberToRemove = m }
        }
    }
}

@Composable
private fun RowCard(content: @Composable RowScope.() -> Unit) {
    val c = Fave.colors
    val shape = RoundedCornerShape(FaveShape.radiusL)
    Row(Modifier.fillMaxWidth().background(c.surface, shape).border(1.dp, c.line, shape).padding(14.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp), content = content)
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
            Txt(t("Teammates see it next to your devices and on favorites you add to Team collections."), 13f, color = c.muted)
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
private fun PasswordCard(env: AppEnv) {
    val dev = env.devices
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    RowCard {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Txt(t("Group password"), 15f, FontWeight.SemiBold)
            Txt(t("Type it once on each new device. Anyone on your network who knows it can join."), 13f, color = c.muted)
        }
        SelectionContainer {
            Box(Modifier.background(c.surface2, RoundedCornerShape(8.dp)).border(1.dp, c.line, RoundedCornerShape(8.dp)).padding(horizontal = 12.dp, vertical = 8.dp).testTag("devices.password")
                .semantics { contentDescription = dev.revealedPassword ?: t("Password hidden") }) {
                Txt(dev.revealedPassword ?: "•••••••••••••••", 13f, family = Mono, letterSpacing = 0.6f)
            }
        }
        Pill(if (dev.revealedPassword == null) t("Show") else t("Hide"), tag = "devices.password.show") { scope.launch { dev.toggleReveal() } }
        Pill(t("Change…"), tag = "devices.password.change") { dev.showChangePassword = true }
    }
}

@Composable
private fun LeaveGroupCard(env: AppEnv) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    var confirm by remember { mutableStateOf(false) }
    RowCard {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Txt(t("Stop syncing this Mac"), 15f, FontWeight.SemiBold)
            Txt(t("This Mac stops syncing with your other devices and your team, and keeps its favorites. Your other devices keep syncing with each other."), 13f, color = c.muted)
        }
        Pill(t("Stop syncing…"), tint = c.danger, tag = "devices.leave") { confirm = true }
    }
    if (confirm) ConfirmDialog(t("Stop syncing this Mac?"), t("This Mac stops syncing with your iPhones and with your team. Favorites already on it stay. To sync again, join with a code from one of your devices or accept an invitation."),
        listOf(DialogButton(t("Stop syncing"), true, "confirm.leave") { confirm = false; scope.launch { env.devices.leaveGroup() } }), { confirm = false })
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
            mine -> t("Link another of your own devices on this network. Click Add, then tap Accept on that device. Everything syncs, including Only me. No password needed.")
            intro -> t("Open FaveShare on their iPhone or Mac, on the same network, and click Invite. They tap Accept there. No password needed.")
            else -> t("Share Team collections with someone on this network. Click Invite; they tap Accept on their device.")
        }, 13f, color = c.muted)
        when {
            dev.networkUnavailable -> Txt(t("Connect to Wi-Fi or Ethernet to see devices nearby."), 12f, color = c.muted)
            dev.invitable.isEmpty() -> Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                CircularProgressIndicator(Modifier.size(12.dp), color = c.muted, strokeWidth = 1.5.dp)
                Txt(t("Looking for devices… Open FaveShare on the other device, on the same network."), 12f, color = c.muted)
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
        Pill(if (mine) t("Add") else t("Invite"), PillKind.PRIMARY, enabled = env.devices.outgoing == null, tag = if (mine) "nearby.add.${d.id}" else "nearby.invite.${d.id}") {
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
                Box(Modifier.testTag("inviting.result")) { Txt(env.devices.outcomeText(outcome, o.answeredName ?: o.model, o.mine), 15f, FontWeight.SemiBold) }
                Pill(t("Done"), PillKind.PRIMARY, tag = "inviting.done") { env.devices.outgoing = null }
            } else {
                CircularProgressIndicator(Modifier.size(22.dp), color = c.primary, strokeWidth = 2.dp)
                Txt(f("Waiting for %@…", o.model), 15f, FontWeight.SemiBold)
                NumberBadge(o.invite.numberText)
                Txt(f("Check that %@ shows the same number. If it doesn't, cancel.", o.model), 13f, color = c.muted)
                Pill(t("Cancel invitation"), tag = "inviting.cancel") { scope.launch { env.devices.cancelOutgoing() } }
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
    fun answer(accept: Boolean) { working = true; scope.launch { env.devices.answerInvite(inv, accept, name); working = false } }
    Sheet({ answer(false) }, 420, tag = "invitePrompt", dismissible = !working) {
        Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Ic(inv.fromKind.icon(), c.primary, 30.dp)
            Box(Modifier.testTag("invite.title")) {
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

/** "Add a device": Add my device / Invite family codes, and connect by address. */
@Composable
private fun AddDeviceCard(env: AppEnv) {
    val dev = env.devices
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    var showConnect by remember { mutableStateOf(false) }
    var address by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    fun connect() { val a = address; scope.launch { error = dev.connect(a); if (error == null) { address = ""; showConnect = false } } }
    Card(t("Add a device"), 14.dp) {
        Row(Modifier.height(IntrinsicSize.Min), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            InviteChoice(Icons.Outlined.Devices, t("Add my device"), t("Gets all your favorites, including Only me ones."), "devices.inviteMine", Modifier.weight(1f)) { scope.launch { dev.makeInvite(true) } }
            InviteChoice(Icons.Outlined.PersonAdd, t("Invite family"), t("Other people. They see only Team collections, never your Only me favorites."), "devices.inviteFamily", Modifier.weight(1f)) { scope.launch { dev.makeInvite(false) } }
        }
        Txt(t("Install FaveShare on the device and connect it to this Wi-Fi."), 12f, color = c.muted)
        Pill(if (showConnect) t("Hide") else t("Connect to a device by address…"), PillKind.TEXT, tag = "devices.connectToggle") { showConnect = !showConnect }
        if (showConnect) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                Field(address, { address = it }, "192.168.1.20:52011", Modifier.weight(1f), mono = true, tag = "devices.address", onSubmit = ::connect)
                Pill(t("Connect"), enabled = address.isNotBlank(), tag = "devices.connect") { connect() }
            }
            Txt(t("For a device already in this group that Bonjour can't find (for example on a network that blocks it)."), 12f, color = c.muted)
            error?.let { Txt(it, 12f, FontWeight.SemiBold, c.danger) }
        }
    }
}

@Composable
private fun InviteChoice(icon: androidx.compose.ui.graphics.vector.ImageVector, title: String, detail: String, tag: String, modifier: Modifier, onClick: () -> Unit) {
    val c = Fave.colors
    val shape = RoundedCornerShape(FaveShape.radiusM)
    Row(modifier.fillMaxHeight().clip(shape).background(c.surface, shape).border(1.dp, c.line, shape).clickable(onClick = onClick).padding(12.dp).testTag(tag),
        horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Box(Modifier.size(36.dp).background(c.primarySoft, RoundedCornerShape(9.dp)), contentAlignment = Alignment.Center) { Ic(icon, c.primary, 17.dp) }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Txt(title, 13.5f, FontWeight.SemiBold)
            Txt(detail, 12f, color = c.muted)
        }
        Ic(Icons.AutoMirrored.Outlined.KeyboardArrowRight, c.muted, 14.dp)
    }
}

/** The one-time code + QR for Add my device / Invite family. */
@Composable
fun InviteSheet(env: AppEnv) {
    val dev = env.devices
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    val inv = dev.invite ?: return
    var now by remember { mutableStateOf(System.currentTimeMillis()) }
    LaunchedEffect(inv) { while (true) { delay(1000); now = System.currentTimeMillis() } }
    Sheet({ dev.invite = null }, 540, tag = "inviteSheet") {
        Txt(if (inv.myDevice) t("Add one of your devices") else t("Invite a family member"), 17f, FontWeight.SemiBold)
        val valid = DevicesModel.validFor(inv.expiresAtMs, now)
        if (valid != null) Row(horizontalArrangement = Arrangement.spacedBy(18.dp)) {
            dev.inviteUrl()?.let { url -> QrImage(url, 156) }
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                SelectionContainer { Box(Modifier.testTag("devices.inviteCode")) { Txt(inv.code, 24f, FontWeight.Bold, family = Mono, letterSpacing = 2f) } }
                Txt(valid, 12f, color = c.muted)
                Txt(if (inv.myDevice) t("Scan it with the new iPhone, or on the new device pick this Mac and type the code. It gets all your favorites, including Only me ones. Never give it to someone else.")
                    else t("Scan it with their iPhone, or on their device pick this Mac and type the code. They join as a new person and see only Team collections."), 12.5f, color = c.muted)
            }
        } else Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Txt(t("The code expired. Show a new one when you're ready."), 13f, color = c.muted)
            Pill(t("Show a new code"), PillKind.PRIMARY) { scope.launch { dev.makeInvite(inv.myDevice) } }
        }
        Divider()
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            dev.shortCode?.let { code ->
                Row(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                    Txt(t("This Mac's code"), 13f, FontWeight.Medium)
                    Box(Modifier.background(c.surface2, RoundedCornerShape(6.dp)).border(1.dp, c.line, RoundedCornerShape(6.dp)).padding(horizontal = 9.dp, vertical = 3.dp)) {
                        Txt(code, 14f, FontWeight.SemiBold, family = Mono, letterSpacing = 3f)
                    }
                }
            }
            val addrs = dev.manualAddresses
            if (addrs.isNotEmpty()) Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Txt(t("Not showing up? On the other device, enter this Mac's address:"), 12f, color = c.muted)
                SelectionContainer { Column { for (a in addrs) Txt(a, 12f, family = Mono) } }
            } else Txt(t("Sync is off on this network, so other devices can't reach this Mac right now."), 12f, color = c.muted)
        }
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) { Pill(t("Done"), tag = "devices.inviteDone") { dev.invite = null } }
    }
}

/** QR code of [text] (nayuki qrcodegen), black on white. */
@Composable
fun QrImage(text: String, sizeDp: Int) {
    val qr = remember(text) { runCatching { QrCode.encodeText(text, QrCode.Ecc.MEDIUM) }.getOrNull() } ?: return
    Box(Modifier.background(Color.White, RoundedCornerShape(FaveShape.radiusM)).border(1.dp, Fave.colors.line, RoundedCornerShape(FaveShape.radiusM)).padding(8.dp).semantics { contentDescription = t("QR code") }) {
        Canvas(Modifier.size(sizeDp.dp)) {
            val cell = size.width / qr.size
            for (y in 0 until qr.size) for (x in 0 until qr.size) if (qr.getModule(x, y)) drawRect(Color.Black, Offset(x * cell, y * cell), Size(cell + 0.5f, cell + 0.5f))
        }
    }
}

/** Password with show/hide, strength meter and "Suggest one". */
@Composable
fun PasswordEntry(password: String, onChange: (String) -> Unit, onSubmit: () -> Unit, tag: String = "password") {
    val c = Fave.colors
    var visible by remember { mutableStateOf(false) }
    val strength = PasswordStrength.evaluate(password)
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Field(password, onChange, t("Group password"), Modifier.weight(1f), password = !visible, mono = true, minHeight = 38.dp, tag = tag, onSubmit = onSubmit, size = 14f)
            Box(Modifier.clickable { visible = !visible }.semantics { contentDescription = if (visible) t("Hide password") else t("Show password") }) {
                Ic(if (visible) Icons.Outlined.VisibilityOff else Icons.Outlined.Visibility, c.muted, 16.dp)
            }
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                val color = when (strength) { PasswordStrength.TOO_SHORT, PasswordStrength.WEAK -> c.coral; PasswordStrength.FAIR -> c.tang; else -> c.mint }
                for (i in 1..4) Box(Modifier.width(34.dp).height(6.dp).background(if (i <= strength.ordinal) color else c.line, CircleShape))
                Spacer(Modifier.width(4.dp))
                Box(Modifier.testTag("$tag.strength")) {
                    Txt(if (password.isEmpty()) t("At least 10 characters") else strength.label, 12f, FontWeight.SemiBold, if (password.isEmpty()) c.muted else if (strength == PasswordStrength.TOO_SHORT) c.tang else color)
                }
            }
            Spacer(Modifier.weight(1f))
            Pill(t("Suggest one"), PillKind.TEXT, tag = "$tag.suggest") { onChange(PasswordStrength.suggestion()); visible = true }
        }
    }
}

@Composable
fun ChangePasswordSheet(env: AppEnv) {
    val scope = rememberCoroutineScope()
    var password by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    fun save() { val pw = password; scope.launch { error = env.devices.changePassword(pw) } }
    Sheet({ env.devices.showChangePassword = false }, 460, tag = "changePassword") {
        Txt(t("Change group password"), 17f, FontWeight.SemiBold)
        Txt(t("Devices already in the group stay joined. New devices, and any device you removed, need the new password."), 13f, color = Fave.colors.muted)
        PasswordEntry(password, { password = it }, ::save, tag = "changePassword.field")
        error?.let { Txt(it, 13f, FontWeight.SemiBold, Fave.colors.danger) }
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End)) {
            Pill(t("Cancel")) { env.devices.showChangePassword = false }
            Pill(t("Change password"), PillKind.PRIMARY, enabled = PasswordStrength.evaluate(password) != PasswordStrength.TOO_SHORT, tag = "changePassword.save") { save() }
        }
    }
}

// MARK: Start page (no group yet, left, or removed)

private enum class WelcomeMode { HOME, ADD_MINE, INVITE, CODE, CREATE }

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
                Choice(t("Type a code"), Icons.Outlined.Keyboard, false, "welcome.code") { mode = WelcomeMode.CODE }
            }
            Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) { Pill(t("This is my first device"), PillKind.TEXT, tag = "welcome.firstDevice") { mode = WelcomeMode.CREATE } }
        } else Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Pill(t("Back"), PillKind.TEXT, Icons.AutoMirrored.Outlined.ArrowBack, tag = "welcome.back") { mode = WelcomeMode.HOME }
            when (mode) {
                WelcomeMode.ADD_MINE -> NearbyCard(env, intro = true, mine = true)
                WelcomeMode.INVITE -> NearbyCard(env, intro = true)
                WelcomeMode.CODE -> JoinGroupCard(env)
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
    var password by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    fun create() { busy = true; val pw = password; val n = name; scope.launch { error = env.devices.createGroup(pw, n); busy = false; if (error == null) password = "" } }
    Card(padding = 16.dp, modifier = Modifier.testTag("createGroup")) {
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
            PocketMark(40.dp)
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Txt(t("Create your sync group"), 17f, FontWeight.SemiBold)
                Txt(t("Pick a group password. You type it once on each device you add."), 13f, color = c.muted)
            }
        }
        Field(name, { name = it }, t("Your name (optional, for a team)"), Modifier.fillMaxWidth(), tag = "create.personName")
        PasswordEntry(password, { password = it }, ::create, tag = "create.password")
        error?.let { Txt(it, 13f, FontWeight.SemiBold, c.danger) }
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Txt(t("Your favorites go to all your devices. Teammates only see collections you share with the team."), 12f, color = c.muted, modifier = Modifier.weight(1f))
            if (env.devices.startingNewGroup) Pill(t("Cancel")) { env.devices.startingNewGroup = false }
            Pill(t("Create group"), PillKind.PRIMARY, enabled = PasswordStrength.evaluate(password) != PasswordStrength.TOO_SHORT && !busy, tag = "create.submit") { create() }
        }
    }
}

/** Join with a code from a device in the group, or with the group password. */
@Composable
fun JoinGroupCard(env: AppEnv) {
    val dev = env.devices
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    var picked by remember { mutableStateOf<PeerEndpoint?>(null) }
    var address by remember { mutableStateOf("") }
    var password by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    var byCode by remember { mutableStateOf(true) }
    var code by remember { mutableStateOf("") }
    var name by remember { mutableStateOf("") }
    fun join() {
        val target = picked
        if (busy || (target == null && address.isBlank())) return
        val personName = name.trim().ifEmpty { null }
        busy = true; error = null
        scope.launch {
            val ep = target ?: dev.endpointFor(address)
            error = if (ep == null) t("Type the address as shown on the other device, like 192.168.1.20:52011.")
            else if (byCode) dev.joinWithCode(ep, code, personName) else dev.join(ep, password, JoinAs.NewPerson(personName))
            busy = false
            if (error == null) { password = ""; code = "" }
        }
    }
    Card(padding = 16.dp, modifier = Modifier.testTag("joinGroup")) {
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Txt(t("Or join a group you already have"), 15f, FontWeight.SemiBold)
            Txt(t("On a device in the group, open Devices › Add a device and show a code. Pick that device here and type the code, or use the group password."), 13f, color = c.muted)
        }
        val nearby = dev.nearby
        if (nearby.isEmpty()) Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            if (dev.sync != null) CircularProgressIndicator(Modifier.size(12.dp), color = c.muted, strokeWidth = 1.5.dp)
            Txt(t("Looking for FaveShare on this network…"), 12f, color = c.muted)
        } else Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            for (p in nearby) Row(Modifier.fillMaxWidth().background(c.surface2, RoundedCornerShape(8.dp)).clickable { picked = p; address = "" }.padding(8.dp).testTag("join.peer.${p.name}"),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Ic(p.kind.icon(), c.ink, 16.dp)
                Txt(p.name, 13f, FontWeight.SemiBold, modifier = Modifier.weight(1f))
                p.shortCode?.let { Txt(it, 13f, FontWeight.Bold, family = Mono, letterSpacing = 1.5f) }
                Ic(if (picked == p) Icons.Filled.CheckCircle else Icons.Outlined.Circle, if (picked == p) c.primary else c.muted, 16.dp)
            }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            Txt(t("Address"), 12f, FontWeight.SemiBold, c.muted)
            Field(address, { address = it; if (it.isNotEmpty()) picked = null }, "192.168.1.20:52011", Modifier.weight(1f), mono = true, tag = "join.address")
        }
        Row(Modifier.fillMaxWidth().background(c.surface2, RoundedCornerShape(8.dp)).padding(2.dp)) {
            for ((label, isCode) in listOf(t("Code from that device") to true, t("Group password") to false)) {
                Box(Modifier.weight(1f).clip(RoundedCornerShape(6.dp)).background(if (byCode == isCode) c.surface else Color.Transparent).clickable { byCode = isCode }.padding(vertical = 5.dp).testTag(if (isCode) "join.method.code" else "join.method.password"),
                    contentAlignment = Alignment.Center) { Txt(label, 12.5f, if (byCode == isCode) FontWeight.SemiBold else FontWeight.Medium) }
            }
        }
        if (byCode) {
            Field(code, { code = it }, t("Code, like K7Q2-M9XD"), Modifier.fillMaxWidth(), mono = true, tag = "join.inviteCode", onSubmit = ::join)
            Field(name, { name = it }, t("Your name (if it's a family invite)"), Modifier.fillMaxWidth(), tag = "join.personName")
            Txt(t("Add my device codes make this Mac yours, with all your favorites. Invite family codes make you a new person who sees Team collections."), 12f, color = c.muted)
        } else {
            Field(password, { password = it }, t("Group password"), Modifier.fillMaxWidth(), password = true, tag = "join.password", onSubmit = ::join)
            Field(name, { name = it }, t("Your name, as others in the group will see it"), Modifier.fillMaxWidth(), tag = "join.personName")
            Txt(t("With the password you join as a new person: you see only Team collections. To make this Mac one of your devices, use a code from your other device."), 12f, color = c.muted)
        }
        error?.let { Box(Modifier.testTag("join.error")) { Txt(it, 13f, FontWeight.SemiBold, c.danger) } }
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End), verticalAlignment = Alignment.CenterVertically) {
            if (busy) CircularProgressIndicator(Modifier.size(14.dp), color = c.primary, strokeWidth = 2.dp)
            Pill(t("Join group"), PillKind.PRIMARY, enabled = !busy && (if (byCode) code.trim().length >= 8 else password.isNotEmpty()) && (picked != null || address.isNotBlank()), tag = "join.submit") { join() }
        }
    }
}
