package com.localpocket.windows

import com.localpocket.windows.platform.*
import java.io.File
import java.nio.file.Files
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** Windows-side logic that needs no Windows: hotkeys, Run key, single instance, DPAPI wrapper, file names. */
class PlatformTest {
    private fun tempDir(): File = Files.createTempDirectory("fs-win-test").toFile().apply { deleteOnExit() }

    // MARK: Hotkey

    @Test fun hotKeyDefault() {
        // Case: the default quick panel shortcut.
        // Expected: Ctrl+Alt+V — MOD_CONTROL|MOD_ALT (0x3) and VK 'V' (0x56); displayed "Ctrl+Alt+V".
        val d = HotKeyShortcut.quickPanelDefault
        assertEquals(0x3, d.modifiers)
        assertEquals(0x56, d.vk)
        assertEquals("Ctrl+Alt+V", d.display)
    }

    @Test fun hotKeyParseVariants() {
        // Case: parsing typed shortcuts with spacing, case and aliases.
        // Expected: same modifiers/keys whatever the spelling; display in Windows order Ctrl, Alt, Shift, Win.
        assertEquals(HotKeyShortcut(0x2 or 0x4, 0x20, "Space"), HotKeyShortcut.parse("ctrl + shift + space"))
        assertEquals(HotKeyShortcut(0x8 or 0x1, 0x74, "F5"), HotKeyShortcut.parse("Win+Alt+F5"))
        assertEquals("Ctrl+Alt+Shift+Win+K", HotKeyShortcut.parse("Windows+Shift+Alt+Control+k")!!.display)
        assertEquals(HotKeyShortcut(0x2, 0x31, "1"), HotKeyShortcut.parse("Ctrl+1"))
        assertEquals(HotKeyShortcut(0x2, 0xC0, "`"), HotKeyShortcut.parse("Ctrl+`"))
    }

    @Test fun hotKeyParseRejects() {
        // Case: shortcuts that would break typing or are not shortcuts.
        // Expected: null for no Ctrl/Alt/Win, Shift-only, two keys, unknown keys, F25, empty.
        assertNull(HotKeyShortcut.parse("V"))
        assertNull(HotKeyShortcut.parse("Shift+V"))
        assertNull(HotKeyShortcut.parse("Ctrl+A+B"))
        assertNull(HotKeyShortcut.parse("Ctrl+Banana"))
        assertNull(HotKeyShortcut.parse("Ctrl+F25"))
        assertNull(HotKeyShortcut.parse("Ctrl+Alt"))
        assertNull(HotKeyShortcut.parse(""))
    }

    @Test fun hotKeyRoundTripThroughDisplay() {
        // Case: a shortcut is saved as its display text and parsed back at the next start.
        // Expected: identical shortcut for every key family.
        for (s in listOf("Ctrl+Alt+V", "Ctrl+Shift+Space", "Alt+F12", "Shift+Win+PageDown", "Ctrl+Insert")) {
            val p = HotKeyShortcut.parse(s)!!
            assertEquals(p, HotKeyShortcut.parse(p.display), s)
            assertEquals(s, p.display)
        }
    }

    @Test fun hotKeyFromKeyPress() {
        // Case: the Settings recorder turns AWT key presses into shortcuts.
        // Expected: Ctrl+Alt+K accepted; plain K, Shift+K and a bare modifier refused; Meta maps to Win.
        val k = java.awt.event.KeyEvent.VK_K
        assertEquals("Ctrl+Alt+K", HotKeyShortcut.fromKeyPress(k, ctrl = true, alt = true, shift = false, meta = false)!!.display)
        assertNull(HotKeyShortcut.fromKeyPress(k, false, false, false, false))
        assertNull(HotKeyShortcut.fromKeyPress(k, false, false, true, false))
        assertNull(HotKeyShortcut.fromKeyPress(java.awt.event.KeyEvent.VK_CONTROL, true, false, false, false))
        assertEquals("Win+F3", HotKeyShortcut.fromKeyPress(java.awt.event.KeyEvent.VK_F3, false, false, false, true)!!.display)
    }

