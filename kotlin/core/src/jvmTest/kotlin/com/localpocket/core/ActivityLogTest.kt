package com.localpocket.core

import kotlinx.coroutines.runBlocking
import java.io.File
import java.nio.file.Files
import java.time.LocalDateTime
import java.util.Locale
import java.util.TimeZone
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * The Kotlin wrapper over the core's activity log writer (docs/activity-log.md), against the
 * REAL Rust writer (macOS dylib). The writer is one per process, so every test starts it in its
 * own temp folder.
 */
class ActivityLogTest {
    private val dirs = ArrayList<File>()
    private fun tempDir(name: String): File = Files.createTempDirectory("lp-log-$name-").toFile().also { dirs.add(it) }

    @AfterTest
    fun tearDown() {
        ActivityLog.resetForTests()
        dirs.forEach { it.deleteRecursively() }
    }

    private fun logText(dir: File): String = dir.listFiles().orEmpty().filter { it.name.endsWith(".log") }.sortedBy { it.name }.joinToString("\n") { it.readText() }

    @Test
    fun headerHasAppOsDeviceLocaleAndTimeZone() {
        // Case: build the header for Android 15 on a Pixel 9 named "Ann's Pixel", locale de-DE, zone Europe/Berlin.
        // Expected: five lines in the spec order: App <version> (<build>) <edition>, <OS> <version>,
        //   Device: <model> "<name>", Locale: <tag>, Time zone: <id>.
        val h = ActivityLog.header(ActivityLog.HeaderInfo("1.2.0", "20", "Android", "Android", "15 (API 35)", "Google Pixel 9", "Ann's Pixel",
            Locale.forLanguageTag("de-DE"), TimeZone.getTimeZone("Europe/Berlin")))
        assertEquals(listOf("App 1.2.0 (20) Android", "Android 15 (API 35)", "Device: Google Pixel 9 \"Ann's Pixel\"", "Locale: de-DE", "Time zone: Europe/Berlin"), h)
    }

    @Test
    fun startCreatesTheFolderAndWritesHeaderAndEvents() {
        // Case: start the log in a folder that does not exist yet, then log a ui line and a warning.
        // Expected: start returns true; the folder holds app-YYYY-MM-DD.log containing the header
        //   lines, "INFO  ui" + "Tapped Sync now" and "WARN" + "error" + the shown text; recent() has both.
        val dir = File(tempDir("start"), "logs")
        assertFalse(dir.exists())
        assertTrue(ActivityLog.start(dir, listOf("App 9.9 (99) Test", "Device: Test \"T\"")))
        assertTrue(ActivityLog.isStarted)
        ActivityLog.ui("Tapped Sync now")
        ActivityLog.shown("Couldn't reach the Mac")
        val files = dir.listFiles().orEmpty().map { it.name }
        assertTrue(files.any { it.matches(Regex("app-\\d{4}-\\d{2}-\\d{2}\\.log")) }, "files: $files")
        val text = logText(dir)
        assertTrue("App 9.9 (99) Test" in text, text)
        assertTrue(Regex("INFO +ui +Tapped Sync now").containsMatchIn(text), text)
        assertTrue(Regex("WARN +error +Couldn't reach the Mac").containsMatchIn(text), text)
        assertTrue(ActivityLog.recent().containsAll(listOf("INFO ui Tapped Sync now", "WARN error Couldn't reach the Mac")))
        val info = assertNotNull(ActivityLog.info())
        assertTrue(info.totalBytes > 0)
        assertEquals(dir.canonicalPath, File(info.dir).canonicalPath)
    }

    @Test
    fun exportMergesIntoOneTxtWithTheHeader() {
        // Case: start, log a line, export to another folder under the spec's default name.
        // Expected: the returned file exists with that name, starts with "FaveShare activity log",
        //   has the header and the logged line (prefixed with the process "app").
        val dir = tempDir("export-src")
        ActivityLog.start(dir, listOf("App 1.0 (1) Test", "Locale: en"))
        ActivityLog.ui("Opened Settings for the export test")
        val name = ActivityLog.exportFileName("QA PC", LocalDateTime.of(2026, 12, 2, 16, 5))
        assertEquals("FaveShare-log-QA PC-2026-12-02-1605.txt", name)
        val out = assertNotNull(ActivityLog.export(tempDir("export-dst"), name))
        assertTrue(out.exists())
        assertEquals(name, out.name)
        val text = out.readText()
        assertTrue(text.startsWith("FaveShare activity log"), text)
        assertTrue("App 1.0 (1) Test" in text)
        assertTrue(Regex("app +.*Opened Settings for the export test").containsMatchIn(text), text)
    }

    @Test
    fun clearDeletesTheLines() {
        // Case: log a distinctive line, clear, log another.
        // Expected: after clear the first line is gone from the folder; the next line is written again.
        val dir = tempDir("clear")
        ActivityLog.start(dir, listOf("App 1.0 (1) Test"))
        ActivityLog.ui("before-clear-marker")
        assertTrue("before-clear-marker" in logText(dir))
        ActivityLog.clear()
        assertFalse("before-clear-marker" in logText(dir))
        ActivityLog.ui("after-clear-marker")
        assertTrue("after-clear-marker" in logText(dir))
    }

