package com.localpocket.android

import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.test.core.app.ApplicationProvider
import com.localpocket.android.model.AppModel
import com.localpocket.android.platform.*
import com.localpocket.core.*
import com.localpocket.shared.fake.FakeCore
import com.localpocket.shared.state.SubscriptionState
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File
import java.nio.file.Files

/**
 * The Android app's activity log (docs/activity-log.md). Robolectric cannot load the native core,
 * so the log runs on [FileBackend], which writes "LEVEL area message" lines to a file the way the
 * core's writer does; the Rust writer itself is covered by :core ActivityLogTest.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ActivityLogAndroidTest {
    @get:Rule val rule = createComposeRule()

    /** Writes lines to <dir>/app.log; export copies them under the header; clear empties the file. */
    class FileBackend : ActivityLog.Backend {
        lateinit var file: File
        var header: List<String> = emptyList()
        override fun start(dir: String, process: String, utcOffsetMinutes: Int, header: List<String>) {
            File(dir).mkdirs(); file = File(dir, "$process.log"); this.header = header; file.writeText(header.joinToString("\n") + "\n")
        }
        override fun event(level: ActivityLog.Level, area: String, message: String) { file.appendText("${level.name} $area $message\n") }
        override fun info(): ActivityLog.Info = ActivityLog.Info(file.parent, listOf(file.path), file.length())
        override fun export(destDir: String, fileName: String, header: List<String>): String =
            File(destDir, fileName).also { it.parentFile.mkdirs(); it.writeText("FaveShare activity log\n" + header.joinToString("\n") + "\n" + file.readText()) }.path
        override fun clear() { file.writeText("") }
    }

    private lateinit var dir: File
    private val backend = FileBackend()
    private val text: String get() = backend.file.readText()

    @Before fun startLog() {
        dir = Files.createTempDirectory("android-log").toFile()
        ActivityLog.resetForTests()
        assertTrue(ActivityLog.start(File(dir, "logs"), listOf("App test"), using = backend))
    }

    @After fun stop() { ActivityLog.resetForTests(); dir.deleteRecursively() }

    @Test fun headerAndFolderFromTheApp() {
        // Case: the header and folder FaveApp uses (Robolectric: Android 14, the Robolectric device).
        // Expected: folder <filesDir>/logs; header "App <versionName> (<versionCode>) Android…", "Android 14 (API 34)",
        //   "Device: <manufacturer model> \"…\"", "Locale: …", "Time zone: …".
        val app = ApplicationProvider.getApplicationContext<FaveApp>()
        assertEquals(File(app.filesDir, "logs"), app.logDir)
        val h = ActivityLog.header(app.headerInfo())
        assertTrue(h[0], h[0].startsWith("App ${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE}) Android"))
        assertEquals("Android 14 (API 34)", h[1])
        assertTrue(h[2], h[2].startsWith("Device: ") && h[2].endsWith("\""))
        assertTrue(h[3].startsWith("Locale: ")); assertTrue(h[4].startsWith("Time zone: "))
    }

    @Test fun modelActionsWriteUiLines() = runTest(UnconfinedTestDispatcher()) {
        // Case: Sync now, a settings switch, pin, delete + Undo, a new collection, a paste into History, a tab change,
        //   and an error toast.
        // Expected: one "INFO ui …" line for each (ids shortened, no names), "INFO screen tab devices",
        //   "INFO clip clip recorded … text 5 chars", and "WARN error <toast text>".
        val core = FakeCore("Pixel", DeviceKind.ANDROID)
        val m = AppModel(core, backgroundScope, AppModelTest.FakeSync(), SubscriptionState(true))
        m.start()
        val id = core.createText("Note", "Hello", FavoriteKind.TEXT, null)
        m.syncNow()
        m.updateSettings { it.copy(checkClipboardOnOpen = false) }
        m.setPinned(id, true)
        m.delete(id); m.toast!!.action!!.invoke()
        m.createCollection("Recipes")
        m.recordPasted(PastedContent.Text("hello"))
        m.tab = com.localpocket.android.model.AppTab.DEVICES
        m.show("Couldn't reach Ann's Mac.", com.localpocket.android.model.ToastTone.ERROR)
        advanceUntilIdle()
        val t = text
        for (l in listOf("INFO ui Sync now", "INFO ui Setting checkClipboardOnOpen: true → false", "INFO ui Pin ${id.take(8)}", "INFO ui Delete ${id.take(8)}",
                "INFO ui Undo delete", "INFO ui Create collection", "INFO ui Paste into History: text 5 chars", "INFO screen tab devices", "WARN error Couldn't reach Ann's Mac."))
            assertTrue("missing '$l' in:\n$t", l in t)
        assertTrue(t, Regex("INFO clip clip recorded \\S+ text 5 chars").containsMatchIn(t))
        assertFalse("Recipes" in t)
    }

    @Test fun inviteAskAndAnswersAreLogged() = runTest(UnconfinedTestDispatcher()) {
        // Case: answer an incoming invitation (decline) and an incoming join request (decline) on a FaveCore stub.
        // Expected: "INFO ui Decline invitation" and "INFO ui Decline join request".
        val core = FakeCore("Pixel", DeviceKind.ANDROID)
        val m = AppModel(core, backgroundScope, AppModelTest.FakeSync(), SubscriptionState(true))
        m.start()
        m.answerInvite(IncomingInvite(7u, "Ann's Mac", DeviceKind.MAC, null, emptyList(), 12), accept = false, name = "")
        m.answerJoinRequest(IncomingJoinRequest(8u, "Bob's Pixel", DeviceKind.ANDROID, 34), accept = false)
        assertTrue(text, "INFO ui Decline invitation" in text)
        assertTrue(text, "INFO ui Decline join request" in text)
    }

    @Test fun networkAndDiscoveryChangesAreSummarised() = runTest(UnconfinedTestDispatcher()) {
        // Case: Wi-Fi comes up, the app comes forward, NSD reports a Mac (code K7Q2, group tag, invites on),
        //   the same list again, then Wi-Fi drops.
        // Expected: "net network allowed", "bonjour advertising me-123 …", "bonjour browsing on",
        //   one "bonjour 1 peer: mac-1 mac K7Q2 g - i=1 j=0" (not repeated), "net network not allowed", "browsing off".
        val core = SyncCoordinatorTest.Spy(); val mon = SyncCoordinatorTest.Monitor(); val b = SyncCoordinatorTest.Browser()
        val c = SyncCoordinator(core, backgroundScope, mon, SyncCoordinatorTest.Adv(), b)
        c.start(); mon.cb!!(true); c.enterForeground(); advanceUntilIdle()
        val peer = DiscoveryTxt.endpoint("10.0.0.9", 47600, mapOf("k" to "mac", "c" to "K7Q2", "g" to "tag", "i" to "1", "n" to "Ann's Mac"), "mac-1")
        b.onResults!!(listOf(Discovered("mac-1", peer))); b.onResults!!(listOf(Discovered("mac-1", peer))); advanceUntilIdle()
        mon.cb!!(false); advanceUntilIdle()
        val t = text
        for (l in listOf("INFO net network allowed", "INFO bonjour advertising me-123 port 47600", "INFO bonjour browsing on",
                "INFO net network not allowed", "INFO bonjour browsing off"))
            assertTrue("missing '$l' in:\n$t", l in t)
        assertEquals(t, 1, Regex("1 peer: mac-1 mac K7Q2 g - i=1 j=0").findAll(t).count())
        assertFalse("Ann's Mac" in t || "10.0.0.9" in t)
    }

    @Test fun settingsShareAndClear() {
        // Case: Settings › Activity log: the size and footnote show; tap Share, then Clear and confirm.
        // Expected: Share hands a "FaveShare-log-<device>-<date>.txt" file to the share sheet (text/plain) holding the header;
        //   Clear asks "Clear the activity log?", then empties the log and shows "Activity log cleared".
        val h = rule.launch()
        ActivityLog.ui("marker-before-clear")
        rule.onNodeWithTag("tab.settings").performClick(); rule.waitForIdle()
        rule.onNodeWithText("Records what you do in FaveShare", substring = true).performScrollTo()
        rule.onNodeWithTag("settings.shareLog").performScrollTo().performClick(); rule.waitForIdle()
        val shared = h.platform.shared.single()
        assertTrue(shared, shared.matches(Regex("file:FaveShare-log-.+-\\d{4}-\\d{2}-\\d{2}-\\d{4}\\.txt")))
        rule.onNodeWithTag("settings.clearLog").performScrollTo().performClick(); rule.waitForIdle()
        rule.onNodeWithText("Clear the activity log?").assertExists()
        assertTrue("marker-before-clear" in text)
        rule.onNodeWithTag("confirm.ok").performClick(); rule.waitForIdle()
        assertEquals("Activity log cleared", rule.toast())
        assertFalse("marker-before-clear" in text)
    }

    @Test fun noFavoriteContentInTheLog() = runTest(UnconfinedTestDispatcher()) {
        // Case: save a pasted note, a link and a file with distinctive content, create a collection, paste into History,
        //   rename this device's collection to Team.
        // Expected: the actions are logged (kinds and sizes) but none of the distinctive strings appear.
        val core = FakeCore("Pixel", DeviceKind.ANDROID)
        val m = AppModel(core, backgroundScope, AppModelTest.FakeSync(), SubscriptionState(true))
        m.start()
        val f = File(dir, "Secret-Ostrich-Name.pdf").apply { writeText("x") }
        m.saveFavorite(PastedContent.Text("Pineapple-Body-9917 private"), null)
        m.saveFavorite(PastedContent.Link("https://hidden-axolotl.example/a"), null)
        m.importFiles(listOf(f.path), null, photos = false)
        val col = m.createCollection("Collection-Quokka")!!
        m.setCollectionTeam(m.collections.first { it.id == col }, true)
        m.recordPasted(PastedContent.Text("Clipboard-Walrus"))
        advanceUntilIdle()
        val t = text
        assertTrue(t, "INFO ui Save to Favorites: text 27 chars" in t)
        assertTrue(t, "INFO ui Import 1 files" in t)
        for (secret in listOf("Pineapple", "axolotl", "Ostrich", "Quokka", "Walrus"))
            assertFalse("'$secret' leaked:\n$t", secret in t)
    }
}