    @Test fun noHotKeyServiceNeverRegistersForReal() {
        // Case: the Mac/test hotkey service with a shortcut "taken by another app".
        // Expected: register returns false for the taken one and true otherwise; unregister clears it.
        val s = NoHotKeyService()
        s.taken.add(HotKeyShortcut.quickPanelDefault)
        assertFalse(s.register(HotKeyShortcut.quickPanelDefault) {})
        assertTrue(s.register(HotKeyShortcut.parse("Ctrl+Shift+Space")!!) {})
        assertEquals("Ctrl+Shift+Space", s.registered!!.display)
        s.unregister()
        assertNull(s.registered)
    }

    // MARK: Start at login

    @Test fun runKeyCommandAndExecutable() {
        // Case: the Run value written for an install path with spaces, and reading it back.
        // Expected: quoted executable + --background; executableOf strips quotes and arguments.
        val exe = "C:\\Users\\Ann Lee\\AppData\\Local\\FaveShare\\FaveShare.exe"
        assertEquals("\"$exe\" --background", StartAtLogin.command(exe))
        assertEquals(exe, StartAtLogin.executableOf(StartAtLogin.command(exe)))
        assertEquals("C:\\x.exe", StartAtLogin.executableOf("C:\\x.exe --background"))
        assertNull(StartAtLogin.executableOf("  "))
    }

    @Test fun startAtLoginOnByDefaultOnce() {
        // Case: first start of an installed build, then the user turns it off, then the app starts again.
        // Expected: on after the first start; stays off after the user's choice (the default is applied once).
        val key = MemoryRunKey()
        val prefs = AppPrefs(File(tempDir(), "p.properties"))
        val login = StartAtLogin(key, prefs, "C:\\FaveShare\\FaveShare.exe")
        assertTrue(login.applyDefault())
        assertEquals("\"C:\\FaveShare\\FaveShare.exe\" --background", key.values["FaveShare"])
        assertTrue(login.set(false))
        assertNull(key.values["FaveShare"])
        assertFalse(StartAtLogin(key, prefs, "C:\\FaveShare\\FaveShare.exe").applyDefault())
        assertNull(key.values["FaveShare"])
    }

    @Test fun startAtLoginRepairsStalePath() {
        // Case: the app was reinstalled to another folder while the Run entry pointed at the old one.
        // Expected: the entry is rewritten to the current executable; matching paths (any case) are left alone.
        val key = MemoryRunKey()
        val prefs = AppPrefs(null)
        prefs.setBool(AppPrefs.LOGIN_DEFAULT_APPLIED, true)
        key.set("FaveShare", "\"C:\\Old\\FaveShare.exe\" --background")
        StartAtLogin(key, prefs, "C:\\New\\FaveShare.exe").applyDefault()
        assertEquals("\"C:\\New\\FaveShare.exe\" --background", key.values["FaveShare"])
        key.set("FaveShare", "\"c:\\new\\faveshare.exe\" --background")
        StartAtLogin(key, prefs, "C:\\New\\FaveShare.exe").applyDefault()
        assertEquals("\"c:\\new\\faveshare.exe\" --background", key.values["FaveShare"])
    }

    @Test fun startAtLoginDevRunsNeverWrite() {
        // Case: a dev run (no installed executable) applying the default and turning the switch on.
        // Expected: nothing written to the Run key; set(true) reports failure; set(false) succeeds.
        val key = MemoryRunKey()
        val login = StartAtLogin(key, AppPrefs(null), null)
        assertFalse(login.applyDefault())
        assertFalse(login.set(true))
        assertTrue(key.values.isEmpty())
        assertTrue(login.set(false))
    }

    @Test fun appPrefsPersist() {
        // Case: preferences written, then read by a new instance from the same file.
        // Expected: values survive; null removes a key; booleans default when missing.
        val f = File(tempDir(), "windows-app.properties")
        val a = AppPrefs(f)
        a.set(AppPrefs.HOTKEY, "Ctrl+Shift+Space")
        a.setBool(AppPrefs.HISTORY_NOTE_DISMISSED, true)
        a.set(AppPrefs.LANGUAGE, "de"); a.set(AppPrefs.LANGUAGE, null)
        val b = AppPrefs(f)
        assertEquals("Ctrl+Shift+Space", b.get(AppPrefs.HOTKEY))
        assertTrue(b.getBool(AppPrefs.HISTORY_NOTE_DISMISSED, false))
        assertNull(b.get(AppPrefs.LANGUAGE))
        assertTrue(b.getBool("missing", true))
    }

