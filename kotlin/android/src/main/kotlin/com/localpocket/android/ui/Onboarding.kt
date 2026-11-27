package com.localpocket.android.ui

import android.Manifest
import android.content.pm.PackageManager
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.*
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import com.localpocket.android.l10n.t
import com.localpocket.android.l10n.tf
import com.localpocket.android.model.AppModel
import com.localpocket.android.model.OnboardingEntry
import com.localpocket.android.model.PasswordStrength
import com.localpocket.core.*
import com.localpocket.shared.theme.Fave
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** Onboarding steps (same as the iPhone). */
sealed interface Step {
    data object LocalNetwork : Step
    data object Find : Step
    data class Password(val endpoint: PeerEndpoint) : Step
    data object Create : Step
    data class Joined(val created: Boolean) : Step
    data object Scan : Step
    data class InviteName(val invite: ScannedInvite) : Step
    data class Nearby(val mine: Boolean) : Step
}

/** First launch: welcome → scan / nearby / local network → find → password → "You are in"; or create a group. */
@Composable
fun OnboardingFlow(model: AppModel, entry: OnboardingEntry) {
    val path = remember { mutableStateListOf<Step>() }
    LaunchedEffect(model.pendingInvite) {
        val inv = model.pendingInvite ?: return@LaunchedEffect
        if (inv.myDevice) { path.clear(); path.add(Step.Scan) } else { model.pendingInvite = null; path.clear(); path.add(Step.InviteName(inv)) }
    }
    val top = path.lastOrNull()
    BackHandler(top != null && top !is Step.Joined) { path.removeAt(path.lastIndex) }
    val push: (Step) -> Unit = { path.add(it) }
    Box(Modifier.fillMaxSize().background(Fave.colors.bg)) {
        when (top) {
            null -> WelcomeStep(model, entry == OnboardingEntry.REMOVED, push)
            Step.LocalNetwork -> LocalNetworkStep(push)
            Step.Find -> FindStep(model, push)
            is Step.Password -> PasswordStep(model, top.endpoint, push)
            Step.Create -> CreateGroupStep(model, push)
            is Step.Joined -> JoinedStep(model, top.created)
            Step.Scan -> ScanStep(model, push)
            is Step.InviteName -> InviteNameStep(model, top.invite, push)
            is Step.Nearby -> NearbyStep(model, top.mine)
        }
        if (top != null && top !is Step.Joined) IconButton({ path.removeAt(path.lastIndex) }, Modifier.statusBarsPadding().padding(4.dp).testTag("onboarding.back")) {
            Icon(Icons.AutoMirrored.Filled.ArrowBack, t("Back"), tint = Fave.colors.ink)
        }
    }
}

/** Shared page frame: content top, actions bottom. */
@Composable
fun StepPage(content: @Composable ColumnScope.() -> Unit, actions: @Composable ColumnScope.() -> Unit) {
    Column(Modifier.fillMaxSize().systemBarsPadding().imePadding()) {
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(horizontal = 24.dp).padding(top = 40.dp, bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp), content = content)
        Column(Modifier.padding(horizontal = 24.dp).padding(bottom = 16.dp), verticalArrangement = Arrangement.spacedBy(8.dp), content = actions)
    }
}

@Composable
fun Headline(text: String) = Text(text, Modifier.semantics { heading() }, style = Ty.largeTitle, color = Fave.colors.ink)

@Composable
fun Lead(text: String) = Txt(text, Ty.body, Fave.colors.muted)

