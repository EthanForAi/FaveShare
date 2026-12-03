package com.localpocket.android

import android.content.ClipboardManager
import android.content.Context
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.test.core.app.ApplicationProvider
import com.localpocket.android.l10n.Tr
import com.localpocket.android.model.AppModel
import com.localpocket.android.platform.*
import com.localpocket.android.ui.SettingsScreen
import com.localpocket.core.*
import com.localpocket.shared.fake.FakeCore
import com.localpocket.shared.state.SentItems
import com.localpocket.shared.state.SubscriptionState
import com.localpocket.shared.theme.FaveTheme
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import android.webkit.MimeTypeMap
import androidx.core.content.FileProvider
import java.io.File
import java.nio.file.Files
import java.util.Locale

/**
 * Desktop clip → this phone's clipboard on open: the core picks the clip (FakeCore answers what a
 * test sets); the app writes it through "Send to …"'s writer, toasts, marks it applied, and
 * never records its own write again.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class DesktopClipTest {
    @get:Rule val rule = createComposeRule()

    private val ctx: Context = ApplicationProvider.getApplicationContext()
    private val cm: ClipboardManager get() = ctx.getSystemService(ClipboardManager::class.java)
    private val tmp: File = Files.createTempDirectory("desktop-clip").toFile()
    private var clock = 1_000_000L

    @Before fun setUp() {
        Tr.install(Locale.ENGLISH)
        // Robolectric's MimeTypeMap starts empty; the real one knows these.
        val m = Shadows.shadowOf(MimeTypeMap.getSingleton())
        m.addExtensionMimeTypeMapping("jpg", "image/jpeg")
        m.addExtensionMimeTypeMapping("mp4", "video/mp4")
        m.addExtensionMimeTypeMapping("pdf", "application/pdf")
        m.addExtensionMimeTypeMapping("zip", "application/zip")
        cm.clearPrimaryClip()
        // FileProvider caches its roots per authority in a static map; Robolectric gives every test a new data
        // folder, so a root cached by an earlier test would refuse this test's cache/share files.
        FileProvider::class.java.getDeclaredField("sCache").apply { isAccessible = true }.let { (it.get(null) as MutableMap<*, *>).clear() }
    }

    class Env(val core: FakeCore, val mac: FakeCore, val model: AppModel, val access: ClipboardAccess, val plans: MutableList<SentItems.Plan>)

    private fun env(readOnOpen: Boolean = false, windowMs: Long? = com.localpocket.android.model.DesktopClipboard.WINDOW_MS): Env {
        val core = FakeCore("Ann's Pixel", DeviceKind.ANDROID, seed = false)
        val mac = FakeCore("Ann's Mac", DeviceKind.MAC, seed = false)
        FakeCore.link(core, mac)
        val access = ClipboardAccess(ctx)
        val plans = ArrayList<SentItems.Plan>()
        val model = AppModel(core, CoroutineScope(SupervisorJob() + Dispatchers.Unconfined), FakeSync(true), SubscriptionState(true),
            readClipboardIfChanged = if (readOnOpen) { skip -> access.readIfChanged(skip) } else null,
            toastMs = 60_000, now = { clock }, desktopClipWindowMs = windowMs,
            writeSentToClipboard = { p -> plans.add(p); SentClipboard.write(ctx, access, p) })
        return Env(core, mac, model, access, plans)
    }

    private fun clip(id: String, kind: FavoriteKind, text: String, mime: String? = null, from: String? = "Ann's Mac") =
        HistoryClip(id, kind, text, null, clock, text.length.toLong(), "", false, false, false, fromDevice = from, mime = mime)

    private fun file(name: String, size: Int = 2_000): File =
        File(File(tmp, "named/clip-x").apply { mkdirs() }, name).apply { writeBytes(ByteArray(size) { (it % 251).toByte() }) }

    private fun open(e: Env) = runBlocking { e.model.armDesktopClip() }

    // MARK: Text kinds

    @Test fun textGoesOnTheClipboard() {
        // Case: on open the core answers a note copied on Ann's Mac (Text).
        // Expected: the clipboard holds "Dinner at 7" as plain text; toast "Text from Ann's Mac · copied, ready to
        // paste"; the clip is marked applied once; still armed (a later copy on the Mac lands too).
        val e = env()
        e.core.desktopClipAnswer = DesktopClip(clip("c1", FavoriteKind.TEXT, "Dinner at 7"), DesktopClipAction.Text)
        open(e)
        assertEquals("Dinner at 7", cm.primaryClip!!.getItemAt(0).text.toString())
        assertEquals("text/plain", cm.primaryClip!!.description.getMimeType(0))
        assertEquals(listOf<SentItems.Plan>(SentItems.Plan.Text("Dinner at 7", false)), e.plans)
        assertEquals("Text from Ann's Mac · copied, ready to paste", e.model.toast?.message)
        assertEquals(listOf("c1"), e.core.desktopClipsApplied)
        assertTrue(e.model.desktopClipArmed)
    }

    @Test fun linkGoesOnTheClipboardAsText() {
        // Case: the core answers a link.
        // Expected: plan Text(url, isLink = true); the clipboard text is the URL; toast "Link from Ann's Mac · …".
        val e = env()
        e.core.desktopClipAnswer = DesktopClip(clip("c2", FavoriteKind.LINK, "https://example.com/a"), DesktopClipAction.Text)
        open(e)
        assertEquals(listOf<SentItems.Plan>(SentItems.Plan.Text("https://example.com/a", true)), e.plans)
        assertEquals("https://example.com/a", cm.primaryClip!!.getItemAt(0).text.toString())
        assertEquals("Link from Ann's Mac · copied, ready to paste", e.model.toast?.message)
        assertEquals(listOf("c2"), e.core.desktopClipsApplied)
    }

    @Test fun codeGoesOnTheClipboardAsText() {
        // Case: the core answers code.
        // Expected: plan Text(code, false); toast "Text from Ann's Mac · …" (code is text).
        val e = env()
        e.core.desktopClipAnswer = DesktopClip(clip("c3", FavoriteKind.CODE, "val x = 1"), DesktopClipAction.Text)
        open(e)
        assertEquals(listOf<SentItems.Plan>(SentItems.Plan.Text("val x = 1", false)), e.plans)
        assertEquals("Text from Ann's Mac · copied, ready to paste", e.model.toast?.message)
    }

    // MARK: Files

    private fun assertFileOnClipboard(mime: String, label: String) {
        val c = cm.primaryClip!!
        assertEquals(1, c.itemCount)
        val uri = c.getItemAt(0).uri
        assertEquals("content", uri.scheme)
        assertEquals(ctx.packageName + ShareOut.AUTHORITY_SUFFIX, uri.authority)
        assertEquals(mime, c.description.getMimeType(0))
        assertEquals(label, c.description.label.toString())
        assertTrue(uri.path!!.endsWith("/$label"))
    }

    @Test fun imageGoesOnTheClipboardAsAPicture() {
        // Case: the core answers Ready with a downloaded JPEG named Beach.jpg.
        // Expected: plan Picture; the clipboard holds one content:// URI of our FileProvider whose MIME is image/jpeg,
        // labelled Beach.jpg; toast "Photo from Ann's Mac · …"; marked applied.
        val e = env()
        val f = file("Beach.jpg")
        e.core.desktopClipAnswer = DesktopClip(clip("i1", FavoriteKind.IMAGE, "Beach.jpg", "image/jpeg"), DesktopClipAction.Ready(f.path))
        open(e)
        assertEquals(listOf<SentItems.Plan>(SentItems.Plan.Picture(f.path, "Beach.jpg", "image/jpeg", "i1")), e.plans)
        assertFileOnClipboard("image/jpeg", "Beach.jpg")
        assertEquals("Photo from Ann's Mac · copied, ready to paste", e.model.toast?.message)
        assertEquals(listOf("i1"), e.core.desktopClipsApplied)
    }

    @Test fun videoGoesOnTheClipboardWithItsName() {
        // Case: Ready with Trip.mp4.
        // Expected: plan Files([Trip.mp4]); clipboard MIME video/mp4, label Trip.mp4; toast "Video from Ann's Mac · …".
        val e = env()
        val f = file("Trip.mp4")
        e.core.desktopClipAnswer = DesktopClip(clip("v1", FavoriteKind.VIDEO, "Trip.mp4", "video/mp4"), DesktopClipAction.Ready(f.path))
        open(e)
        assertEquals(listOf<SentItems.Plan>(SentItems.Plan.Files(listOf(SentItems.FileRef(f.path, "Trip.mp4", "video/mp4", "v1")))), e.plans)
        assertFileOnClipboard("video/mp4", "Trip.mp4")
        assertEquals("Video from Ann's Mac · copied, ready to paste", e.model.toast?.message)
    }

    @Test fun pdfAndOtherFilesGoOnTheClipboard() {
        // Case: Ready with Plan.pdf, then (a new open) Ready with Photos.zip.
        // Expected: application/pdf labelled Plan.pdf, toast "File from Ann's Mac · …"; then application/zip labelled
        // Photos.zip; both marked applied in order.
        val e = env()
        val pdf = file("Plan.pdf")
        e.core.desktopClipAnswer = DesktopClip(clip("p1", FavoriteKind.FILE, "Plan.pdf", "application/pdf"), DesktopClipAction.Ready(pdf.path))
        open(e)
        assertFileOnClipboard("application/pdf", "Plan.pdf")
        assertEquals("File from Ann's Mac · copied, ready to paste", e.model.toast?.message)
        val zip = file("Photos.zip")
        e.core.desktopClipAnswer = DesktopClip(clip("z1", FavoriteKind.FILE, "Photos.zip", "application/zip"), DesktopClipAction.Ready(zip.path))
        open(e)
        assertFileOnClipboard("application/zip", "Photos.zip")
        assertEquals(listOf("p1", "z1"), e.core.desktopClipsApplied)
    }

    @Test fun readyFileThatIsGoneWritesNothing() {
        // Case: Ready with a path that does not exist.
        // Expected: nothing written (writer not called), not marked applied, no toast; still armed.
        val e = env()
        e.core.desktopClipAnswer = DesktopClip(clip("g1", FavoriteKind.FILE, "Gone.pdf"), DesktopClipAction.Ready(File(tmp, "nope.pdf").path))
        open(e)
        assertEquals(0, e.plans.size)
        assertEquals(emptyList<String>(), e.core.desktopClipsApplied)
        assertNull(e.model.toast)
        assertTrue(e.model.desktopClipArmed)
    }

    // MARK: Re-capture

    @Test fun theWriteIsNotRecordedAgainOnTheNextOpen() {
        // Case: the app opens (didBecomeActive, with the clipboard check on): the core answers a note and a picture
        // on two opens; each open also runs the open-capture of the phone's own clipboard.
        // Expected: History stays empty (the phone's clipboard was empty, then held only our own writes);
        // readIfChanged returns null after each write; both clips applied.
        val e = env(readOnOpen = true)
        e.core.desktopClipAnswer = DesktopClip(clip("r1", FavoriteKind.TEXT, "Dinner at 7"), DesktopClipAction.Text)
        runBlocking { e.model.didBecomeActive() }
        assertEquals("Dinner at 7", cm.primaryClip!!.getItemAt(0).text.toString())
        val f = file("Beach.jpg")
        e.core.desktopClipAnswer = DesktopClip(clip("r2", FavoriteKind.IMAGE, "Beach.jpg", "image/jpeg"), DesktopClipAction.Ready(f.path))
        runBlocking { e.model.didBecomeActive() }
        assertFileOnClipboard("image/jpeg", "Beach.jpg")
        runBlocking { e.model.didBecomeActive() }
        assertEquals(emptyList<HistoryClip>(), runBlocking { e.core.history("") })
        assertNull(e.access.readIfChanged(true))
        assertEquals(listOf("r1", "r2"), e.core.desktopClipsApplied)
    }

    // MARK: Setting, too big, downloading

    @Test fun settingOffWritesNothing() {
        // Case: desktopClipToClipboard off; the core would otherwise answer a note.
        // Expected: the core was asked but answered null; nothing written, nothing applied, no toast.
        val e = env()
        runBlocking { e.core.updateSettings(e.core.settings().copy(desktopClipToClipboard = false)) }
        e.core.desktopClipAnswer = DesktopClip(clip("s1", FavoriteKind.TEXT, "Dinner at 7"), DesktopClipAction.Text)
        open(e)
        assertEquals(1, e.core.desktopClipAsks)
        assertEquals(0, e.plans.size)
        assertNull(cm.primaryClip)
        assertEquals(emptyList<String>(), e.core.desktopClipsApplied)
        assertNull(e.model.toast)
    }

    @Test fun clipboardSharingOffWritesNothing() {
        // Case: "Share with my devices" (clipboardSync) off.
        // Expected: nothing written, nothing applied.
        val e = env()
        runBlocking { e.core.updateSettings(e.core.settings().copy(clipboardSync = false)) }
        e.core.desktopClipAnswer = DesktopClip(clip("s2", FavoriteKind.TEXT, "x"), DesktopClipAction.Text)
        open(e)
        assertEquals(0, e.plans.size)
        assertEquals(emptyList<String>(), e.core.desktopClipsApplied)
    }

    @Test fun tooBigShowsAHintAndIsMarkedApplied() {
        // Case: the core answers TooBig for a 900 MB video.
        // Expected: toast "What you copied on Ann's Mac is too big to get automatically. Download it in History.";
        // marked applied; nothing written; still armed.
        val e = env()
        e.core.desktopClipAnswer = DesktopClip(clip("b1", FavoriteKind.VIDEO, "Big.mp4"), DesktopClipAction.TooBig)
        open(e)
        assertEquals("What you copied on Ann's Mac is too big to get automatically. Download it in History.", e.model.toast?.message)
        assertEquals(listOf("b1"), e.core.desktopClipsApplied)
        assertEquals(0, e.plans.size)
        assertNull(cm.primaryClip)
        assertTrue(e.model.desktopClipArmed)
    }

    @Test fun downloadingThenHistoryChangeWritesOnce() {
        // Case: on open the core answers Downloading; History changes twice while still downloading; then the file is
        // ready and History changes; then History changes twice more.
        // Expected: toast "Getting what you copied on Ann's Mac…" once; nothing written while downloading; written
        // exactly once when Ready (image/jpeg on the clipboard, toast "Photo from …"); applied once; later History
        // changes ask the core again (still armed) but it answers nothing, so nothing more is written.
        val e = env()
        val c = clip("d1", FavoriteKind.IMAGE, "Beach.jpg", "image/jpeg")
        e.core.desktopClipAnswer = DesktopClip(c, DesktopClipAction.Downloading)
        open(e)
        assertEquals("Getting what you copied on Ann's Mac…", e.model.toast?.message)
        val first = e.model.toast
        e.model.handle(CoreEvent.HistoryChanged)
        e.model.handle(CoreEvent.HistoryChanged)
        assertSame(first, e.model.toast)
        assertEquals(0, e.plans.size)
        assertEquals(3, e.core.desktopClipAsks)
        val f = file("Beach.jpg")
        e.core.desktopClipAnswer = DesktopClip(c, DesktopClipAction.Ready(f.path))
        e.model.handle(CoreEvent.HistoryChanged)
        assertEquals(1, e.plans.size)
        assertFileOnClipboard("image/jpeg", "Beach.jpg")
        assertEquals("Photo from Ann's Mac · copied, ready to paste", e.model.toast?.message)
        val asks = e.core.desktopClipAsks
        e.model.handle(CoreEvent.HistoryChanged)
        e.model.handle(CoreEvent.HistoryChanged)
        assertEquals(asks + 2, e.core.desktopClipAsks)
        assertEquals(1, e.plans.size)
        assertEquals(listOf("d1"), e.core.desktopClipsApplied)
    }

    @Test fun neverTwice() {
        // Case: the same note is the core's answer on three opens.
        // Expected: written once, applied once; the later opens find it applied (null).
        val e = env()
        e.core.desktopClipAnswer = DesktopClip(clip("n1", FavoriteKind.TEXT, "Dinner at 7"), DesktopClipAction.Text)
        repeat(3) { open(e) }
        assertEquals(1, e.plans.size)
        assertEquals(listOf("n1"), e.core.desktopClipsApplied)
        assertEquals(3, e.core.desktopClipAsks)
    }

    @Test fun noDeviceNameSaysYourComputer() {
        // Case: TooBig for a clip without a device name.
        // Expected: the hint names "your computer".
        val e = env()
        e.core.desktopClipAnswer = DesktopClip(clip("y1", FavoriteKind.FILE, "a.bin", from = null), DesktopClipAction.TooBig)
        open(e)
        assertEquals("What you copied on your computer is too big to get automatically. Download it in History.", e.model.toast?.message)
    }

    // MARK: Window

    @Test fun aCopyOnTheMacWhileTheAppIsOpenLands() {
        // Case: the app opens with nothing waiting; 3 hours later (still open) a note copied on the Mac arrives by
        // sync (History changes); 1 minute later a second note arrives.
        // Expected: still armed after 3 hours; the first note is on the clipboard with its toast, applied; then the
        // second note replaces it, applied; each written exactly once.
        val e = env()
        open(e)
        assertTrue(e.model.desktopClipArmed)
        clock += 3 * 60 * 60 * 1000L
        assertTrue(e.model.desktopClipArmed)
        e.core.desktopClipAnswer = DesktopClip(clip("live1", FavoriteKind.TEXT, "Gate B12"), DesktopClipAction.Text)
        e.model.handle(CoreEvent.HistoryChanged)
        assertEquals("Gate B12", cm.primaryClip!!.getItemAt(0).text.toString())
        assertEquals("Text from Ann's Mac · copied, ready to paste", e.model.toast?.message)
        clock += 60_000
        e.core.desktopClipAnswer = DesktopClip(clip("live2", FavoriteKind.TEXT, "Seat 14C"), DesktopClipAction.Text)
        e.model.handle(CoreEvent.HistoryChanged)
        assertEquals("Seat 14C", cm.primaryClip!!.getItemAt(0).text.toString())
        assertEquals(listOf("live1", "live2"), e.core.desktopClipsApplied)
        assertEquals(2, e.plans.size)
        assertTrue(e.model.desktopClipArmed)
    }

    @Test fun aWindowWhenSetExpires() {
        // Case: a 25 s window (set for the test); Downloading on open; 25 s pass; the file is ready and History changes.
        // Expected: not armed any more; the core is not asked again; nothing written; not applied. A new open writes it.
        val e = env(windowMs = 25_000)
        val c = clip("w1", FavoriteKind.FILE, "Plan.pdf", "application/pdf")
        e.core.desktopClipAnswer = DesktopClip(c, DesktopClipAction.Downloading)
        open(e)
        assertTrue(e.model.desktopClipArmed)
        clock += 24_999
        assertTrue(e.model.desktopClipArmed)
        clock += 1
        assertFalse(e.model.desktopClipArmed)
        e.core.desktopClipAnswer = DesktopClip(c, DesktopClipAction.Ready(file("Plan.pdf").path))
        e.model.handle(CoreEvent.HistoryChanged)
        assertEquals(1, e.core.desktopClipAsks)
        assertEquals(0, e.plans.size)
        assertEquals(emptyList<String>(), e.core.desktopClipsApplied)
        open(e)
        assertFileOnClipboard("application/pdf", "Plan.pdf")
        assertEquals(listOf("w1"), e.core.desktopClipsApplied)
    }

    @Test fun backgroundDisarms() {
        // Case: Downloading on open; the app goes to the background; History changes (download finished).
        // Expected: nothing written, not asked again.
        val e = env()
        val c = clip("bg", FavoriteKind.FILE, "Plan.pdf")
        e.core.desktopClipAnswer = DesktopClip(c, DesktopClipAction.Downloading)
        open(e)
        e.model.didEnterBackground()
        e.core.desktopClipAnswer = DesktopClip(c, DesktopClipAction.Ready(file("Plan.pdf").path))
        e.model.handle(CoreEvent.HistoryChanged)
        assertEquals(1, e.core.desktopClipAsks)
        assertEquals(0, e.plans.size)
    }

    @Test fun historyChangeWithoutOpeningDoesNothing() {
        // Case: never opened (not armed); History changes.
        // Expected: the core is never asked.
        val e = env()
        e.core.desktopClipAnswer = DesktopClip(clip("h1", FavoriteKind.TEXT, "x"), DesktopClipAction.Text)
        e.model.handle(CoreEvent.HistoryChanged)
        assertEquals(0, e.core.desktopClipAsks)
        assertEquals(0, e.plans.size)
    }

    // MARK: With "Send to …"

    @Test fun sendToStillWritesAfterTheDesktopClip() {
        // Case: on open the desktop note goes on the clipboard; then the Mac sends a photo with "Send to …"; then
        // the user turns "Put items sent…" off and the desktop setting stays on: a new desktop note on the next open.
        // Expected: the desktop note, then the sent photo (Picture plan, image/jpeg) — in that order; toast "Photo from
        // Ann's Mac · copied, ready to paste"; with sentToClipboard off the desktop note is still written.
        val e = env()
        e.core.desktopClipAnswer = DesktopClip(clip("s1", FavoriteKind.TEXT, "Dinner at 7"), DesktopClipAction.Text)
        open(e)
        val mac = e.mac
        val pic = file("Beach.jpg")
        assertEquals(SendOutcome.Sent(1, 0), runBlocking { mac.sendItems(e.core.deviceId, listOf(SendItem(FavoriteKind.IMAGE, name = "Beach.jpg", mime = "image/jpeg", path = pic.path))) })
        val ids = runBlocking { e.core.history("") }.filter { it.sent }.map { it.id }
        runBlocking { e.model.sentArrived(CoreEvent.SentItemsArrived(mac.deviceId, "Ann's Mac", ids)) }
        assertEquals(2, e.plans.size)
        assertEquals(SentItems.Plan.Text("Dinner at 7", false), e.plans[0])
        assertTrue(e.plans[1] is SentItems.Plan.Picture)
        assertFileOnClipboard("image/jpeg", "Beach.jpg")
        assertEquals("Photo from Ann's Mac · copied, ready to paste", e.model.toast?.message)
        runBlocking { e.core.updateSettings(e.core.settings().copy(sentToClipboard = false)) }
        e.core.desktopClipAnswer = DesktopClip(clip("s2", FavoriteKind.TEXT, "Gate 4521"), DesktopClipAction.Text)
        open(e)
        assertEquals("Gate 4521", cm.primaryClip!!.getItemAt(0).text.toString())
        assertEquals(listOf("s1", "s2"), e.core.desktopClipsApplied)
    }

    // MARK: Settings

    @Test fun settingsSwitch() {
        // Case: Settings → Clipboard shows the new switch; tap it; then turn "Share with my devices" off.
        // Expected: "Put what I copy on my computer on this phone's clipboard" is on by default; after a tap the core's
        // desktopClipToClipboard is false; with clipboard sharing off the switch is disabled.
        val core = FakeCore("Pixel", DeviceKind.ANDROID, seed = false)
        val model = AppModel(core, CoroutineScope(SupervisorJob() + Dispatchers.Unconfined), FakeSync(true), SubscriptionState(true), toastMs = 60_000)
        rule.setContent { FaveTheme { androidx.compose.runtime.CompositionLocalProvider(com.localpocket.android.ui.LocalPlatform provides FakePlatform()) { SettingsScreen(model) } } }
        rule.onNodeWithTag("settings.desktopClipToClipboard").performScrollTo()
        rule.onNodeWithText("Put what I copy on my computer on this phone's clipboard").assertExists()
        rule.onNodeWithTag("settings.desktopClipToClipboard").assertIsOn().assertIsEnabled()
        rule.onNodeWithTag("settings.desktopClipToClipboard").performClick()
        rule.waitUntil(5000) { !runBlocking { core.settings() }.desktopClipToClipboard }
        rule.onNodeWithTag("settings.desktopClipToClipboard").assertIsOff()
        rule.onNodeWithTag("settings.clipboardSync").performScrollTo().performClick()
        rule.waitUntil(5000) { !runBlocking { core.settings() }.clipboardSync }
        rule.onNodeWithTag("settings.desktopClipToClipboard").assertIsNotEnabled()
    }

    @Test fun everyLanguageHasTheNewStrings() {
        // Case: the four new Android strings in all 21 languages.
        // Expected: each language has each key, non-empty; placeholders kept (%@ where the English has it).
        val keys = listOf("Put what I copy on my computer on this phone's clipboard", "Getting what you copied on %@…",
            "What you copied on %@ is too big to get automatically. Download it in History.", "your computer")
        val langs = com.localpocket.android.l10n.AndroidStrings.byLanguage
        assertEquals(21, langs.size)
        for ((lang, m) in langs) for (k in keys) {
            val v = m[k]
            assertNotNull("$lang: $k", v)
            assertTrue("$lang: $k", v!!.isNotBlank())
            assertEquals("$lang: $k", k.contains("%@"), v.contains("%@"))
        }
    }
}
