package com.localpocket.android

import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.ComposeContentTestRule
import com.localpocket.android.l10n.Tr
import com.localpocket.android.model.AppModel
import com.localpocket.android.platform.PastedContent
import com.localpocket.android.platform.SyncControl
import com.localpocket.android.ui.FaveRoot
import com.localpocket.android.ui.Platform
import com.localpocket.core.PeerEndpoint
import com.localpocket.shared.fake.FakeCore
import com.localpocket.shared.state.SubscriptionState
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.launch
import java.util.Locale

import androidx.compose.ui.test.junit4.createComposeRule
import com.localpocket.core.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/**
 * Compose UI tests of joining and removal on the JVM (Robolectric, FakeCore): the same cases as
 * the instrumented ScreensUiTest ones, so they run without an emulator.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class JoinScreensTest {
    @get:Rule val rule = createComposeRule()

    @Test fun onboardingCreateGroup() {
        // Case: fresh phone: This is my first device → name (no password) → Create group → Send link → Done.
        // Expected: welcome shows the Android headline and no Scan button; no password field; "Your group is ready" and the Get FaveShare step with the address; Send link shares the link and turns Skip into Done; tabs after Done; the core has a group with that person name.
        val h = rule.launch(FakeCore("Pixel 9", DeviceKind.ANDROID, seed = false, hasGroup = false))
        rule.onNodeWithText("Your favorites on all your devices").assertIsDisplayed()
        assertTrue(rule.onAllNodesWithTag("onboarding.scan").fetchSemanticsNodes().isEmpty())
        rule.onNodeWithTag("onboarding.firstDevice").tap()
        rule.onNodeWithTag("onboarding.createName").performTextReplacement("Wen")
        assertTrue(rule.onAllNodesWithTag("password.field").fetchSemanticsNodes().isEmpty())
        rule.onNodeWithTag("onboarding.create").tap()
        rule.waitText("Your group is ready")
        rule.onNodeWithText("Get FaveShare on your other device").assertExists()
        rule.onNodeWithTag("getApp.address").assertTextEquals("faveshare.wiseengage.ai/get")
        rule.onNodeWithText("Skip").assertExists()
        assertTrue(rule.onAllNodesWithTag("onboarding.back").fetchSemanticsNodes().isEmpty())
        rule.onNodeWithTag("getApp.send").tap()
        assertEquals(listOf("https://faveshare.wiseengage.ai/get"), h.platform.shared)
        rule.waitText("Done")
        rule.onNodeWithTag("onboarding.open").tap()
        rule.waitUntil(5000) { h.model.onboarding == null }
        rule.onNodeWithTag("tab.favorites").assertIsDisplayed()
        val g = runBlocking { h.core.groupState() }
        assertTrue(g.hasGroup); assertEquals("Wen", g.myPersonName)
    }

    @Test fun skipTheGetFaveShareStep() {
        // Case: fresh phone creates its group and taps Skip.
        // Expected: onboarding closes, nothing was shared.
        val h = rule.launch(FakeCore("Pixel 9", DeviceKind.ANDROID, seed = false, hasGroup = false))
        rule.onNodeWithTag("onboarding.firstDevice").tap()
        rule.onNodeWithTag("onboarding.create").tap()
        rule.waitText("Skip")
        rule.onNodeWithTag("onboarding.open").tap()
        rule.waitUntil(5000) { h.model.onboarding == null }
        assertTrue(h.platform.shared.isEmpty())
    }

    @Test fun addMyDeviceHelpsWhenNothingIsNearby() {
        // Case: welcome → Add my device with nothing nearby → "Don't have FaveShare there yet? Get it" → Send link; then the iPhone appears.
        // Expected: the help opens in place with the address, Send link shares the link; when the iPhone appears its Add button replaces the help.
        val core = FakeCore("Pixel 9", DeviceKind.ANDROID, seed = false, hasGroup = false)
        val all = core.demoNearby
        core.demoNearby = emptyList()
        val h = rule.launch(core)
        rule.onNodeWithTag("onboarding.addMine").tap()
        rule.onNodeWithTag("nearby.empty").assertExists()
        assertTrue(rule.onAllNodesWithTag("getApp.address").fetchSemanticsNodes().isEmpty())
        rule.onNodeWithTag("getApp.help").tap()
        rule.onNodeWithTag("getApp.address").assertTextEquals("faveshare.wiseengage.ai/get")
        rule.onNodeWithTag("getApp.send").tap()
        assertEquals(listOf("https://faveshare.wiseengage.ai/get"), h.platform.shared)
        core.demoNearby = all
        runBlocking { h.model.reloadNearby() }
        rule.waitUntil(5000) { rule.onAllNodesWithTag("nearby.add.demo-iphone").fetchSemanticsNodes().isNotEmpty() }
        assertTrue(rule.onAllNodesWithTag("getApp.address").fetchSemanticsNodes().isEmpty())
    }

    @Test fun inviteAndNoWifiShowNoGetFaveShareHelp() {
        // Case: nothing nearby: Invite to shared group; and Add my device without Wi-Fi.
        // Expected: the help is only under Add my device, and not when the phone itself is off Wi-Fi.
        val core = FakeCore("Pixel 9", DeviceKind.ANDROID, seed = false, hasGroup = false)
        core.demoNearby = emptyList()
        val h = rule.launch(core)
        rule.onNodeWithTag("onboarding.nearby").tap()
        rule.onNodeWithTag("nearby.empty").assertExists()
        assertTrue(rule.onAllNodesWithTag("getApp.help").fetchSemanticsNodes().isEmpty())
        rule.onNodeWithTag("onboarding.back").tap()
        rule.onNodeWithTag("onboarding.addMine").tap()
        rule.onNodeWithTag("getApp.help").assertExists()
        h.sync.networkAllowed.value = false
        rule.waitText("Connect to Wi-Fi to see devices nearby.")
        assertTrue(rule.onAllNodesWithTag("getApp.help").fetchSemanticsNodes().isEmpty())
    }

    @Test fun onboardingAskToJoin() {
        // Case: Ask to join → name "Ben" → Ask to join the MacBook → the MacBook accepts.
        // Expected: only the MacBook (in a group) is listed; the waiting sheet shows 58; after Joined the sheet says so and onboarding closes.
        val h = rule.launch(FakeCore("Pixel 9", DeviceKind.ANDROID, seed = false, hasGroup = false))
        rule.onNodeWithTag("onboarding.askToJoin").tap()
        rule.onNodeWithTag("askJoin.name").performTextReplacement("Ben")
        rule.onNodeWithTag("askJoin.ask.demo-mac").assertExists()
        assertTrue(rule.onAllNodesWithTag("askJoin.ask.demo-iphone").fetchSemanticsNodes().isEmpty())
        rule.onNodeWithTag("askJoin.ask.demo-mac").tap()
        rule.waitText("Waiting for someone on MacBook Air…")
        rule.onNodeWithText("58").assertExists()
        h.core.simulateJoinAnswer(InviteOutcome.JOINED)
        rule.waitText("You joined the shared group on MacBook Air")
        rule.onNodeWithTag("asking.done").tap()
        rule.waitUntil(5000) { h.model.onboarding == null }
        assertEquals("Ben", runBlocking { h.core.groupState() }.myPersonName)
    }

    @Test fun devicesRenameAndNoPasswordUi() {
        // Case: Devices tab: rename this phone; look for the old password / Add a device / QR controls; open Add my device.
        // Expected: rename toast; no "Add a device", password or QR controls; Add my device lists nearby devices with Add and no QR fallback.
        val h = rule.launch()
        rule.onNodeWithTag("tab.devices").tap()
        rule.onNodeWithTag("devices.rename").tap()
        rule.onNodeWithTag("devices.deviceName").performTextReplacement("Kitchen phone")
        rule.onNodeWithTag("devices.deviceName.ok").tap()
        rule.waitToast("This phone is now “Kitchen phone”")
        for (tag in listOf("devices.add", "password.reveal", "devices.qr", "addMine.qr")) assertTrue(tag, rule.onAllNodesWithTag(tag).fetchSemanticsNodes().isEmpty())
        rule.onNodeWithTag("devices.addMine").performScrollTo().tap()
        rule.onNodeWithTag("nearby.add.demo-iphone").assertExists()
        assertTrue(rule.onAllNodesWithTag("addMine.qr").fetchSemanticsNodes().isEmpty())
        assertEquals("Kitchen phone", h.core.deviceName)
    }

    @Test fun deviceNameRowShowsAndRenames() {
        // Case: Devices tab with the team name "WenXu Mac": read the Device name row, then Change → "Kitchen phone" → Save.
        // Expected: row shows "Pixel 9" and the new description; team card has the "One name for all your devices…" text; after Save the row shows "Kitchen phone", toast "This phone is now “Kitchen phone”", team name still "WenXu Mac".
        val core = FakeCore("Pixel 9", DeviceKind.ANDROID)
        runBlocking { core.setPersonName("WenXu Mac") }
        val h = rule.launch(core)
        rule.onNodeWithTag("tab.devices").tap()
        rule.onNodeWithTag("devices.deviceNameValue").performScrollTo().assertTextEquals("Pixel 9")
        rule.onNodeWithText("Just this device. Your other devices keep their own names.").assertExists()
        rule.onNodeWithText("One name for all your devices. Teammates see it next to your devices and on favorites you add to Team collections.").assertExists()
        rule.onNodeWithTag("devices.changeDeviceName").tap()
        rule.onNodeWithTag("devices.deviceName").performTextReplacement("Kitchen phone")
        rule.onNodeWithTag("devices.deviceName.ok").tap()
        rule.waitToast("This phone is now “Kitchen phone”")
        rule.waitUntil(5000) { runCatching { rule.onNodeWithTag("devices.deviceNameValue").assertTextEquals("Kitchen phone") }.isSuccess }
        assertEquals("Kitchen phone", h.core.deviceName)
        assertEquals("WenXu Mac", runBlocking { h.core.groupState() }.myPersonName)
    }

    @Test fun nearbyEmptyHasNoSpinnerAndDevicesStillAppear() {
        // Case: Devices tab → Add my device with nobody new on the Wi-Fi; then the iPhone 17 comes online.
        // Expected: the static line "No new devices nearby. Open FaveShare on the other device, on the same Wi-Fi."
        // with no progress indicator; after the reload the iPhone is listed with Add and the line is gone.
        val core = FakeCore("Pixel 9", DeviceKind.ANDROID)
        val saved = core.demoNearby
        core.demoNearby = emptyList()
        val h = rule.launch(core)
        rule.onNodeWithTag("tab.devices").tap()
        rule.onNodeWithTag("devices.addMine").performScrollTo().tap()
        rule.waitUntil(5000) { rule.onAllNodesWithTag("nearby.empty").fetchSemanticsNodes().isNotEmpty() }
        // The line shows in the Devices tab's invite card and in the Add my device sheet: every copy has the new text.
        rule.onAllNodesWithTag("nearby.empty").assertAll(hasText("No new devices nearby. Open FaveShare on the other device, on the same Wi-Fi."))
        assertTrue("no spinner", rule.onAllNodes(hasProgressBarRangeInfo(androidx.compose.ui.semantics.ProgressBarRangeInfo.Indeterminate)).fetchSemanticsNodes().isEmpty())
        core.demoNearby = saved
        runBlocking { h.model.reloadNearby() }
        rule.waitUntil(5000) { rule.onAllNodesWithTag("nearby.add.demo-iphone").fetchSemanticsNodes().isNotEmpty() }
        assertTrue(rule.onAllNodesWithTag("nearby.empty").fetchSemanticsNodes().isEmpty())
    }

    @Test fun askToJoinEmptyHasNoSpinner() {
        // Case: first run → Ask to join with no shared group on the Wi-Fi; then the MacBook's group appears.
        // Expected: the static line "No shared group nearby. Open FaveShare on a device in it, on the same Wi-Fi."
        // with no progress indicator; after the reload the MacBook's Ask to join button shows and the line is gone.
        val core = FakeCore("Pixel 9", DeviceKind.ANDROID, seed = false, hasGroup = false)
        val saved = core.demoNearby
        core.demoNearby = emptyList()
        val h = rule.launch(core)
        rule.onNodeWithTag("onboarding.askToJoin").tap()
        rule.waitUntil(5000) { rule.onAllNodesWithTag("askJoin.empty").fetchSemanticsNodes().isNotEmpty() }
        rule.onNodeWithTag("askJoin.empty").assertTextEquals("No shared group nearby. Open FaveShare on a device in it, on the same Wi-Fi.")
        assertTrue("no spinner", rule.onAllNodes(hasProgressBarRangeInfo(androidx.compose.ui.semantics.ProgressBarRangeInfo.Indeterminate)).fetchSemanticsNodes().isEmpty())
        core.demoNearby = saved
        runBlocking { h.model.reloadNearby() }
        rule.waitUntil(5000) { rule.onAllNodesWithTag("askJoin.ask.demo-mac").fetchSemanticsNodes().isNotEmpty() }
        assertTrue(rule.onAllNodesWithTag("askJoin.empty").fetchSemanticsNodes().isEmpty())
    }

    @Test fun devicesTeammateRemovedAsAPerson() {
        // Case: teammate Anna (two devices); tap "Remove Anna…" and confirm.
        // Expected: her device rows have no menu; the confirm dialog names Anna; after it she is gone.
        val core = FakeCore("Pixel 9", DeviceKind.ANDROID)
        val anna = core.addTeammate("Anna", "Anna's iPhone" to DeviceKind.IPHONE, "Anna's MacBook" to DeviceKind.MAC)
        val h = rule.launch(core)
        rule.onNodeWithTag("tab.devices").tap()
        rule.onNodeWithTag("member.Anna's iPhone").assertExists()
        assertTrue(rule.onAllNodesWithTag("member.menu.Anna's iPhone").fetchSemanticsNodes().isEmpty())
        rule.onNodeWithTag("devices.removePerson.${anna.personId}").performScrollTo().tap()
        rule.onNodeWithText("Remove Anna and all their devices?").assertExists()
        rule.onNodeWithTag("confirm.ok").tap()
        rule.waitUntil(5000) { h.model.groupState?.members?.size == 1 }
    }

    @Test fun acceptSurvivesTheSheetClosingUnderIt() {
        // Case: like the real core, the request closes (JoinRequestClosed, which removes the sheet)
        // while Accept is still working (the core call returns 300 ms later). Then the same for an
        // invitation, and Cancel request on the asking sheet.
        // Expected: the accept still finishes: "Cy joined your shared group" and Cy in the list (a
        // sheet-scoped coroutine would be cancelled with the sheet and drop both); Cancel request
        // withdraws the request in the core.
        val h = rule.launch(wrap = { SlowCore(it) })
        h.core.simulateIncomingJoinRequest("Cy", DeviceKind.ANDROID)
        rule.waitText("Cy wants to join your shared group")
        rule.onNodeWithTag("joinRequest.accept").tap()
        rule.waitToast("Cy joined your shared group")
        rule.waitUntil(5000) { h.model.groupState?.people?.any { !it.isMe && it.name == "Cy" } == true }
    }

    @Test fun cancelRequestWithdrawsIt() {
        // Case: a fresh phone asks the MacBook to join, then taps Cancel request.
        // Expected: the sheet closes and the core has no request waiting.
        val h = rule.launch(FakeCore("Pixel 9", DeviceKind.ANDROID, seed = false, hasGroup = false))
        rule.onNodeWithTag("onboarding.askToJoin").tap()
        rule.onNodeWithTag("askJoin.ask.demo-mac").tap()
        rule.waitText("Waiting for someone on MacBook Air…")
        assertNotNull(h.core.outgoingJoinId)
        rule.onNodeWithTag("asking.cancel").assertIsEnabled().performClick()
        // Robolectric's paused main looper runs the launched coroutine only when idled.
        rule.waitUntil(5000) { org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle(); h.model.outgoingJoin == null && h.core.outgoingJoinId == null }
    }

    @Test fun joinRequestPromptAccept() {
        // Case: Anna asks to join this phone's group; Accept.
        // Expected: the prompt shows "Anna wants to join your shared group" and 58; after Accept the toast and Anna in the list.
        val h = rule.launch()
        h.core.simulateIncomingJoinRequest("Anna")
        rule.waitText("Anna wants to join your shared group")
        rule.onNodeWithText("58").assertExists()
        rule.onNodeWithTag("joinRequest.accept").tap()
        rule.waitToast("Anna joined your shared group")
        assertEquals("Anna", h.model.groupState?.people?.single { !it.isMe }?.name)
    }
}

class FakeSync(allowed: Boolean = true) : SyncControl {
    override val networkAllowed = MutableStateFlow(allowed)
    override val discovered = MutableStateFlow<List<PeerEndpoint>>(emptyList())
    var syncs = 0
    override suspend fun syncNow() { syncs++ }
    override suspend fun refreshAdvertisement() {}
}

/** Records what screens asked Android to do. */
class FakePlatform : Platform {
    var clipboard: PastedContent? = null
    val copied = ArrayList<String>(); val shared = ArrayList<String>(); val opened = ArrayList<String>()
    var pickedPhotos: List<String> = emptyList(); var pickedFiles: List<String> = emptyList()
    override fun copyText(text: String) { copied.add(text) }
    override fun copyFile(path: String, filename: String?, mime: String?) { copied.add("file:$filename") }
    override fun shareText(text: String) { shared.add(text) }
    override fun shareFile(path: String, filename: String?, mime: String?) { shared.add("file:$filename") }
    /** Each [shareMany] call: the text and the files' names, in order. */
    val sharedMany = ArrayList<Pair<String?, List<String?>>>()
    override fun shareMany(text: String?, files: List<com.localpocket.android.ui.SharedFile>) { sharedMany.add(text to files.map { it.filename }) }
    override fun viewFile(path: String, filename: String?, mime: String?): Boolean { opened.add(path); return true }
    override fun openUrl(url: String) { opened.add(url) }
    override fun pickPhotos(onPicked: (List<String>) -> Unit) = onPicked(pickedPhotos)
    override fun pickFiles(onPicked: (List<String>) -> Unit) = onPicked(pickedFiles)
    override fun readClipboard(): PastedContent? = clipboard
    override fun openAppSettings() {}
    var lang = ""
    override fun setLanguage(tag: String) { lang = tag }
    override val languageTag: String get() = lang
    override val versionName: String = "1.1.0"
}

