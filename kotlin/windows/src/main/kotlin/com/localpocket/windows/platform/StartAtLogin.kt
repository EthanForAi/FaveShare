package com.localpocket.windows.platform

import com.sun.jna.platform.win32.Advapi32Util
import com.sun.jna.platform.win32.WinReg
import java.io.File
import java.util.Properties

/** The values under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` (behind an interface for tests). */
interface RunKey {
    fun get(name: String): String?
    fun set(name: String, command: String)
    fun delete(name: String)
}

class WindowsRunKey : RunKey {
    private val path = "Software\\Microsoft\\Windows\\CurrentVersion\\Run"
    override fun get(name: String): String? =
        if (Advapi32Util.registryValueExists(WinReg.HKEY_CURRENT_USER, path, name)) Advapi32Util.registryGetStringValue(WinReg.HKEY_CURRENT_USER, path, name) else null
    override fun set(name: String, command: String) = Advapi32Util.registrySetStringValue(WinReg.HKEY_CURRENT_USER, path, name, command)
    override fun delete(name: String) { if (get(name) != null) Advapi32Util.registryDeleteValue(WinReg.HKEY_CURRENT_USER, path, name) }
}

/** In-memory Run key: Mac dev runs and tests (never a real start-at-login entry there). */
class MemoryRunKey : RunKey {
    val values = LinkedHashMap<String, String>()
    override fun get(name: String) = values[name]
    override fun set(name: String, command: String) { values[name] = command }
    override fun delete(name: String) { values.remove(name) }
}

/**
 * Start at login (design §4: HKCU Run entry, on by default like the Mac). The entry starts the
 * app in the tray (`--background`) without opening the window. "On by default" is applied once,
 * at the first start of an installed build; after that the user's choice in Settings stays,
 * and an entry pointing at an old install folder is repaired to the current executable.
 */
class StartAtLogin(private val key: RunKey, private val prefs: AppPrefs, private val executable: String?) {
    companion object {
        const val VALUE_NAME = "FaveShare"
        const val BACKGROUND_ARG = "--background"

        /** The command stored in the Run key: the quoted executable and the background flag. */
        fun command(executable: String) = "\"$executable\" $BACKGROUND_ARG"

        /** The executable a Run command starts (quoted or not), or null for an empty command. */
        fun executableOf(command: String): String? {
            val c = command.trim()
            if (c.isEmpty()) return null
            return if (c.startsWith("\"")) c.drop(1).substringBefore('"') else c.substringBefore(' ')
        }

        /** The app execution alias the Microsoft Store package declares (packaging/msix/AppxManifest.xml). */
        const val STORE_ALIAS = "FaveShare.exe"

        /** True when the launcher runs from a Microsoft Store (MSIX) install under `...\WindowsApps\<package>\`. */
        fun isStoreInstall(appPath: String): Boolean = appPath.replace('/', '\\').contains("\\WindowsApps\\", ignoreCase = true)

        /**
         * The command that starts this install (jpackage sets `jpackage.app-path`); null when run from
         * Gradle or tests. A Store install's folder is versioned and not startable from outside the
         * package, so it is started through its execution alias `%LOCALAPPDATA%\Microsoft\WindowsApps\FaveShare.exe`,
         * which stays the same across Store updates (used by the Run entry, Send to and Restart).
         */
        fun currentExecutable(
            appPath: String? = System.getProperty("jpackage.app-path"),
            env: Map<String, String> = System.getenv(),
        ): String? {
            val path = appPath?.takeIf { it.isNotBlank() } ?: return null
            if (!isStoreInstall(path)) return path
            val local = env["LOCALAPPDATA"]?.takeIf { it.isNotBlank() } ?: return path
            return "$local\\Microsoft\\WindowsApps\\$STORE_ALIAS"
        }
    }

    val isOn: Boolean get() = key.get(VALUE_NAME) != null

    /** First run: turn on (if this is an installed build); later runs: fix a stale path. Returns isOn. */
    fun applyDefault(): Boolean {
        val exe = executable ?: return isOn
        if (!prefs.getBool(AppPrefs.LOGIN_DEFAULT_APPLIED, false)) {
            prefs.setBool(AppPrefs.LOGIN_DEFAULT_APPLIED, true)
            key.set(VALUE_NAME, command(exe))
        } else {
            val existing = key.get(VALUE_NAME)
            if (existing != null && !executableOf(existing).equals(exe, ignoreCase = true)) key.set(VALUE_NAME, command(exe))
        }
        return isOn
    }

    /** The Settings switch. False when there is no installed executable to start (dev runs). */
    fun set(on: Boolean): Boolean {
        if (on) {
            val exe = executable ?: return false
            key.set(VALUE_NAME, command(exe))
        } else key.delete(VALUE_NAME)
        prefs.setBool(AppPrefs.LOGIN_DEFAULT_APPLIED, true)
        return true
    }
}

/**
 * Small app preferences (hotkey, notes dismissed, window size), the Kotlin side of the Mac's
 * UserDefaults. Kept in `<data dir>/windows-app.properties`, so a test's temp data dir has its own.
 */
class AppPrefs(private val file: File?) {
    private val source: File? = file
    companion object {
        const val HOTKEY = "quickPanel.hotKey"
        const val LOGIN_DEFAULT_APPLIED = "login.defaultApplied"
        const val HISTORY_NOTE_DISMISSED = "history.privacyNoteDismissed"
        const val WELCOME_DONE = "welcome.done"
        const val INSPECTOR_WIDTH = "inspector.width"
        const val LANGUAGE = "app.language"
    }

    private val props = Properties()

    init {
        source?.takeIf { it.isFile }?.let { f -> runCatching { f.inputStream().use { props.load(it) } } }
    }

    @Synchronized fun get(key: String): String? = props.getProperty(key)
    @Synchronized fun set(key: String, value: String?) {
        if (value == null) props.remove(key) else props.setProperty(key, value)
        save()
    }
    fun getBool(key: String, default: Boolean) = get(key)?.toBooleanStrictOrNull() ?: default
    fun setBool(key: String, value: Boolean) = set(key, value.toString())

    private fun save() {
        val f = file ?: return
        runCatching {
            f.parentFile?.mkdirs()
            val tmp = File(f.parentFile, ".${f.name}.tmp")
            tmp.outputStream().use { props.store(it, "FaveShare for Windows") }
            if (!tmp.renameTo(f)) { f.delete(); tmp.renameTo(f) }
        }
    }
}
