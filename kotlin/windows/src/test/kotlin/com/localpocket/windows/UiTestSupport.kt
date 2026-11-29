package com.localpocket.windows

import androidx.compose.runtime.Composable
import androidx.compose.ui.test.ComposeUiTest
import androidx.compose.ui.test.ExperimentalTestApi
import androidx.compose.ui.test.SemanticsNodeInteraction
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onAllNodesWithText
import com.localpocket.core.DeviceKind
import com.localpocket.core.FaveCore
import com.localpocket.shared.fake.FakeCore
import com.localpocket.shared.theme.FaveTheme
import com.localpocket.windows.platform.AppPrefs
import com.localpocket.windows.platform.MemoryClipboard
import com.localpocket.windows.platform.RecordingAttention
import com.localpocket.windows.platform.RecordingDesktopActions
import com.localpocket.windows.ui.MainContent
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.swing.Swing
import java.nio.file.Files

/** One app (FakeCore, in-memory services) for a UI test. */
class TestApp(
    val core: FaveCore = FakeCore("Ann's PC", DeviceKind.WINDOWS),
    val clipboard: MemoryClipboard = MemoryClipboard(),
    val desktop: RecordingDesktopActions = RecordingDesktopActions(),
    val attention: RecordingAttention = RecordingAttention(),
) {
    val scope = CoroutineScope(SupervisorJob() + kotlinx.coroutines.Dispatchers.Swing)
    val dataDir = Files.createTempDirectory("fs-ui").toFile()
    val env = AppEnv(core, Services.fakes(clipboard, desktop, attention = attention), AppPrefs(java.io.File(dataDir, "p.properties")), scope, dataDir)
    val fake: FakeCore get() = core as FakeCore

    init {
        com.localpocket.core.CoreText.translator = { it }
        WinText.installAdapters("en")
        env.start(startSync = false)
    }
}

@OptIn(ExperimentalTestApi::class)
fun ComposeUiTest.show(app: TestApp, dark: Boolean = false, content: @Composable () -> Unit = { MainContent(app.env) }) {
    setContent { FaveTheme(dark = dark) { content() } }
}

@OptIn(ExperimentalTestApi::class)
fun ComposeUiTest.waitFor(timeoutMs: Long = 5000, what: () -> Boolean) {
    waitUntil(timeoutMillis = timeoutMs) { runCatching { what() }.getOrDefault(false) }
}

@OptIn(ExperimentalTestApi::class)
fun ComposeUiTest.waitForText(text: String, substring: Boolean = false, timeoutMs: Long = 5000) =
    waitFor(timeoutMs) { onAllNodesWithText(text, substring = substring).fetchSemanticsNodes().isNotEmpty() }

@OptIn(ExperimentalTestApi::class)
fun ComposeUiTest.waitForTag(tag: String, timeoutMs: Long = 5000) =
    waitFor(timeoutMs) { onAllNodesWithTag(tag).fetchSemanticsNodes().isNotEmpty() }

@OptIn(ExperimentalTestApi::class)
fun ComposeUiTest.waitGone(tag: String, timeoutMs: Long = 5000) =
    waitFor(timeoutMs) { onAllNodesWithTag(tag).fetchSemanticsNodes().isEmpty() }

/** Waits for a toast with exactly [message]. */
@OptIn(ExperimentalTestApi::class)
fun ComposeUiTest.waitToast(app: TestApp, message: String, timeoutMs: Long = 5000) =
    waitFor(timeoutMs) { app.env.toasts.log.contains(message) }

fun <T> core(block: suspend () -> T): T = runBlocking { block() }

val SemanticsNodeInteraction.exists: Boolean get() = runCatching { fetchSemanticsNode(); true }.getOrDefault(false)

fun tagged(tag: String) = hasTestTag(tag)

/** Nodes whose test tag starts with [prefix]. */
fun tagPrefix(prefix: String) = androidx.compose.ui.test.SemanticsMatcher("tag starts with $prefix") {
    androidx.compose.ui.semantics.SemanticsProperties.TestTag.let { k -> if (it.config.contains(k)) it.config[k].startsWith(prefix) else false }
}
fun texted(text: String) = hasText(text)