    // MARK: Single instance

    @Test fun launchRequestParseAndWire() {
        // Case: "Send to" arguments (paths with spaces and non-ASCII) plus --background, through the wire format.
        // Expected: flags are not files; files and the background flag survive encode/decode exactly.
        val r = LaunchRequest.parse(listOf("--background", "C:\\a b\\x.pdf", "D:\\照片\\猫.jpg"))
        assertEquals(LaunchRequest(listOf("C:\\a b\\x.pdf", "D:\\照片\\猫.jpg"), true), r)
        assertEquals(r, LaunchRequest.decode(LaunchRequest.encode(r)))
        assertEquals(LaunchRequest(emptyList(), false), LaunchRequest.decode(LaunchRequest.encode(LaunchRequest.parse(emptyList()))))
    }

    @Test fun singleInstanceHandOff() {
        // Case: the first instance holds the data folder; a second launch sends two files.
        // Expected: the second acquire fails; handOff is acknowledged and delivers exactly the request; after close a new acquire works.
        val dir = tempDir()
        val first = SingleInstance.acquire(dir)!!
        val got = java.util.concurrent.LinkedBlockingQueue<LaunchRequest>()
        first.listen { got.add(it) }
        assertNull(SingleInstance.acquire(dir))
        val req = LaunchRequest(listOf("C:\\one.txt", "C:\\two words.png"), false)
        assertTrue(SingleInstance.handOff(dir, req))
        assertEquals(req, got.poll(3, java.util.concurrent.TimeUnit.SECONDS))
        first.close()
        val again = SingleInstance.acquire(dir)
        assertNotNull(again)
        again.close()
    }

    @Test fun singleInstanceRejectsWrongToken() {
        // Case: a process that can reach the port but did not read the token sends a request.
        // Expected: no hand-off is delivered and no acknowledgement is sent.
        val dir = tempDir()
        val first = SingleInstance.acquire(dir)!!
        val got = java.util.concurrent.LinkedBlockingQueue<LaunchRequest>()
        first.listen { got.add(it) }
        val port = File(dir, "instance.port").readText().split(' ')[0].toInt()
        val ack = java.net.Socket("127.0.0.1", port).use { s ->
            s.soTimeout = 2000
            s.getOutputStream().write("wrongtoken\nF C:\\evil.exe\n\u0000".toByteArray())
            runCatching { s.getInputStream().read() }.getOrDefault(-1)
        }
        assertEquals(-1, ack)
        assertNull(got.poll(500, java.util.concurrent.TimeUnit.MILLISECONDS))
        first.close()
    }

    @Test fun handOffWithoutRunningInstance() {
        // Case: a stale port file and no listener.
        // Expected: handOff reports false (the launcher then shows "already running" instead of hanging).
        val dir = tempDir()
        File(dir, "instance.port").writeText("1 abc")
        assertFalse(SingleInstance.handOff(dir, LaunchRequest(emptyList(), false), timeoutMs = 500))
    }

    // MARK: DPAPI secret store

    /** A stand-in for DPAPI: XOR with a key byte plus a header, so wrapping is visible and reversible. */
    private class FakeDpapi(private val k: Int = 0x5A) : Dpapi {
        override fun protect(plain: ByteArray) = byteArrayOf(0x44, 0x50) + plain.map { (it.toInt() xor k).toByte() }
        override fun unprotect(blob: ByteArray): ByteArray {
            require(blob.size >= 2 && blob[0] == 0x44.toByte() && blob[1] == 0x50.toByte()) { "not ours" }
            return blob.drop(2).map { (it.toInt() xor k).toByte() }.toByteArray()
        }
    }

