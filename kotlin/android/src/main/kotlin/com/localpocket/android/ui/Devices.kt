package com.localpocket.android.ui

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Logout
import androidx.compose.material.icons.filled.*
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.localpocket.android.l10n.t
import com.localpocket.android.l10n.tf
import com.localpocket.android.model.AppModel
import com.localpocket.android.model.DeviceNames
import com.localpocket.android.model.Fmt
import com.localpocket.android.model.Outgoing
import com.localpocket.android.model.PasswordStrength
import com.localpocket.android.model.ToastTone
import com.localpocket.core.*
import com.localpocket.shared.theme.Fave
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** Devices tab: network/group status, Sync now, people and devices, add a device, password nudge. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun DevicesScreen(model: AppModel) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    val g = model.groupState
    var naming by remember { mutableStateOf<String?>(null) }
    var showAdd by remember { mutableStateOf(false) }
    var showAddMine by remember { mutableStateOf(false) }
    var showChangePassword by remember { mutableStateOf(false) }
    var removing by remember { mutableStateOf<DeviceInfo?>(null) }
    var removingPerson by remember { mutableStateOf<PersonGroup?>(null) }
    var leaving by remember { mutableStateOf(false) }
    var leavingShared by remember { mutableStateOf(false) }
    var showAddress by remember { mutableStateOf(false) }
    var refreshing by remember { mutableStateOf(false) }
    val paid = model.subscription.allowsPaidFeatures

    PullToRefreshBox(refreshing, { scope.launch { refreshing = true; model.syncNow(); refreshing = false } }) {
        Column(Modifier.fillMaxSize().background(c.bg).verticalScroll(rememberScrollState()).statusBarsPadding().padding(16.dp).testTag("devices.list"),
            verticalArrangement = Arrangement.spacedBy(12.dp)) {
            ScreenHeader(t("Devices"))
            if (g?.hasGroup == true && g.passwordChangeRecommended) NoteBanner(Icons.Filled.GppMaybe, t("A device was removed. Change the password so it cannot rejoin."), c.tang) {
                PillButton(t("Change it"), { showChangePassword = true }, prominent = true)
            }
            if (!paid) NoteBanner(Icons.Filled.PauseCircle, t("Sync is paused. Subscribe to keep your Mac and iPhone in sync."), c.tang, Modifier.testTag("devices.subscribe")) {
                PillButton(t("Subscribe"), { model.showPaywall = true }, prominent = true)
            } else StatusCard(model)
            val me = g?.members?.firstOrNull { it.isThisDevice }
            if (me != null && DeviceNames.isGeneric(me.name, android.os.Build.MODEL ?: "")) NoteBanner(Icons.Outlined.PhoneAndroid, t("Give this iPhone a name so your other devices can tell it apart."), c.primary) {
                PillButton(t("Name it"), { naming = "" }, prominent = true)
            }
            if (g != null && g.hasGroup) {
                val people = g.people
                SectionHeader(Icons.Filled.AccountCircle, c.primary, t("My devices"), t("Yours. They get all your favorites, including Only me."))
                people.firstOrNull { it.isMe }?.devices.orEmpty().forEach { m -> MemberCard(m, false, { naming = if (DeviceNames.isGeneric(m.name, android.os.Build.MODEL ?: "")) "" else m.name }) { removing = m } }
                PillButton(t("Add my device"), { if (model.requirePaid()) showAddMine = true }, icon = Icons.Outlined.AddToHomeScreen, tag = "devices.addMine")
                SectionHeader(Icons.Filled.People, c.mint, t("Shared group"), t("Other people. They see only Team collections, never your Only me favorites."))
                val others = people.filter { !it.isMe }
                if (others.isEmpty()) Txt(t("No one else yet. Invite someone below under Invite to shared group."), Ty.sub, c.muted)
                others.forEach { p ->
                    PersonHeader(p) { removingPerson = p }
                    p.devices.forEach { m -> MemberCard(m, true, {}) { removing = m } }
                }
                if (g.inShared) PillButton(t("Leave shared group"), { leavingShared = true }, icon = Icons.AutoMirrored.Filled.Logout, danger = true, tag = "devices.leaveShared")
            }
            if (paid) {
                if (g?.hasGroup != true) NearbySection(model, mine = true)
                NearbySection(model)
            }
            if (g?.hasGroup == true) YourNameRow(model)
            if (g?.hasGroup == false) BigButton(t("Join or create a group"), { if (model.requirePaid()) model.onboarding = com.localpocket.android.model.OnboardingEntry.WELCOME },
                icon = Icons.Outlined.QrCodeScanner, tag = "devices.joinOrCreate")
            else BigButton(t("Add a device"), { if (model.requirePaid()) showAdd = true }, kind = BigKind.GHOST, icon = Icons.Filled.AddCircle, tag = "devices.add")
            if (g?.hasGroup == true) {
                LinkButton(t("Not connecting? Enter the Mac's address"), { if (model.requirePaid()) showAddress = true }, tag = "devices.address")
                LinkButton(t("Stop syncing this iPhone"), { leaving = true }, color = c.danger, tag = "devices.leave")
            }
            val mb = model.settings.phoneAutoDownloadMB
            NoteBanner(Icons.Outlined.Download, if (mb < 0) t("Every file downloads automatically on Wi-Fi.") else tf("Files over %lld MB download when you open them, so your phone stays light.", mb), c.sky)
            NoteBanner(Icons.Filled.Wifi, t("Sync runs only on your own network. This iPhone syncs on Wi-Fi, never on mobile data."), c.mint)
            TrustFootnote(Modifier.align(Alignment.CenterHorizontally).padding(top = 4.dp))
        }
    }

    if (showAdd) AddDeviceSheet(model) { showAdd = false }
    if (showAddMine) AddMineSheet(model, { showAddMine = false; showAdd = true }) { showAddMine = false }
    if (showChangePassword) ChangePasswordSheet(model) { showChangePassword = false }
    if (showAddress) ManualAddressSheet({ showAddress = false }) { e -> scope.launch { model.connect(e) } }
    naming?.let { cur ->
        PromptDialog(t("Name this iPhone"), t("Your other devices and your team see this name."), cur, t("Save"), { scope.launch { model.renameThisDevice(it) } }, { naming = null }, "devices.deviceName")
    }
    removing?.let { d ->
        ConfirmDialog(tf("Remove %@?", d.name), t("Sync stops right away. Favorites already on that device stay there and cannot be erased from here. Change the group password next so it cannot rejoin."),
            t("Remove"), { scope.launch { model.removeDevice(d) } }, { removing = null })
    }
    removingPerson?.let { p ->
        ConfirmDialog(tf("Remove %@ and all their devices?", p.name ?: t("this person")),
            t("All of their devices stop syncing with the group. What they already have stays on their devices. Change the group password next so they cannot rejoin with it."),
            t("Remove"), { scope.launch { try { model.core.removePerson(p.id); model.reloadGroup() } catch (e: CoreError) { model.showError(e) } } }, { removingPerson = null })
    }
    if (leavingShared) ConfirmDialog(t("Leave the shared group?"), t("All your devices leave together and stay linked to each other. The others keep what they already have."),
        t("Leave shared group"), {
            scope.launch {
                try { model.core.leaveSharedGroup(); model.reloadGroup(); model.show(t("You left the shared group. Your devices are still linked.")) } catch (e: CoreError) { model.showError(e) }
            }
        }, { leavingShared = false })
    if (leaving) ConfirmDialog(t("Stop syncing this iPhone?"),
        t("This iPhone stops syncing with your other devices, like your Mac, and with your team. Favorites already on it stay. To sync again, scan a code from your Mac or accept an invitation."),
        t("Stop syncing"), {
            scope.launch {
                try { model.core.leaveGroup(); model.reloadGroup(); model.show(t("This iPhone stopped syncing. Its favorites stay here.")) } catch (e: CoreError) { model.showError(e) }
            }
        }, { leaving = false })
}