    @Test
    fun withoutStartEverythingIsANoOp() {
        // Case: never started (fake cores, previews): log, info, export, clear.
        // Expected: nothing throws; info and export are null; recent() still keeps the line for tests.
        ActivityLog.resetForTests()
        ActivityLog.ui("Tapped something")
        ActivityLog.clear()
        assertNull(ActivityLog.info())
        assertNull(ActivityLog.export(tempDir("noop"), "x.txt"))
        assertEquals(listOf("INFO ui Tapped something"), ActivityLog.recent())
    }

    @Test
    fun aFailingBackendLeavesTheLogOff() {
        // Case: a backend whose start throws (folder can't be created, library missing).
        // Expected: start returns false, isStarted stays false, later calls don't throw.
        val broken = object : ActivityLog.Backend {
            override fun start(dir: String, process: String, utcOffsetMinutes: Int, header: List<String>) = throw IllegalStateException("no")
            override fun event(level: ActivityLog.Level, area: String, message: String) = error("unused")
            override fun info(): ActivityLog.Info? = error("unused")
            override fun export(destDir: String, fileName: String, header: List<String>): String = error("unused")
            override fun clear() = error("unused")
        }
        assertFalse(ActivityLog.start(tempDir("broken"), emptyList(), using = broken))
        assertFalse(ActivityLog.isStarted)
        ActivityLog.info("start", "still fine")
    }

    @Test
    fun helpersNeverCarryContent() {
        // Case: summarise settings changes (incl. excluded apps), a peer list and clips.
        // Expected: settings as "name: old → new", apps only as a count; peers as instance kind code g s i j;
        //   clips as kind + size; no text, URL, app or file name appears.
        val diff = ActivityLog.settingsDiff(Settings(), Settings(historyEnabled = false, excludedApps = listOf("SecretVault.exe")))
        assertEquals(listOf("historyEnabled: true → false", "excludedApps: 0 → 1 apps"), diff)
        val peers = listOf(
            PeerEndpoint("192.168.1.5", 47700, "Ann's Mac", DeviceKind.MAC, "K7Q2", "tag", "inst-1", acceptsInvites = true, sharedTag = null, acceptsJoinRequests = false),
            PeerEndpoint("192.168.1.6", 47700, "Bob", DeviceKind.ANDROID, null, null, null, acceptsInvites = false, sharedTag = "s", acceptsJoinRequests = true),
        )
        assertEquals("2 peers: inst-1 mac K7Q2 g - i=1 j=0; ? android - - s i=0 j=1", ActivityLog.peerSummary(peers))
        assertEquals("0 peers", ActivityLog.peerSummary(emptyList()))
        assertEquals("text 11 chars", ActivityLog.clipDescription(NewClip(NewClip.Content.Text("secret note"), null)))
        assertEquals("link 19 chars", ActivityLog.clipDescription(NewClip(NewClip.Content.Link("https://secret.test"), null)))
        assertEquals("image image/png 3 bytes", ActivityLog.clipDescription(NewClip(NewClip.Content.ImageData(byteArrayOf(1, 2, 3), "image/png"), null)))
        assertEquals("(named button)", ActivityLog.safeLabel("Delete “Recipes”"))
        assertEquals("Sync now", ActivityLog.safeLabel("Sync now"))
        assertEquals("FaveShare-log-a-b-2026-01-02-0304.txt", ActivityLog.exportFileName("a/b", LocalDateTime.of(2026, 1, 2, 3, 4)))
    }

    @Test
    fun realCoreOperationsNeverWriteUserContent() = runBlocking {
        // Case: start the log, start a REAL core, create a text favorite, a link, a collection, tags and a clip
        //   with distinctive content, then export.
        // Expected: the core logged its operations (area "op"), but none of the distinctive strings
        //   (text, URL, collection name, tag, clip text) appears in the log files or the export.
        val logDir = tempDir("content-logs")
        ActivityLog.start(logDir, listOf("App test"))
        val core = RustFaveCore.start(tempDir("content-core"), "Log Test PC", DeviceKind.WINDOWS, MemorySecretStore(),
            options = RustFaveCore.Options(networkAllowed = false, testMode = true))
        try {
            val col = core.createCollection("ZebraCollection8812", null)
            val id = core.createText("PurpleTitle4471", "Pineapple-Secret-Body-9917", FavoriteKind.TEXT, col)
            core.createText(null, "https://hidden-site-5521.example/path", FavoriteKind.LINK, null)
            core.setTags(id, listOf("TagMango3390"))
            core.recordClip(NewClip(NewClip.Content.Text("ClipboardWalrus6604"), null))
        } finally { core.shutdown() }
        val out = assertNotNull(ActivityLog.export(tempDir("content-export"), "x.txt")).readText()
        val files = logText(logDir)
        assertTrue(Regex("\\bop\\b").containsMatchIn(files), "the core should log its operations:\n$files")
        for (secret in listOf("ZebraCollection8812", "PurpleTitle4471", "Pineapple-Secret-Body-9917", "hidden-site-5521", "TagMango3390", "ClipboardWalrus6604")) {
            assertFalse(secret in files, "'$secret' leaked into the log files:\n$files")
            assertFalse(secret in out, "'$secret' leaked into the export")
        }
    }
}