    @Test fun dpapiStoreRoundTrip() {
        // Case: set, get, overwrite and delete a secret through the DPAPI wrapper.
        // Expected: values round-trip; the file on disk is the wrapped blob, never the plain bytes; delete removes the file.
        val dir = tempDir()
        val store = DpapiSecretStore(dir, FakeDpapi())
        val secret = "group-key-0123456789".toByteArray()
        store.set("lp.group.key", secret)
        assertTrue(secret.contentEquals(store.get("lp.group.key")))
        val file = File(dir, DpapiSecretStore.fileName("lp.group.key"))
        assertTrue(file.isFile)
        assertFalse(file.readBytes().contentEquals(secret))
        store.set("lp.group.key", byteArrayOf(1, 2, 3))
        assertTrue(byteArrayOf(1, 2, 3).contentEquals(store.get("lp.group.key")))
        store.delete("lp.group.key")
        assertNull(store.get("lp.group.key"))
        assertFalse(file.exists())
        assertTrue(dir.listFiles()!!.none { it.name.endsWith(".tmp") })
    }

    @Test fun dpapiStoreForeignBlobReadsAsMissing() {
        // Case: a secrets file copied from another user (DPAPI refuses it).
        // Expected: get returns null instead of throwing; another key is unaffected.
        val dir = tempDir()
        val store = DpapiSecretStore(dir, FakeDpapi())
        store.set("ok", byteArrayOf(9))
        File(dir, DpapiSecretStore.fileName("bad")).writeBytes(byteArrayOf(0, 1, 2))
        assertNull(store.get("bad"))
        assertTrue(byteArrayOf(9).contentEquals(store.get("ok")))
    }

    @Test fun dpapiFileNames() {
        // Case: keys with characters Windows file names can't hold, and an empty key.
        // Expected: safe characters kept, others as %XX of UTF-8, ".dpapi" suffix, distinct keys stay distinct.
        assertEquals("lp.group.key.dpapi", DpapiSecretStore.fileName("lp.group.key"))
        assertEquals("a%3Ab%2Fc%3F.dpapi", DpapiSecretStore.fileName("a:b/c?"))
        assertEquals("%E7%8C%AB.dpapi", DpapiSecretStore.fileName("猫"))
        assertEquals("%.dpapi", DpapiSecretStore.fileName(""))
        assertTrue(DpapiSecretStore.fileName("a/b") != DpapiSecretStore.fileName("a_b"))
    }

    // MARK: File names and Save as

    @Test fun exportNamesThroughTheCore() {
        // Case: names from other devices exported on Windows through the core's export_file_name (real FFI).
        // Expected: invalid characters → "-", reserved names prefixed "_", trailing dots/spaces dropped, NFD → NFC.
        assertEquals("a-b-c.txt", FileExport.safeName("a:b|c.txt"))
        assertEquals("_CON.txt", FileExport.safeName("CON.txt"))
        assertEquals("report", FileExport.safeName("report. . "))
        assertEquals("Café.pdf", FileExport.safeName("Cafe\u0301.pdf"))
    }

    @Test fun exportNamesKotlinFallback() {
        // Case: the Kotlin fallback rules (used only if the native library isn't loaded).
        // Expected: same results as the core for the common cases; empty → fallback.
        assertEquals("a-b-c.txt", FileExport.fallbackSafeName("a:b|c.txt", "File"))
        assertEquals("_LPT1", FileExport.fallbackSafeName("LPT1", "File"))
        assertEquals("File", FileExport.fallbackSafeName(" ..", "File"))
    }

    @Test fun fallbackNamesMatchTheCore() {
        // Case: the Kotlin fallback and the core's export_file_name (real FFI) on the same names:
        // reserved names in any case and with spaces before the extension, leading dots and spaces,
        // DEL and C1 control characters, NFD, emoji, names over 255 UTF-8 bytes / UTF-16 units with
        // short, long and no extensions, empty names with empty and invalid fallbacks.
        // Expected: identical results for every input (regression: the fallback kept leading dots,
        // did not shorten long names and missed "con .txt" / DEL).
        val long = "x".repeat(300)
        val names = listOf(
            "a:b|c.txt", "CON.txt", "con", "Con .txt", "COM1.log", "lpt9", "COM10.txt", "nul.tar.gz", "AUX ",
            ".hidden", "..", " .. ", " lead.txt", "trail. . ", "x\u007fy\u0085z.txt", "tab\tnew\nline",
            "Cafe\u0301.pdf", "🎉 party.png", "report.PDF", "$long.txt", "$long.verylongextension123",
            "é".repeat(200) + ".txt", "🎉".repeat(140) + ".png", "$long.", "a".repeat(254) + ". b",
            "", " ", "?", "<>",
        )
        for (n in names) for (fb in listOf("File", "", "CON", "a/b")) {
            assertEquals(com.localpocket.core.ffi.exportFileName(n, fb), FileExport.fallbackSafeName(n, fb), "name=$n fallback=$fb")
        }
    }