@Composable
private fun StatusCard(model: AppModel) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    val allowed by model.sync.networkAllowed.collectAsState()
    var syncing by remember { mutableStateOf(false) }
    val other = model.groupState?.members?.firstOrNull { !it.isThisDevice }
    Card(padding = 16.dp) {
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
            Radar(if (allowed) Icons.Filled.Wifi else Icons.Filled.WifiOff, if (allowed) c.mint else c.tang, allowed && syncing, 48.dp)
            Column(Modifier.weight(1f)) {
                Txt(if (allowed) t("Connected on Wi-Fi") else t("Not on Wi-Fi"), Ty.headline, modifier = Modifier.testTag("devices.status"))
                val line = when {
                    !allowed -> t("Sync is waiting for Wi-Fi. Everything you saved still works offline.")
                    other == null -> t("No other device yet. Add your Mac to start syncing.")
                    other.online -> tf("Your %@ is nearby. Changes sync in a moment, encrypted.", other.name)
                    model.syncStatus.pendingChanges > 0 -> tf("%@ is away. %lld changes wait until it's back.", other.name, model.syncStatus.pendingChanges)
                    else -> tf("%@ is away. Open FaveShare on it to catch up.", other.name)
                }
                Txt(line, Ty.sub, c.muted)
            }
        }
        PillButton(if (syncing) t("Syncing…") else t("Sync now"), {
            scope.launch { syncing = true; model.syncNow(); delay(900); syncing = false }
        }, prominent = true, enabled = allowed, icon = Icons.Filled.Sync, tag = "devices.syncNow")
    }
}

