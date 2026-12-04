package com.localpocket.core

import com.localpocket.core.ffi.*
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.mapNotNull
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import java.io.File
import java.nio.file.Files
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertIs
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * Desktop clip → phone clipboard: the FFI mapping, the setting, and two REAL Rust cores (a Mac
 * and an Android phone of one person) through RustFaveCore (temp folders, testMode).
 */
class DesktopClipCoreTest {
    private fun ffiClip(kind: FfiFavoriteKind = FfiFavoriteKind.TEXT, text: String = "Dinner at 7") = FfiHistoryClip(
        id = "0123456789abcdef", kind = kind, text = text, sourceApp = null, copiedMs = 1_000L, byteSize = 11uL,
        storedAs = FfiStoredAs.Text(11uL), pinned = false, sourceMissing = false, favoritedAs = null, mime = null,
        fromDeviceName = "Ann's Mac", receivedFile = null, sent = false, favoriteTeam = false,
    )

    @Test
    fun mapsEveryAction() {
        // Case: an FfiDesktopClip with each of the four actions.
        // Expected: Text → Text, Ready("/x/Beach.jpg") → Ready with the same path, Downloading,
        // TooBig; the clip keeps its id, text and "Ann's Mac" as fromDevice.
        val c = ffiClip()
        val cases = listOf(
            FfiDesktopClipAction.Text to DesktopClipAction.Text,
            FfiDesktopClipAction.Ready("/x/Beach.jpg") to DesktopClipAction.Ready("/x/Beach.jpg"),
            FfiDesktopClipAction.Downloading to DesktopClipAction.Downloading,
            FfiDesktopClipAction.TooBig to DesktopClipAction.TooBig,
        )
        for ((ffi, want) in cases) {
            val d = Map.desktopClip(FfiDesktopClip(c, ffi))
            assertEquals(want, d.action)
            assertEquals("0123456789abcdef", d.clip.id)
            assertEquals("Dinner at 7", d.clip.text)
            assertEquals("Ann's Mac", d.clip.fromDevice)
        }
    }

    @Test
    fun settingRoundTripsThroughTheMapping() {
        // Case: Settings with desktopClipToClipboard true and false → FfiSettings → Settings.
        // Expected: the same value both ways; the default is true.
        assertEquals(true, Settings().desktopClipToClipboard)
        for (v in listOf(true, false)) {
            val s = Settings(desktopClipToClipboard = v, sentToClipboard = !v)
            val f = Map.ffiSettings(s)
            assertEquals(v, f.desktopClipToClipboard)
            assertEquals(s, Map.settings(f))
        }
    }

    @Test
    fun settingsDiffNamesTheSetting() {
        // Case: the activity log's settings diff with only desktopClipToClipboard changed.
        // Expected: exactly ["desktopClipToClipboard: true → false"].
        assertEquals(listOf("desktopClipToClipboard: true → false"),
            ActivityLog.settingsDiff(Settings(), Settings(desktopClipToClipboard = false)))
    }

    // Real cores

    private val dirs = ArrayList<File>()
    private val cores = ArrayList<RustFaveCore>()

    private fun tempDir(name: String): File = Files.createTempDirectory("lp-dclip-$name-").toFile().also { dirs.add(it) }

    private fun start(name: String, kind: DeviceKind): RustFaveCore {
        val profile = if (kind == DeviceKind.ANDROID) RustFaveCore.Profile.PHONE else RustFaveCore.Profile.DESKTOP
        return RustFaveCore.start(tempDir(name), name, kind, MemorySecretStore(), profile, RustFaveCore.Options(networkAllowed = true, testMode = true))
            .also { cores.add(it) }
    }

    @AfterTest
    fun tearDown() = runBlocking {
        for (c in cores) runCatching { c.shutdown() }
        dirs.forEach { it.deleteRecursively() }
    }

    private suspend fun waitUntil(what: String, seconds: Long = 30, check: suspend () -> Boolean) {
        val deadline = System.currentTimeMillis() + seconds * 1000
        while (!check()) {
            if (System.currentTimeMillis() > deadline) throw AssertionError("timed out waiting for $what")
            delay(50)
        }
    }