@Composable
private fun WelcomeStep(model: AppModel, removed: Boolean, push: (Step) -> Unit) {
    val c = Fave.colors
    StepPage({
        if (removed) NoteBanner(Icons.Filled.PersonOff, t("This iPhone was removed from its group. Favorites saved here stay on this iPhone."), c.tang, Modifier.testTag("onboarding.removedNotice"))
        Spacer(Modifier.height(if (removed) 4.dp else 20.dp))
        LogoMark(64.dp)
        Headline(t("Your favorites on your Mac and iPhone"))
        Lead(t("Save the text, photos and files you reuse. They sync over your own Wi-Fi. No account, no cloud."))
        Column(Modifier.padding(top = 8.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Feature(Icons.Filled.Star, c.sun, t("Keep what you reuse, in collections"))
            Feature(Icons.Filled.Wifi, c.mint, t("Syncs device to device, encrypted"))
            Feature(Icons.Filled.Share, c.primary, t("Share to WeChat, WhatsApp, Mail in two taps"))
        }
        TrustFootnote(Modifier.padding(top = 6.dp))
    }) {
        BigButton(t("Scan a code"), { if (model.requirePaid()) push(Step.Scan) }, icon = Icons.Outlined.QrCodeScanner, tag = "onboarding.scan")
        BigButton(t("Add my device"), { if (model.requirePaid()) push(Step.Nearby(true)) }, kind = BigKind.GHOST, icon = Icons.Outlined.AddToHomeScreen, tag = "onboarding.addMine")
        BigButton(t("Invite to shared group"), { if (model.requirePaid()) push(Step.Nearby(false)) }, kind = BigKind.GHOST, icon = Icons.Outlined.PersonAdd, tag = "onboarding.nearby")
        LinkButton(t("This is my first device"), { push(Step.Create) }, tag = "onboarding.firstDevice")
    }
}

@Composable
private fun Feature(icon: ImageVector, tint: Color, text: String) {
    val c = Fave.colors
    Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(34.dp).background(c.surface, RoundedCornerShape(9.dp)).border(1.dp, c.line, RoundedCornerShape(9.dp)), Alignment.Center) { Icon(icon, null, Modifier.size(18.dp), tint = tint) }
        Txt(text, Ty.sub.copy(fontWeight = androidx.compose.ui.text.font.FontWeight.Medium))
    }
}

@Composable
private fun NearbyStep(model: AppModel, mine: Boolean) {
    StepPage({
        Headline(if (mine) t("Add my device") else t("Invite to shared group"))
        Lead(if (mine) t("Open FaveShare on your other iPhone or Mac, on the same Wi-Fi. Tap Add, check that both screens show the same number, and tap Accept there. Everything syncs, including Only me.")
            else t("Open FaveShare on their iPhone or Mac, on the same Wi-Fi. Tap Invite, check that both screens show the same number, and they tap Accept."))
        NearbySection(model, mine, showsHeader = false)
        TrustFootnote(Modifier.padding(top = 6.dp))
    }) {}
}

@Composable
private fun LocalNetworkStep(push: (Step) -> Unit) {
    StepPage({
        Radar(Icons.Filled.Lan, Fave.colors.sky)
        Headline(t("Let FaveShare see your devices"))
        Lead(t("iPhone asks once to let FaveShare find devices on your network. Choose Allow. Nothing goes to the internet."))
        Card {
            Label(Icons.Filled.Home, t("Only devices on this Wi-Fi"))
            Label(Icons.Filled.Lock, t("Encrypted, device to device"))
            Label(Icons.Filled.SignalCellularConnectedNoInternet0Bar, t("Never over mobile data"))
        }
    }) { BigButton(t("Continue"), { push(Step.Find) }, tag = "onboarding.continue") }
}

@Composable
private fun Label(icon: ImageVector, text: String) = Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
    Icon(icon, null, Modifier.size(18.dp), tint = Fave.colors.ink); Txt(text, Ty.subSemi)
}