@Composable
private fun SectionHeader(icon: ImageVector, tint: Color, title: String, subtitle: String) {
    Row(Modifier.padding(top = 8.dp).semantics(mergeDescendants = true) { heading() }, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Box(Modifier.size(28.dp).background(tint.copy(alpha = 0.10f), RoundedCornerShape(7.dp)), Alignment.Center) { Icon(icon, null, Modifier.size(17.dp), tint = tint) }
        Column { Txt(title, Ty.headline); Txt(subtitle, Ty.foot, Fave.colors.muted) }
    }
}

@Composable
private fun PersonHeader(p: PersonGroup, onRemove: () -> Unit) {
    val title = if (p.isMe) (p.name?.let { tf("You (%@)", it) } ?: t("You")) else (p.name ?: t("Teammate"))
    var menu by remember { mutableStateOf(false) }
    Row(Modifier.padding(top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        Icon(if (p.isMe) Icons.Filled.Person else Icons.Outlined.Person, null, Modifier.size(17.dp), tint = Fave.colors.ink)
        Spacer(Modifier.width(6.dp))
        Txt(title, Ty.subSemi, modifier = Modifier.weight(1f).semantics { heading() })
        if (!p.isMe) Box {
            IconButton({ menu = true }, Modifier.semantics { contentDescription = tf("Options for %@", title) }) { Icon(Icons.Filled.MoreHoriz, null, tint = Fave.colors.muted) }
            DropdownMenu(menu, { menu = false }, containerColor = Fave.colors.surface) {
                DropdownMenuItem({ Text(tf("Remove %@ and their devices", title), color = Fave.colors.danger) }, { menu = false; onRemove() })
            }
        }
    }
}

@Composable
private fun MemberCard(m: DeviceInfo, shared: Boolean, onRename: () -> Unit, onRemove: () -> Unit) {
    val c = Fave.colors
    val tint = if (m.isThisDevice) c.primary else if (m.online) c.ink else c.muted
    var menu by remember { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth().background(c.surface, RadiusL).border(1.dp, c.line, RadiusL).padding(start = 12.dp, end = 4.dp, top = 12.dp, bottom = 12.dp)
        .testTag("member.${m.name}"), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        DeviceTile(m.kind, tint)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                Txt(m.name, Ty.body.copy(fontWeight = FontWeight.SemiBold), maxLines = 2, modifier = Modifier.weight(1f, fill = false))
                Txt(if (shared) t("Team") else t("My device"), Ty.caption.copy(fontSize = 11.sp, fontWeight = FontWeight.SemiBold), c.muted,
                    Modifier.background(c.surface2, RoundedCornerShape(4.dp)).border(1.dp, c.line, RoundedCornerShape(4.dp)).padding(horizontal = 6.dp, vertical = 2.dp))
            }
            Row(horizontalArrangement = Arrangement.spacedBy(5.dp), verticalAlignment = Alignment.CenterVertically) {
                if (!m.isThisDevice) Box(Modifier.size(6.dp).background(if (m.online) c.mint else c.muted.copy(alpha = 0.6f), CircleShape))
                Txt(if (m.isThisDevice) (m.favoriteCount?.let { tf("This iPhone · %lld favorites", it) } ?: t("This iPhone")) else Fmt.memberLine(m), Ty.sub, c.muted)
            }
        }
        if (m.isThisDevice) IconButton(onRename, Modifier.testTag("devices.rename")) { Icon(Icons.Outlined.Edit, t("Rename this iPhone"), tint = c.muted) }
        else Box {
            IconButton({ menu = true }, Modifier.testTag("member.menu.${m.name}")) { Icon(Icons.Filled.MoreHoriz, tf("Options for %@", m.name), tint = c.muted) }
            DropdownMenu(menu, { menu = false }, containerColor = c.surface) {
                DropdownMenuItem({ Text(t("Remove from group"), color = c.danger) }, { menu = false; onRemove() }, Modifier.testTag("member.remove"))
            }
        }
    }
}