    private suspend fun peerOf(c: RustFaveCore): PeerEndpoint {
        val info = assertNotNull(c.discoveryInfo())
        val t = info.txt
        return PeerEndpoint("127.0.0.1", info.port, t["n"] ?: "", DeviceKind.entries.firstOrNull { it.wireName == t["k"] } ?: DeviceKind.OTHER,
            t["c"], t["g"], info.instanceName, t["i"] == "1", t["s"], t["j"] == "1")
    }

    /** Ann's Mac and Ann's Pixel: one person, both online. */
    private suspend fun pair(): Pair<RustFaveCore, RustFaveCore> = coroutineScope {
        val mac = start("Ann's Mac", DeviceKind.MAC)
        val phone = start("Ann's Pixel", DeviceKind.ANDROID)
        mac.createGroup(GroupSecret.random(), "Ann")
        mac.peersChanged(listOf(peerOf(phone)))
        waitUntil("phone nearby") { mac.nearbyDevices().isNotEmpty() }
        val near = mac.nearbyDevices().single()
        val got = async(Dispatchers.Default) { withTimeout(20_000) { phone.events().mapNotNull { it as? CoreEvent.InviteReceived }.first() } }
        delay(200)
        mac.invite(near.id, mine = true)
        phone.answerInvite(got.await().invite.id, true, null)
        phone.peersChanged(listOf(peerOf(mac)))
        waitUntil("both online") { mac.syncStatus().onlinePeers == 1 && phone.syncStatus().onlinePeers == 1 }
        mac.peersChanged(listOf(peerOf(phone)))
        mac to phone
    }

    @Test
    fun macTextThenFileReachThePhoneClipboardOnce() = runBlocking {
        // Case: Ann copies a note on her Mac; the phone asks; then, with the phone's "Download
        // automatically" set to Never, she copies a 300 000-byte PDF on the Mac; the phone asks,
        // again until the file is here; marks it applied.
        // Expected: the note: Text with the note's text and fromDevice "Ann's Mac"; after
        // marking it applied the phone's answer is null until the file arrives. The file: first
        // Downloading (the call starts the download), then Ready with a path whose file name is
        // "Plan.pdf" and whose bytes are the original's; after marking it applied: null.
        val (mac, phone) = pair()
        assertEquals(true, phone.settings().desktopClipToClipboard)

        assertNotNull(mac.recordClip(NewClip(NewClip.Content.Text("Dinner at 7"), null)))
        waitUntil("note offered") { phone.history("").any { it.text == "Dinner at 7" } }
        val t = assertNotNull(phone.desktopClipForClipboard())
        assertEquals(DesktopClipAction.Text, t.action)
        assertEquals("Dinner at 7", t.clip.text)
        assertEquals("Ann's Mac", t.clip.fromDevice)
        phone.markDesktopClipApplied(t.clip.id)
        assertNull(phone.desktopClipForClipboard())

        // "Download automatically" Never on the phone, so the PDF stays on the Mac until the
        // phone asks for it here (with Always it may already be here; the core's clip_auto_download tests cover that).
        phone.updateSettings(phone.settings().copy(phoneAutoDownloadMB = 0))
        val pdf = File(tempDir("src"), "Plan.pdf").apply { writeBytes(ByteArray(300_000) { (it % 251).toByte() }) }
        assertNotNull(mac.recordClip(NewClip(NewClip.Content.File(pdf.path, false), null)))
        waitUntil("file offered") { phone.history("").any { it.kind != FavoriteKind.TEXT && it.id != t.clip.id } }
        val first = assertNotNull(phone.desktopClipForClipboard())
        assertEquals(DesktopClipAction.Downloading, first.action)
        assertTrue(first.clip.id != t.clip.id)
        var ready: DesktopClip? = null
        waitUntil("file ready") { ready = phone.desktopClipForClipboard(); ready?.action is DesktopClipAction.Ready }
        val r = assertIs<DesktopClipAction.Ready>(ready!!.action)
        assertEquals(first.clip.id, ready!!.clip.id)
        assertEquals("Plan.pdf", File(r.path).name)
        assertTrue(pdf.readBytes().contentEquals(File(r.path).readBytes()))
        phone.markDesktopClipApplied(ready!!.clip.id)
        assertNull(phone.desktopClipForClipboard())
    }

