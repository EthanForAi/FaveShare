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
import java.util.Locale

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
    override fun viewFile(path: String, filename: String?, mime: String?): Boolean { opened.add(path); return true }
    override fun openUrl(url: String) { opened.add(url) }
    override fun pickPhotos(onPicked: (List<String>) -> Unit) = onPicked(pickedPhotos)
    override fun pickFiles(onPicked: (List<String>) -> Unit) = onPicked(pickedFiles)
    override fun readClipboard(): PastedContent? = clipboard
    override fun openAppSettings() {}
    var bought = false
    override suspend fun buy(): Boolean { bought = true; return true }
    override fun manageSubscription() {}
    override val priceText: String? = "$0.99"
    var lang = ""
    override fun setLanguage(tag: String) { lang = tag }
    override val languageTag: String get() = lang
    override val lanAddress: String? = "192.168.1.30"
    override val versionName: String = "1.1.0"
    override val cameraSupported: Boolean = false
}

class Harness(val core: FakeCore, val model: AppModel, val platform: FakePlatform, val sync: FakeSync)

fun ComposeContentTestRule.launch(
    core: FakeCore = FakeCore("Pixel 9", com.localpocket.core.DeviceKind.ANDROID),
    sub: SubscriptionState = SubscriptionState(true), allowed: Boolean = true,
): Harness {
    Tr.install(Locale.ENGLISH)
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    val sync = FakeSync(allowed)
    val model = AppModel(core, scope, sync, sub, toastMs = 60_000)
    runBlocking(Dispatchers.Main) { model.start() }
    val p = FakePlatform()
    setContent { FaveRoot(model, p) }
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