/** The name teammates see for this person. */
@Composable
fun YourNameRow(model: AppModel) {
    val scope = rememberCoroutineScope()
    val current = model.groupState?.myPersonName
    var editing by remember { mutableStateOf(false) }
    var name by remember { mutableStateOf("") }
    fun save() {
        val n = name.trim(); if (n.isEmpty()) return
        scope.launch {
            try { model.core.setPersonName(n); editing = false; model.reloadGroup(); model.show(tf("Teammates now see you as %@", n)) } catch (e: CoreError) { model.showError(e) }
        }
    }
    Card(padding = 14.dp) {
        Txt(t("Your name in the team"), Ty.headline)
        Txt(t("Teammates see it next to your devices and on favorites you add to Team collections."), Ty.foot, Fave.colors.muted)
        if (editing || current == null) Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            Field(name, { name = it }, t("Your name"), Modifier.weight(1f), tag = "devices.personName", onDone = ::save)
            PillButton(t("Save"), ::save, prominent = true, enabled = name.isNotBlank())
        } else Row(verticalAlignment = Alignment.CenterVertically) {
            Txt(current, Ty.body.copy(fontWeight = FontWeight.SemiBold), modifier = Modifier.weight(1f))
            PillButton(t("Change"), { name = current; editing = true })
        }
    }
}

/** "Add a device": steps, the group password (revealed on demand) and the invite code / QR. */
@Composable
fun AddDeviceSheet(model: AppModel, onDismiss: () -> Unit) {
    val c = Fave.colors
    var password by remember { mutableStateOf<String?>(null) }
    var loaded by remember { mutableStateOf(false) }
    var revealed by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) { password = runCatching { model.core.revealPassword() }.getOrNull(); loaded = true }
    FaveSheet(onDismiss, full = true) {
        Txt(t("Add a device"), Ty.title3)
        if (model.groupState?.autoPassword == true) {
            Step(1, t("Install FaveShare on your other device and open it on the same Wi-Fi."))
            Step(2, t("Show a code here and scan it there. It becomes one of your devices."))
            DeviceCode(model)
            NoteBanner(Icons.Outlined.PersonAdd, t("To add someone else, close this and tap Invite next to their device under Invite to shared group."), c.sky)
        } else {
            Step(1, t("Install FaveShare on the other device."))
            Step(2, t("Open it on the same Wi-Fi and choose to join."))
            Step(3, t("Enter your group password there:"))
            val pw = password
            if (pw != null) Row(Modifier.fillMaxWidth().background(c.surface2, Radius).border(1.dp, c.line, Radius).padding(14.dp), verticalAlignment = Alignment.CenterVertically) {
                SelectionContainer(Modifier.weight(1f)) {
                    Txt(if (revealed) pw else "•".repeat(maxOf(10, pw.length)), Ty.title3.copy(fontFamily = FontFamily.Monospace), modifier = Modifier.testTag("password.value"))
                }
                PillButton(if (revealed) t("Hide") else t("Show"), { revealed = !revealed }, tag = "password.reveal")
            } else if (loaded) NoteBanner(Icons.Outlined.KeyOff, t("The password isn't stored on this iPhone. Look it up on the device where you created the group."), c.tang)
            Txt(t("The password is used only to join. It never leaves your devices."), Ty.foot, c.muted)
            Step(4, t("Or skip the password: show a code here and scan it on the new device."))
            DeviceCode(model)
        }
        BigButton(t("Done"), onDismiss)
    }
}

