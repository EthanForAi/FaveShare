package com.localpocket.windows

import androidx.compose.ui.test.ExperimentalTestApi
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.runComposeUiTest
import com.localpocket.core.ActivityLog
import com.localpocket.core.DeviceKind
import com.localpocket.shared.fake.FakeCore
import com.localpocket.shared.theme.FaveTheme
import com.localpocket.windows.model.SidebarItem
import com.localpocket.windows.platform.ClipFormats
import com.localpocket.windows.platform.FakeSnapshot
import com.localpocket.windows.ui.SettingsScreen
import kotlinx.coroutines.delay
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.swing.Swing
import kotlinx.coroutines.runBlocking
import java.io.File
import java.nio.file.Files
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** The Windows app's activity log (docs/activity-log.md): start, what is logged, Settings, no user content. */
class ActivityLogWindowsTest {
    private val dirs = ArrayList<File>()
    private fun tempDir(name: String): File = Files.createTempDirectory("win-log-$name-").toFile().also { dirs.add(it) }

    @AfterTest
    fun tearDown() {
        ActivityLog.resetForTests()
        dirs.forEach { it.deleteRecursively() }
    }

    private fun logText(dataDir: File): String =
        logDir(dataDir).listFiles().orEmpty().filter { it.name.endsWith(".log") }.sortedBy { it.name }.joinToString("\n") { it.readText() }

    /** Starts the real log in a temp data dir, then an app on FakeCore. */
    private fun started(core: FakeCore = FakeCore("Ann's PC", DeviceKind.WINDOWS)): Pair<TestApp, File> {
        val data = tempDir("data")
        assertTrue(startActivityLog(data))
        return TestApp(core) to data
    }

    private fun waitFor(what: String, check: () -> Boolean) = runBlocking {
        val end = System.currentTimeMillis() + 5000
        while (!runCatching(check).getOrDefault(false)) {
            if (System.currentTimeMillis() > end) throw AssertionError("timed out: $what\nrecent: ${ActivityLog.recent().takeLast(20)}")
            delay(20)
        }
    }

    private fun logged(line: String) = ActivityLog.recent().any { line in it }

    @Test fun startsInDataDirLogsWithTheHeader() {
        // Case: startActivityLog(<data dir>) as main() does before the core starts.
        // Expected: <data dir>/logs/app-<date>.log exists with "App 1.2.1", the OS name, "Device: … \"<computer name>\"",
        //   "Locale:", "Time zone:" and the start line.
        val data = tempDir("start")
        assertTrue(startActivityLog(data))
        val text = logText(data)
        assertTrue(logDir(data).listFiles().orEmpty().any { it.name.startsWith("app-") && it.name.endsWith(".log") })
        for (part in listOf("App ${Version.APP}", System.getProperty("os.name"), "Device: ", "\"${com.localpocket.windows.platform.Os.computerName()}\"", "Locale: ", "Time zone: ", "FaveShare started"))
            assertTrue(part in text, "missing '$part' in:\n$text")
    }