@Composable
private fun FindStep(model: AppModel, push: (Step) -> Unit) {
    val c = Fave.colors
    val found by model.sync.discovered.collectAsState()
    val allowed by model.sync.networkAllowed.collectAsState()
    var manual by remember { mutableStateOf(false) }
    StepPage({
        Radar(Icons.Filled.Wifi)
        Headline(t("Finding your devices"))
        Lead(t("Open FaveShare on your other device and keep it on the same Wi-Fi."))
        if (!allowed) NoteBanner(Icons.Filled.WifiOff, t("Join a Wi-Fi network to find your devices. FaveShare never syncs over mobile data."), c.tang)
        found.forEach { e -> FoundDeviceRow(e) { push(Step.Password(e)) } }
        if (found.isEmpty()) Row(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
            CircularProgressIndicator(Modifier.size(18.dp), color = c.muted, strokeWidth = 2.dp); Txt(t("Looking on this Wi-Fi…"), Ty.sub, c.muted)
        } else Txt(t("Check that the code matches the one on that device."), Ty.foot, c.muted)
    }) { LinkButton(t("Not showing? Enter the Mac's address"), { manual = true }, tag = "onboarding.manual") }
    if (manual) ManualAddressSheet({ manual = false }) { push(Step.Password(it)) }
}

@Composable
private fun FoundDeviceRow(e: PeerEndpoint, onClick: () -> Unit) {
    val c = Fave.colors
    Row(Modifier.fillMaxWidth().clip(RadiusL).background(c.surface).border(1.dp, c.primary.copy(alpha = 0.45f), RadiusL).clickable(onClick = onClick).padding(14.dp)
        .testTag("onboarding.found"), horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
        DeviceTile(e.kind)
        Column(Modifier.weight(1f)) {
            Txt(e.name, Ty.headline)
            Txt(e.shortCode?.let { tf("Nearby on Wi-Fi · code %@", it) } ?: t("Nearby on Wi-Fi"), Ty.sub, c.muted)
        }
        Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null, tint = c.muted)
    }
}

@Composable
private fun PasswordStep(model: AppModel, endpoint: PeerEndpoint, push: (Step) -> Unit) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    var byCode by remember { mutableStateOf(true) }
    var code by remember { mutableStateOf("") }
    var name by remember { mutableStateOf("") }
    var password by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var joining by remember { mutableStateOf(false) }
    var lockedUntil by remember { mutableLongStateOf(0L) }
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(lockedUntil) { while (lockedUntil > System.currentTimeMillis()) { now = System.currentTimeMillis(); delay(1000) }; now = System.currentTimeMillis() }
    val codeOk = code.count { it.isLetterOrDigit() } >= 8
    val ready = !joining && (if (byCode) codeOk else password.isNotEmpty()) && lockedUntil <= now
    fun join() {
        if (!ready) return
        joining = true; error = null
        scope.launch {
            try {
                val n = name.trim().ifEmpty { null }
                if (byCode) model.core.joinWithInvite(endpoint, code, n) else model.core.join(endpoint, password, JoinAs.NewPerson(n))
                push(Step.Joined(false))
            } catch (e: CoreError) {
                if (e is CoreError.TooManyAttempts) lockedUntil = System.currentTimeMillis() + e.retryAfterSeconds * 1000L
                error = e.message
            } finally { joining = false }
        }
    }
    StepPage({
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
            DeviceTile(endpoint.kind)
            Column { Txt(endpoint.name, Ty.headline); endpoint.shortCode?.let { Txt(tf("Code %@", it), Ty.foot, c.muted) } }
        }
        Headline(if (byCode) t("Type the code") else t("Enter your group password"))
        Lead(if (byCode) t("On that device, open Devices › Add a device and show a code.") else t("You can see it on your Mac under Devices."))
        SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth().testTag("onboarding.choice")) {
            SegmentedButton(byCode, { byCode = true }, SegmentedButtonDefaults.itemShape(0, 2)) { Text(t("Code")) }
            SegmentedButton(!byCode, { byCode = false }, SegmentedButtonDefaults.itemShape(1, 2)) { Text(t("Group password")) }
        }
        if (byCode) {
            Field(code, { code = it }, "K7Q2-M9XD", tag = "onboarding.deviceCode", mono = true, capitalizeChars = true, autoCorrect = false, imeAction = ImeAction.Next)
            Field(name, { name = it }, t("Your name (if it's a family invite)"), tag = "onboarding.personName", imeAction = ImeAction.Go, onDone = ::join)
            Txt(t("An Add my device code makes this iPhone yours, with all your favorites. An Invite family code makes you a new person."), Ty.foot, c.muted)
        } else {
            PasswordField(password, { password = it }, onSubmit = ::join)
            Field(name, { name = it }, t("Your name, as others will see it"), tag = "onboarding.passwordName", imeAction = ImeAction.Go, onDone = ::join)
            Txt(t("With the password you join as a new person and see only Team collections. For your own iPhone, use a code instead."), Ty.foot, c.muted)
        }
        error?.let { ErrorLine(it, "onboarding.error") }
        if (lockedUntil > now) {
            val left = ((lockedUntil - now) / 1000).toInt()
            Txt(tf("Try again in %@", "${left / 60}:${"%02d".format(left % 60)}"), Ty.foot, c.muted)
        }
    }) { BigButton(if (joining) t("Joining…") else t("Join"), ::join, enabled = ready, busy = joining, tag = "onboarding.join") }
}