    @Test fun textFavoritesSavedAsFiles() {
        // Case: "Save as…" for a note and for a link.
        // Expected: note → "<title>.txt" with the body; link → "<title>.url" internet shortcut with CRLF lines.
        assertEquals("Wi-Fi at grandma's.txt", FileExport.textFileName("Wi-Fi at grandma's", false))
        assertEquals("Lemon cake-.url", FileExport.textFileName("Lemon cake?", true))
        assertEquals("[InternetShortcut]\r\nURL=https://x.y/\r\n", String(FileExport.textFileContent("https://x.y/", true)))
        assertEquals("héllo", String(FileExport.textFileContent("héllo", false), Charsets.UTF_8))
    }

    @Test fun saveAsCopiesAtomically() {
        // Case: copying a favorite's file to a chosen place that already has a file of that name.
        // Expected: target replaced with the source bytes, no temp file left behind.
        val dir = tempDir()
        val src = File(dir, "src.bin").apply { writeBytes(ByteArray(1000) { it.toByte() }) }
        val dst = File(dir, "out.bin").apply { writeText("old") }
        FileExport.copy(src, dst)
        assertTrue(src.readBytes().contentEquals(dst.readBytes()))
        assertEquals(listOf("out.bin", "src.bin"), dir.list()!!.sorted())
    }

    @Test fun sendToShortcutScript() {
        // Case: the PowerShell line that writes the Send To shortcut, with a quote in the user folder.
        // Expected: single quotes doubled, target and icon set, saved.
        val s = SendToShortcut.script(File("C:\\Users\\O'Neil\\SendTo\\FaveShare.lnk"), "C:\\Users\\O'Neil\\FaveShare.exe")
        assertTrue(s.contains("CreateShortcut('C:\\Users\\O''Neil\\SendTo\\FaveShare.lnk')"), s)
        assertTrue(s.contains("TargetPath='C:\\Users\\O''Neil\\FaveShare.exe'"), s)
        assertTrue(s.endsWith("\$s.Save()"), s)
        assertEquals(File("C:\\R", "Microsoft\\Windows\\SendTo").path, SendToShortcut.folder(mapOf("APPDATA" to "C:\\R"))!!.path)
    }

    // MARK: Data folder and device name

    @Test fun dataDirRules() {
        // Case: where the data lives for -Dlp.dataDir, Windows, and the Mac dev build.
        // Expected: the property wins; Windows → %LOCALAPPDATA%\LocalPocket; elsewhere a temp folder, never Application Support.
        assertEquals(File("/x/y").path, Os.dataDir(emptyMap(), { if (it == "lp.dataDir") "/x/y" else null }, true).path)
        assertEquals(File("C:\\L", "LocalPocket").path, Os.dataDir(mapOf("LOCALAPPDATA" to "C:\\L"), { null }, true).path)
        val dev = Os.dataDir(mapOf("LOCALAPPDATA" to "C:\\L"), { if (it == "java.io.tmpdir") "/tmp" else null }, false)
        assertEquals(File("/tmp", "LocalPocket-desktop-dev").path, dev.path)
        assertFalse(dev.path.contains("Application Support"))
    }

    @Test fun computerName() {
        // Case: the device name on Windows.
        // Expected: COMPUTERNAME when set.
        assertEquals("ANN-LAPTOP", Os.computerName(mapOf("COMPUTERNAME" to "ANN-LAPTOP")))
    }
}
