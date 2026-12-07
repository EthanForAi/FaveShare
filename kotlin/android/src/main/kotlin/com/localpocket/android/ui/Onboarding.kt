package com.localpocket.android.ui

import androidx.activity.compose.BackHandler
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
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.localpocket.android.l10n.t
import com.localpocket.android.l10n.tf
import com.localpocket.android.model.AppModel
import com.localpocket.android.model.OnboardingEntry
import com.localpocket.core.*
import com.localpocket.shared.GetApp
import com.localpocket.shared.theme.Fave
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** Onboarding steps (same as the iPhone). */
sealed interface Step {
    data object Create : Step
    /** The group exists: now FaveShare on the other device. */
    data object GetOther : Step
    data class Nearby(val mine: Boolean) : Step
    data object AskToJoin : Step
}

/**
 * First launch: welcome → Add my device / Invite to shared group / Ask to join (nearby devices,
 * no password), or "This is my first device" → create a group; also the "This phone was removed" state.
 */
@Composable
fun OnboardingFlow(model: AppModel, entry: OnboardingEntry) {
    val path = remember { mutableStateListOf<Step>() }
    val top = path.lastOrNull()
    BackHandler(top != null && top != Step.GetOther) { path.removeAt(path.lastIndex) }
    val push: (Step) -> Unit = { path.add(it) }
    LaunchedEffect(top) { com.localpocket.core.ActivityLog.screen("Onboarding step ${when (top) { null -> if (entry == OnboardingEntry.REMOVED) "removed" else "welcome"; Step.Create -> "create"; Step.GetOther -> "group created (get it on the other device)"; is Step.Nearby -> if (top.mine) "add my device" else "invite nearby"; Step.AskToJoin -> "ask to join"; else -> top.toString() }}") }
    Box(Modifier.fillMaxSize().background(Fave.colors.bg)) {
        when (top) {
            null -> WelcomeStep(model, entry == OnboardingEntry.REMOVED, push)
            Step.Create -> CreateGroupStep(model, push)
            Step.GetOther -> GetOtherDeviceStep(model)
            is Step.Nearby -> NearbyStep(model, top.mine)
            Step.AskToJoin -> AskToJoinStep(model)
        }
        if (top != null && top != Step.GetOther) IconButton({ path.removeAt(path.lastIndex) }, Modifier.statusBarsPadding().padding(4.dp).testTag("onboarding.back")) {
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
        BigButton(t("Add my device"), { if (model.requirePaid()) push(Step.Nearby(true)) }, icon = Icons.Outlined.AddToHomeScreen, tag = "onboarding.addMine")
        BigButton(t("Invite to shared group"), { if (model.requirePaid()) push(Step.Nearby(false)) }, kind = BigKind.GHOST, icon = Icons.Outlined.PersonAdd, tag = "onboarding.nearby")
        BigButton(t("Ask to join"), { if (model.requirePaid()) push(Step.AskToJoin) }, kind = BigKind.GHOST, icon = Icons.Outlined.WavingHand, tag = "onboarding.askToJoin")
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

/** Ask to join someone's shared group on this Wi-Fi: type your name, tap Ask to join. */
@Composable
private fun AskToJoinStep(model: AppModel) {
    var name by remember { mutableStateOf(model.groupState?.myPersonName ?: "") }
    StepPage({
        Headline(t("Ask to join"))
        Lead(t("Join someone's shared group on this Wi-Fi. Tap Ask to join, check that both screens show the same number, and they tap Accept."))
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Txt(t("Your name in the team"), Ty.subSemi)
            Field(name, { name = it }, t("Your name"), tag = "askJoin.name")
        }
        AskToJoinList(model, name)
        TrustFootnote(Modifier.padding(top = 6.dp))
    }) {}
}

@Composable
private fun CreateGroupStep(model: AppModel, push: (Step) -> Unit) {
    val scope = rememberCoroutineScope()
    var name by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    StepPage({
        LogoMark(56.dp)
        Headline(t("Create your sync group"))
        Lead(t("Then add your other devices and invite family from Devices."))
        Txt(t("Your name (optional, for a team)"), Ty.subSemi)
        Field(name, { name = it }, t("As teammates will see it"), tag = "onboarding.createName")
        error?.let { ErrorLine(it) }
    }) {
        BigButton(t("Create group"), {
            busy = true
            scope.launch {
                val e = model.createGroup(name)
                busy = false
                if (e != null) error = e else push(Step.GetOther)
            }
        }, enabled = !busy, tag = "onboarding.create")
    }
}

/** The group exists: now FaveShare on the other device. An address to type there, or send the link. */
@Composable
private fun GetOtherDeviceStep(model: AppModel) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    val platform = LocalPlatform.current
    // The link was sent, so leaving is "Done", not "Skip".
    var sent by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) { model.reloadGroup() }
    StepPage({
        Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.Filled.CheckCircle, null, Modifier.size(18.dp), tint = c.mint)
            Txt(t("Your group is ready"), Ty.subSemi, c.mint)
        }
        Headline(t("Get FaveShare on your other device"))
        Lead(t("Save it on one, find it on the other."))
        Row(Modifier.fillMaxWidth().padding(vertical = 8.dp), Arrangement.spacedBy(14.dp, Alignment.CenterHorizontally), Alignment.CenterVertically) {
            Icon(Icons.Outlined.Smartphone, null, Modifier.size(56.dp), tint = c.primary)
            Icon(Icons.Outlined.SyncAlt, null, Modifier.size(24.dp), tint = c.muted)
            Icon(Icons.Outlined.Computer, null, Modifier.size(64.dp), tint = c.primary)
        }
        Card {
            GetAppAddress()
            HorizontalDivider(color = c.line)
            Txt(t("Install FaveShare and open it on the same Wi-Fi."), Ty.sub)
            Txt(t("Then add it here: Devices › Add my device."), Ty.sub)
        }
    }) {
        BigButton(t("Send link"), { platform.shareText(GetApp.URL); sent = true }, icon = Icons.Filled.Share, tag = "getApp.send")
        BigButton(if (sent) t("Done") else t("Skip"), { scope.launch { model.finishOnboarding() } }, kind = BigKind.GHOST, tag = "onboarding.open")
    }
}