    @Test
    fun settingOffMeansNothing() = runBlocking {
        // Case: the phone turns desktopClipToClipboard off; the Mac copies a note.
        // Expected: the note reaches the phone's History, but the phone's answer is null.
        val (mac, phone) = pair()
        phone.updateSettings(phone.settings().copy(desktopClipToClipboard = false))
        assertEquals(false, phone.settings().desktopClipToClipboard)
        assertNotNull(mac.recordClip(NewClip(NewClip.Content.Text("Gate code 4521"), null)))
        waitUntil("note offered") { phone.history("").any { it.text == "Gate code 4521" } }
        assertNull(phone.desktopClipForClipboard())
    }

    // Phone copy → computer clipboard (the reverse direction, same cores)

    @Test
    fun phoneTextReachesTheMacClipboardOnceAndNeverThePhone() = runBlocking {
        // Case: Ann copies a note and then a link on her Pixel (Windows uses the same call); the
        // Mac takes after each arrives; the phone takes too; then a local change on the Mac
        // noticed after a third phone copy.
        // Expected: the Mac gets "Pick up milk" (TEXT, from "Ann's Pixel"), then null; the link
        // (LINK), then null; the phone always null; the third copy null when the local change is
        // later, and nothing after that either (never applied, but no longer newest-and-unblocked).
        val (mac, phone) = pair()
        assertNotNull(phone.recordClip(NewClip(NewClip.Content.Text("Pick up milk"), null)))
        waitUntil("note on the Mac") { mac.history("").any { it.text == "Pick up milk" } }
        assertNull(phone.takePhoneClipForClipboard(0))
        val c = assertNotNull(mac.takePhoneClipForClipboard(0))
        assertEquals("Pick up milk", c.text)
        assertEquals(FavoriteKind.TEXT, c.kind)
        assertEquals("Ann's Pixel", c.fromDevice)
        assertNull(mac.takePhoneClipForClipboard(0))

        assertNotNull(phone.recordClip(NewClip(NewClip.Content.Link("https://example.com/menu"), null)))
        waitUntil("link on the Mac") { mac.history("").any { it.text == "https://example.com/menu" } }
        val l = assertNotNull(mac.takePhoneClipForClipboard(0))
        assertEquals(FavoriteKind.LINK, l.kind)
        assertEquals("https://example.com/menu", l.text)
        assertNull(mac.takePhoneClipForClipboard(0))

        assertNotNull(phone.recordClip(NewClip(NewClip.Content.Text("Gate code 4521"), null)))
        waitUntil("third on the Mac") { mac.history("").any { it.text == "Gate code 4521" } }
        assertNull(mac.takePhoneClipForClipboard(System.currentTimeMillis() + 60_000))
    }

    @Test
    fun macSettingOffMeansNothingForPhoneCopies() = runBlocking {
        // Case: the Mac turns desktopClipToClipboard off; the phone copies a note; then on again.
        // Expected: off → null (the note is in the Mac's History); on → the note.
        val (mac, phone) = pair()
        mac.updateSettings(mac.settings().copy(desktopClipToClipboard = false))
        assertNotNull(phone.recordClip(NewClip(NewClip.Content.Text("Swim bag"), null)))
        waitUntil("note on the Mac") { mac.history("").any { it.text == "Swim bag" } }
        assertNull(mac.takePhoneClipForClipboard(0))
        mac.updateSettings(mac.settings().copy(desktopClipToClipboard = true))
        assertEquals("Swim bag", mac.takePhoneClipForClipboard(0)?.text)
    }
}