@Composable
private fun CreateGroupStep(model: AppModel, push: (Step) -> Unit) {
    val scope = rememberCoroutineScope()
    var name by remember { mutableStateOf("") }
    var password by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    StepPage({
        LogoMark(56.dp)
        Headline(t("Create your sync group"))
        Lead(t("Pick a password you'll type once on each of your devices. It never leaves them."))
        Txt(t("Your name (optional, for a team)"), Ty.subSemi)
        Field(name, { name = it }, t("As teammates will see it"), tag = "onboarding.createName")
        PasswordField(password, { password = it }, t("New group password"))
        StrengthMeter(password)
        error?.let { ErrorLine(it) }
    }) {
        BigButton(t("Create group"), {
            scope.launch {
                try { model.core.createGroup(password, name.trim().ifEmpty { null }); push(Step.Joined(true)) } catch (e: CoreError) { error = e.message }
            }
        }, enabled = PasswordStrength.evaluate(password) != PasswordStrength.TOO_SHORT, tag = "onboarding.create")
    }
}

@Composable
private fun JoinedStep(model: AppModel, created: Boolean) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    var count by remember { mutableIntStateOf(0) }
    var progress by remember { mutableFloatStateOf(0f) }
    LaunchedEffect(Unit) { model.reloadGroup(); progress = 1f }
    LaunchedEffect(model.libraryVersion) { count = runCatching { model.core.counts().all }.getOrDefault(0) }
    StepPage({
        Radar(Icons.Filled.Check, c.mint, false)
        Headline(if (created) t("Your group is ready") else t("You are in"))
        Lead(if (created) t("Now open FaveShare on your Mac and join with the same password. For your own Mac, choose Another of my devices and use the code from Devices › Add a device here.")
            else tf("Your %@ and this iPhone now trust each other.", model.otherDeviceName()))
        if (!created) Card {
            Txt(tf("%lld favorites on this iPhone", count), Ty.headline, modifier = Modifier.testTag("onboarding.count"))
            ProgressBar(progress, c.mint)
            Txt(t("Text and previews first. Big files download when you open them."), Ty.foot, c.muted)
        } else model.groupState?.shortCode?.let { code ->
            Card {
                Txt(t("On your Mac, pick the iPhone with this code:"), Ty.sub, c.muted)
                Text(code, Modifier.testTag("onboarding.code"), style = Ty.title2.copy(fontFamily = FontFamily.Monospace, fontSize = 28.sp, letterSpacing = 3.sp), color = c.primary)
            }
        }
    }) { BigButton(t("Open FaveShare"), { scope.launch { model.finishOnboarding() } }, tag = "onboarding.open") }
}