@Composable
private fun DeviceCode(model: AppModel) {
    val c = Fave.colors
    val platform = LocalPlatform.current
    val scope = rememberCoroutineScope()
    var invite by remember { mutableStateOf<Invite?>(null) }
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    val members = model.groupState?.members?.map { it.id }.orEmpty()
    var known by remember { mutableStateOf(members) }
    LaunchedEffect(members) {
        if (invite != null && known.isNotEmpty() && members.any { it !in known }) invite = null
        known = members
    }
    LaunchedEffect(invite) { while (invite != null) { now = System.currentTimeMillis(); delay(1000) } }
    fun make(mine: Boolean) = scope.launch { try { invite = model.core.newInvite(mine) } catch (e: CoreError) { model.showError(e) } }
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        PillButton(t("Add my device"), { make(true) }, prominent = invite?.myDevice != false, icon = Icons.Outlined.AddToHomeScreen, tag = "devices.inviteMine")
        PillButton(t("Invite family"), { make(false) }, prominent = invite?.myDevice == false, icon = Icons.Outlined.PersonAdd, tag = "devices.inviteFamily")
    }
    val inv = invite ?: return
    if (inv.expiresAtMs > now) {
        val left = ((inv.expiresAtMs - now) / 1000).toInt()
        Column(Modifier.fillMaxWidth().background(c.surface2, RadiusL).border(1.dp, c.line, RadiusL).padding(14.dp), horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(10.dp)) {
            val host = platform.lanAddress
            val url = host?.let { inv.url(it) }
            if (url != null) {
                val qr = remember(url) { com.localpocket.android.platform.QrCodes.bitmap(url, 360) }
                Image(qr, t("QR code"), Modifier.size(196.dp).background(Color.White, RoundedCornerShape(14.dp)).padding(8.dp).testTag("devices.qr"), filterQuality = FilterQuality.None)
            }
            SelectionContainer { Text(inv.code, Modifier.testTag("devices.deviceCode"), style = Ty.title2.copy(fontFamily = FontFamily.Monospace, letterSpacing = 3.sp), color = c.ink) }
            Txt(tf("Valid for %@", "${left / 60}:${"%02d".format(left % 60)}"), Ty.foot, c.muted)
            Txt(if (inv.myDevice) t("Scan it with your new device, or pick this iPhone there and type the code. It gets all your favorites, including Only me ones.")
                else t("Scan it with their iPhone, or they pick this iPhone and type the code. They join as a new person and see only Team collections."), Ty.foot, c.muted)
            Txt(t("Keep FaveShare open here until they have joined."), Ty.footSemi, c.tang)
        }
    } else Txt(t("The code expired. Show a new one when you're ready."), Ty.foot, c.muted)
}

@Composable
private fun Step(n: Int, text: String) {
    val c = Fave.colors
    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Box(Modifier.size(26.dp).background(c.primarySoft, CircleShape).border(1.dp, c.primary.copy(alpha = 0.3f), CircleShape), Alignment.Center) { Txt("$n", Ty.subSemi, c.primary) }
        Txt(text, Ty.body, modifier = Modifier.weight(1f).padding(top = 2.dp))
    }
}

/** New group password with a strength meter. */
@Composable
fun ChangePasswordSheet(model: AppModel, onDismiss: () -> Unit) {
    val scope = rememberCoroutineScope()
    var password by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    FaveSheet(onDismiss) {
        Txt(t("New group password"), Ty.title3)
        Txt(t("Your other devices learn it automatically. A removed device can't use the old one to rejoin."), Ty.sub, Fave.colors.muted)
        PasswordField(password, { password = it })
        StrengthMeter(password)
        error?.let { ErrorLine(it) }
        BigButton(t("Change password"), {
            scope.launch {
                try { model.core.changePassword(password); onDismiss(); model.show(t("Password changed on all your devices")) } catch (e: CoreError) { error = e.message }
            }
        }, enabled = PasswordStrength.evaluate(password) != PasswordStrength.TOO_SHORT, tag = "password.change")
    }
}

/** "Add my device": nearby list in "my device" mode, with the QR code as a fallback. */
@Composable
fun AddMineSheet(model: AppModel, showCode: () -> Unit, onDismiss: () -> Unit) {
    FaveSheet(onDismiss) {
        NearbySection(model, mine = true)
        LinkButton(t("Not listed? Show a QR code instead"), showCode, tag = "addMine.qr")
        BigButton(t("Done"), onDismiss)
    }
}