    @Test fun userActionsWriteUiLines() {
        // Case: on a running app: open Devices, pause sync, create a note, change a setting, clear History, a warning toast.
        // Expected: one line each: screen "sidebar Devices", ui "Toggle Pause Sync" + "Setting syncPaused: false → true",
        //   ui "New favorite (N chars)", ui "Setting historyRetentionDays: 1 → 7", ui "Clear History",
        //   warn error "<toast text>"; all of them also in the log file.
        val (app, data) = started()
        val env = app.env
        runBlocking {
            kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.Swing) { env.library.select(SidebarItem.Devices) }
            env.toggleSyncPaused()
            env.library.createText("", "Buy milk", null)
            env.settings.update { it.copy(historyRetentionDays = 7) }
            env.history.clear()
            env.toasts.show("Couldn't reach Ann's Mac.", com.localpocket.windows.model.Toasts.Style.WARNING)
        }
        for (l in listOf("INFO screen sidebar Devices", "INFO ui Toggle Pause Sync", "INFO ui Setting syncPaused: false → true", "INFO ui New favorite (8 chars)",
                "INFO ui Setting historyRetentionDays: 1 → 7", "INFO ui Clear History", "WARN error Couldn't reach Ann's Mac.")) {
            assertTrue(logged(l), "missing '$l' in ${ActivityLog.recent()}")
        }
        val text = logText(data)
        assertTrue(Regex("INFO +ui +Toggle Pause Sync").containsMatchIn(text), text)
        assertTrue(Regex("WARN +error +Couldn't reach Ann's Mac.").containsMatchIn(text), text)
        assertFalse("Buy milk" in text)
    }

    @Test fun windowsAndShortcutsAreLogged() {
        // Case: hide and show the main window, open Settings and the quick panel, quit.
        // Expected: life "main window hidden (running in the tray)" / "main window shown", screen "Settings window",
        //   screen "Quick panel", ui "Quit FaveShare" + life "quit".
        val (app, _) = started()
        val env = app.env
        var quit = false
        env.onQuit = { quit = true }
        env.mainWindowVisible = false
        env.openMainWindow()
        env.openSettings()
        env.showQuickPanel()
        env.quit()
        assertTrue(quit)
        for (l in listOf("INFO life main window hidden (running in the tray)", "INFO life main window shown", "INFO screen Settings window",
                "INFO screen Quick panel", "INFO ui Quit FaveShare", "INFO life quit"))
            assertTrue(logged(l), "missing '$l' in ${ActivityLog.recent()}")
    }

    @Test fun clipboardCapturesAreKindAndSizeOnly() {
        // Case: History on; another app copies a distinctive text, then a password manager copies a private one.
        // Expected: "clip clip captured: text 24 chars" for the first; the second is skipped (debug "clip skipped");
        //   neither text appears in the log.
        val (app, data) = started()
        val clip = app.clipboard
        runBlocking { app.env.settings.refresh() }
        clip.copy(FakeSnapshot(setOf(ClipFormats.TEXT), text = "Walrus-Clipboard-Text-42"))
        runBlocking { app.env.clipboard.poll() }
        waitFor("captured") { logged("INFO clip clip captured: text 24 chars") }
        clip.copy(FakeSnapshot(setOf(ClipFormats.TEXT, ClipFormats.EXCLUDE_MONITOR), text = "Hunter2-Password-77"))
        runBlocking { app.env.clipboard.poll() }
        assertTrue(ActivityLog.recent().any { it.startsWith("DEBUG clip clip skipped") }, "${ActivityLog.recent()}")
        val text = logText(data)
        assertFalse("Walrus-Clipboard-Text-42" in text)
        assertFalse("Hunter2-Password-77" in text)
    }

    @Test fun exportUsesTheSaveDialogAndTheDefaultName() {
        // Case: Settings › Export activity log… with the Save dialog returning a file; then cancelled.
        // Expected: the dialog was offered "FaveShare-log-Ann's PC-<YYYY-MM-DD-HHmm>.txt"; the chosen file holds
        //   "FaveShare activity log" and the header; a cancelled dialog writes nothing and logs the cancel.
        val (app, _) = started()
        val target = File(tempDir("export"), "chosen.txt")
        app.desktop.saveTarget = target
        val out = assertNotNull(app.env.settings.exportLog(app.desktop, "Ann's PC"))
        assertEquals(target.canonicalPath, out.canonicalPath)
        assertTrue(app.desktop.calls.single().matches(Regex("saveAs FaveShare-log-Ann's PC-\\d{4}-\\d{2}-\\d{2}-\\d{4}\\.txt")), app.desktop.calls.toString())
        val text = target.readText()
        assertTrue(text.startsWith("FaveShare activity log") && "App ${Version.APP}" in text, text)
        app.desktop.saveTarget = null
        assertNull(app.env.settings.exportLog(app.desktop, "Ann's PC"))
        assertTrue(logged("INFO ui Export activity log cancelled"))
    }

    @Test fun exportWithoutALogShowsTheError() {
        // Case: the log never started (library missing); Export is chosen and a file picked.
        // Expected: toast "Couldn't export the activity log." (also kept in recent() as a shown error).
        ActivityLog.resetForTests()
        val app = TestApp()
        app.desktop.saveTarget = File(tempDir("noexport"), "x.txt")
        assertNull(app.env.settings.exportLog(app.desktop, "Ann's PC"))
        assertTrue(app.env.toasts.log.contains("Couldn't export the activity log."))
        assertTrue(logged("WARN error Couldn't export the activity log."))
    }

    @OptIn(ExperimentalTestApi::class)
    @Test fun settingsShowsSizeExportAndClearWithConfirm() = runComposeUiTest {
        // Case: open Settings; the Activity log group shows the size and the footnote; click Export, then Clear and confirm.
        // Expected: Export offers the default name; Clear opens "Clear the activity log?", Clear empties the log
        //   (the earlier marker line is gone) and shows "Activity log cleared".
        val (app, data) = started()
        ActivityLog.ui("marker-before-clear")
        app.desktop.saveTarget = File(tempDir("ui-export"), "ui.txt")
        setContent { FaveTheme { SettingsScreen(app.env, embedded = true) } }
        waitForTag("settings.exportLog")
        onNodeWithTag("settings.logFootnote").performScrollTo()
        onNodeWithTag("settings.exportLog").performScrollTo().performClick()
        waitFor { app.desktop.calls.any { it.startsWith("saveAs FaveShare-log-Ann's PC-") } }
        assertTrue(File(app.desktop.saveTarget!!.path).exists())
        onNodeWithTag("settings.clearLog").performScrollTo().performClick()
        waitForTag("settings.clearLog.confirm")
        assertTrue("marker-before-clear" in logText(data))
        onNodeWithTag("settings.clearLog.confirm").performClick()
        waitToast(app, "Activity log cleared")
        assertFalse("marker-before-clear" in logText(data))
    }

    @Test fun noUserContentReachesTheLog() {
        // Case: with the real log on, the user creates a favorite with distinctive text, a link, a collection,
        //   tags, searches, renames and copies, and imports a file with a distinctive name.
        // Expected: the actions are logged (ui lines exist) but none of the distinctive strings is in the log files.
        val (app, data) = started()
        val lib = app.env.library
        val file = File(tempDir("import"), "Secret-Filename-Ostrich.txt").apply { writeText("file body Ostrich") }
        runBlocking {
            val id = assertNotNull(lib.createText("Title-Flamingo-123", "Body-Narwhal-456 very private", null))
            lib.createText("", "https://private-axolotl-789.example/x", null)
            lib.collectionEditor = com.localpocket.windows.model.LibraryModel.CollectionEditor(null, "Collection-Quokka-321")
            lib.commitCollectionEditor()
            lib.setTags(id, listOf("Tag-Pangolin-654"))
            lib.rename(app.core.favorite(id), "Renamed-Capybara-987")
            lib.updateBody(id, "Edited-Okapi-111")
            kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.Swing) { lib.updateSearch("Search-Lemur-222") }
            lib.importFiles(listOf(file))
            lib.copy(listOf(id))
        }
        val text = logText(data)
        assertTrue(Regex("ui +New favorite").containsMatchIn(text), text)
        assertTrue(Regex("ui +Import 1 file").containsMatchIn(text), text)
        for (secret in listOf("Flamingo", "Narwhal", "axolotl", "Quokka", "Pangolin", "Capybara", "Okapi", "Lemur", "Ostrich"))
            assertFalse(secret in text, "'$secret' leaked into the log:\n$text")
    }
}