/** Scan the QR code another device shows under Devices › Add a device, then join with it. */
@Composable
private fun ScanStep(model: AppModel, push: (Step) -> Unit) {
    val c = Fave.colors
    val context = LocalContext.current
    val platform = LocalPlatform.current
    val scope = rememberCoroutineScope()
    var error by remember { mutableStateOf<String?>(null) }
    var joining by remember { mutableStateOf(false) }
    var handled by remember { mutableStateOf(false) }
    var camera by remember { mutableStateOf(if (!platform.cameraSupported) "unsupported" else if (ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) "ready" else "checking") }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { camera = if (it) "ready" else "denied" }
    suspend fun join(inv: ScannedInvite) {
        joining = true; error = null
        val e = InviteJoin.run(model, inv, null)
        joining = false
        if (e != null) { error = e; handled = false } else push(Step.Joined(false))
    }
    fun found(text: String) {
        if (handled) return
        val inv = ScannedInvite.parse(text) ?: run { error = t("That isn't a FaveShare code."); return }
        handled = true
        if (inv.myDevice) scope.launch { join(inv) } else push(Step.InviteName(inv))
    }
    LaunchedEffect(Unit) {
        model.pendingInvite?.let { inv -> model.pendingInvite = null; handled = true; join(inv); if (handled) return@LaunchedEffect }
        if (camera == "checking") ask.launch(Manifest.permission.CAMERA)
    }
    StepPage({
        Headline(t("Scan the code"))
        Lead(t("On your Mac or another iPhone in the group, open Devices › Add a device and show a code."))
        when (camera) {
            "ready" -> QrScanner(Modifier.fillMaxWidth().height(300.dp).clip(RadiusL).testTag("scan.camera")) { found(it) }
            "denied" -> NoteBanner(Icons.Filled.CameraAlt, t("FaveShare can't use the camera. Allow it in Settings, or type the code instead."), c.tang) {
                PillButton(t("Settings"), { platform.openAppSettings() })
            }
            "unsupported" -> NoteBanner(Icons.Filled.CameraAlt, t("The camera isn't available. Tap Type the code instead below."), c.tang)
            else -> Box(Modifier.fillMaxWidth().height(300.dp), Alignment.Center) { CircularProgressIndicator(color = c.primary) }
        }
        if (joining) Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp); Txt(t("Joining…"), Ty.sub, c.muted)
        }
        error?.let { ErrorLine(it, "scan.error") }
    }) {
        LinkButton(t("Paste the code"), {
            val clip = platform.readClipboard()
            val text = when (clip) { is com.localpocket.android.platform.PastedContent.Text -> clip.text; is com.localpocket.android.platform.PastedContent.Link -> clip.url; else -> null }
            if (text != null) found(text.trim()) else error = t("That isn't a FaveShare code.")
        }, tag = "scan.paste")
        LinkButton(t("Type the code instead"), { push(Step.LocalNetwork) }, tag = "scan.typeCode")
    }
}

/** After scanning a family invite: the name others in the group will see. */
@Composable
private fun InviteNameStep(model: AppModel, invite: ScannedInvite, push: (Step) -> Unit) {
    val scope = rememberCoroutineScope()
    var name by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var joining by remember { mutableStateOf(false) }
    StepPage({
        Headline(t("Your name"))
        Lead(t("You're joining as a new person. Others in the group see this name and the collections they share with everyone."))
        Field(name, { name = it }, t("Your name"), tag = "invite.name")
        error?.let { ErrorLine(it) }
    }) {
        BigButton(if (joining) t("Joining…") else t("Join"), {
            scope.launch {
                joining = true
                val e = InviteJoin.run(model, invite, name.trim().ifEmpty { null })
                if (e != null) error = e else push(Step.Joined(false))
                joining = false
            }
        }, enabled = !joining, busy = joining, tag = "invite.join")
    }
}

/** Join with a scanned invite; network errors are retried a few times. Returns an error message, or null on success. */
object InviteJoin {
    suspend fun run(model: AppModel, invite: ScannedInvite, name: String?, waitMs: Long = 2000): String? {
        var last: CoreError? = null
        for (attempt in 0 until 3) {
            try {
                model.core.joinWithInvite(invite.endpoint, invite.code, name)
                return null
            } catch (e: CoreError.Other) { last = e; if (attempt < 2) delay(waitMs) }
            catch (e: CoreError) { return e.message }
        }
        return last?.message ?: t("Couldn't reach that device. Make sure it is on the same Wi-Fi and FaveShare is open on it.")
    }
}