/** Manual fallback for networks that block multicast. */
@Composable
fun ManualAddressSheet(onDismiss: () -> Unit, onDone: (PeerEndpoint) -> Unit) {
    var host by remember { mutableStateOf("") }
    var port by remember { mutableStateOf("47600") }
    var error by remember { mutableStateOf<String?>(null) }
    FaveSheet(onDismiss) {
        Txt(t("Enter the Mac's address"), Ty.title3)
        Txt(t("On your Mac, open FaveShare > Devices. The address looks like 192.168.1.20:47600."), Ty.sub, Fave.colors.muted)
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Field(host, { host = it }, "192.168.1.20", Modifier.weight(1f), tag = "address.host", keyboard = KeyboardType.Uri, autoCorrect = false)
            Field(port, { port = it }, t("Port"), Modifier.width(100.dp), tag = "address.port", keyboard = KeyboardType.Number)
        }
        error?.let { ErrorLine(it) }
        BigButton(t("Continue"), {
            val e = AddressParser.parse(host, port)
            if (e == null) error = t("Check the address and port.") else { onDismiss(); onDone(e) }
        }, tag = "address.continue")
    }
}

/** Accepts "host", "host:port" or "[v6]:port" (port of ManualAddressSheet.parse). */
object AddressParser {
    fun parse(raw: String, portText: String): PeerEndpoint? {
        var h = raw.trim()
        var p = portText.trim().toIntOrNull()
        if (h.startsWith("[") && h.contains("]")) {
            val close = h.indexOf(']')
            val rest = h.substring(close + 1)
            if (rest.startsWith(":")) p = rest.drop(1).toIntOrNull()
            h = h.substring(1, close)
        } else if (h.count { it == ':' } == 1) {
            p = h.substringAfter(':').toIntOrNull()
            h = h.substringBefore(':')
        }
        if (h.isEmpty() || h.contains(' ') || p == null || p !in 1..65535) return null
        return PeerEndpoint(h, p, t("Mac"), DeviceKind.MAC, null, null)
    }
}

/** Devices on this Wi-Fi with an Invite / Add button. */
@Composable
fun NearbySection(model: AppModel, mine: Boolean = false, showsHeader: Boolean = true) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    val allowed by model.sync.networkAllowed.collectAsState()
    LaunchedEffect(Unit) { model.reloadNearby() }
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        if (showsHeader) SectionHeader(if (mine) Icons.Outlined.AddToHomeScreen else Icons.Outlined.PersonAdd, if (mine) c.primary else c.sky,
            if (mine) t("Add my device") else t("Invite to shared group"),
            if (mine) t("Link another of your own devices on this Wi-Fi. Tap Add, then Accept on that device. Everything syncs, including Only me.")
            else t("Invite someone on this Wi-Fi to share Team collections. They tap Accept on their device."))
        when {
            !allowed -> Txt(t("Connect to Wi-Fi to see devices nearby."), Ty.sub, c.muted)
            model.nearby.isEmpty() -> Row(Modifier.testTag("nearby.empty"), horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                CircularProgressIndicator(Modifier.size(16.dp), color = c.muted, strokeWidth = 2.dp)
                Txt(t("Looking for devices… Open FaveShare on the other device, on the same Wi-Fi."), Ty.sub, c.muted)
            }
            else -> model.nearby.forEach { d ->
                Row(Modifier.fillMaxWidth().background(c.surface, RadiusL).border(1.dp, c.line, RadiusL).padding(12.dp),
                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    DeviceTile(d.kind, c.ink)
                    Column(Modifier.weight(1f)) {
                        Txt(d.model, Ty.body.copy(fontWeight = FontWeight.SemiBold))
                        Txt(listOfNotNull(d.shortCode?.let { tf("Code %@", it) }, if (d.inOtherGroup) t("In another group") else null).joinToString(" · "), Ty.sub, c.muted)
                    }
                    PillButton(if (mine) t("Add") else t("Invite"), { scope.launch { model.invite(d, mine) } }, prominent = true, enabled = model.outgoing == null,
                        tag = if (mine) "nearby.add.${d.id}" else "nearby.invite.${d.id}")
                }
            }
        }
    }
}