class Harness(val core: FakeCore, val model: AppModel, val platform: FakePlatform, val sync: FakeSync)

fun ComposeContentTestRule.launch(
    core: FakeCore = FakeCore("Pixel 9", com.localpocket.core.DeviceKind.ANDROID),
    sub: SubscriptionState = SubscriptionState(true), allowed: Boolean = true,
    wrap: (FakeCore) -> com.localpocket.core.FaveCore = { it },
): Harness {
    Tr.install(Locale.ENGLISH)
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    val sync = FakeSync(allowed)
    val model = AppModel(wrap(core), scope, sync, sub, toastMs = 60_000)
    // Robolectric runs the test on the main thread: start without blocking it, then let the looper run.
    scope.launch { model.start() }
    val p = FakePlatform()
    setContent { FaveRoot(model, p) }
    waitUntil(5000) { model.started }
    waitForIdle()
    return Harness(core, model, p, sync)
}

fun ComposeContentTestRule.waitText(text: String, substring: Boolean = false, timeout: Long = 5000) =
    waitUntil(timeout) { onAllNodesWithText(text, substring).fetchSemanticsNodes().isNotEmpty() }

fun ComposeContentTestRule.toast(): String? = runCatching<String?> {
    val cfg = onNodeWithTag("toast.text", useUnmergedTree = true).fetchSemanticsNode().config
    cfg[androidx.compose.ui.semantics.SemanticsProperties.Text].joinToString { a -> a.text }
}.getOrNull()

fun ComposeContentTestRule.waitToast(expected: String, timeout: Long = 5000) { waitUntil(timeout) { toast() == expected } }

/** Click through the semantics action (works in sheets and dialogs, which are separate windows). */
fun SemanticsNodeInteraction.tap(): SemanticsNodeInteraction = performSemanticsAction(androidx.compose.ui.semantics.SemanticsActions.OnClick)

/** FakeCore whose answer to a request returns only after the request closed (as the real core does). */
class SlowCore(private val f: FakeCore) : com.localpocket.core.FaveCore by f {
    override suspend fun answerJoinRequest(id: ULong, accept: Boolean) { f.answerJoinRequest(id, accept); kotlinx.coroutines.delay(300) }
    override suspend fun answerInvite(id: ULong, accept: Boolean, name: String?) { f.answerInvite(id, accept, name); kotlinx.coroutines.delay(300) }
}