/** The inviting side: the number to compare, then the answer. */
@Composable
fun InvitingSheet(model: AppModel, state: Outgoing) {
    val scope = rememberCoroutineScope()
    FaveSheet({ if (state.outcome != null) model.outgoing = null }, dismissable = state.outcome != null) {
        Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(18.dp)) {
            val o = state.outcome
            if (o != null) {
                Icon(if (o == InviteOutcome.JOINED) Icons.Filled.CheckCircle else Icons.Filled.Info, null, Modifier.size(48.dp), tint = if (o == InviteOutcome.JOINED) Fave.colors.mint else Fave.colors.tang)
                Txt(model.outcomeText(o, state.answeredName ?: state.model, state.mine), Ty.title3, modifier = Modifier.testTag("inviting.result"))
                BigButton(t("Done"), { model.outgoing = null }, tag = "inviting.done")
            } else {
                Radar(Icons.Filled.SettingsInputAntenna, Fave.colors.primary, true, 58.dp)
                Txt(tf("Waiting for %@…", state.model), Ty.title3)
                NumberBadge(state.invite.numberText)
                Txt(tf("Check that %@ shows the same number. If it doesn't, cancel.", state.model), Ty.sub, Fave.colors.muted)
                BigButton(t("Cancel invitation"), { scope.launch { model.cancelOutgoing(state) } }, kind = BigKind.GHOST, tag = "inviting.cancel")
            }
        }
    }
}

/** The invited side: who invites, the number, Accept or Decline. */
@Composable
fun InvitePromptSheet(model: AppModel, invite: IncomingInvite) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    var name by remember(invite.id) { mutableStateOf(model.groupState?.myPersonName ?: "") }
    var working by remember { mutableStateOf(false) }
    fun answer(accept: Boolean) {
        if (accept && !model.requirePaid()) return
        working = true
        scope.launch { model.answerInvite(invite, accept, name); working = false }
    }
    FaveSheet({ }, full = true, dismissable = false) {
        Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(16.dp)) {
            DeviceTile(invite.fromKind, c.primary)
            Txt(if (invite.mine) tf("%@ wants to add this iPhone as one of its own devices", invite.fromName) else tf("%@ invites you to join their shared group", invite.fromName),
                Ty.title3, modifier = Modifier.testTag("invite.title"))
            if (invite.people.isNotEmpty() && !invite.mine) Txt(tf("Team: %@", Fmt.list(invite.people)), Ty.sub, c.muted)
            NumberBadge(invite.numberText)
            Txt(if (invite.mine) tf("Check that %@ shows the same number. Accept only if it is your own device and the number matches.", invite.fromName)
                else tf("Check that %@ shows the same number. Accept only if it does.", invite.fromName), Ty.sub, c.muted)
            if (invite.mine) NoteBanner(Icons.Filled.Sync, t("Both devices then share all favorites, including Only me."), c.primary)
            else NoteBanner(Icons.Filled.Lock, t("You'll share only Team collections. Your Only me favorites stay on your devices."), c.mint)
            leaveWarning(model.groupState, invite.mine)?.let { NoteBanner(Icons.Filled.CallSplit, it, c.tang, Modifier.testTag("invite.leaveWarning")) }
            if (!invite.mine) Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Txt(t("Your name in the team"), Ty.subSemi)
                Field(name, { name = it }, t("Your name"), tag = "invite.name")
            }
            BigButton(t("Accept"), { answer(true) }, enabled = !working, busy = working, tag = "invite.accept")
            LinkButton(t("Decline"), { answer(false) }, enabled = !working, tag = "invite.decline")
        }
    }
}

/** What accepting leaves behind, or null (port of InvitePromptSheet.leaveWarning). */
fun leaveWarning(g: GroupState?, mine: Boolean): String? {
    if (g == null || !g.hasGroup || g.removedFromGroup) return null
    if (mine) {
        val others = g.members.filter { !it.isThisDevice }
        if (others.isEmpty()) return null
        return tf("This iPhone leaves its current group first and stops syncing with %@. To link your own devices again, use Add my device.", Fmt.list(others.take(3).map { it.name }))
    }
    if (!g.inShared) return null
    val me = g.myPersonId ?: ""
    val mates = g.members.filter { !it.isThisDevice && (it.personId ?: me) != me }
    if (mates.isEmpty()) return null
    return tf("You leave your current shared group and stop syncing with %@. Your own devices stay linked.", Fmt.list(mates.take(3).map { it.name }))
}

@Suppress("unused") private val keep = ToastTone.OK
