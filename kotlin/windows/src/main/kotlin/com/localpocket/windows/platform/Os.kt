package com.localpocket.windows.platform

import java.io.File
import java.net.InetAddress

/** Where the app runs. Windows services are used only on Windows; everything else gets the dev implementations. */
object Os {
    val isWindows: Boolean = System.getProperty("os.name").lowercase().startsWith("windows")
    val isMac: Boolean = System.getProperty("os.name").lowercase().startsWith("mac")

    /** True in unit/UI tests and snapshot runs: never register a hotkey or a Run entry, never touch real data. */
    val isTest: Boolean get() = System.getProperty("lp.test") == "true"

    /**
     * Where the core keeps its data: `-Dlp.dataDir=...` (tests, a second instance), else
     * `%LOCALAPPDATA%\LocalPocket` on Windows, else a scratch folder under the temp dir — never the
     * Mac app's real ~/Library/Application Support/LocalPocket.
     */
    fun dataDir(env: Map<String, String> = System.getenv(), props: (String) -> String? = System::getProperty, windows: Boolean = isWindows): File {
        props("lp.dataDir")?.takeIf { it.isNotBlank() }?.let { return File(it) }
        val local = env["LOCALAPPDATA"]
        return if (windows && local != null) File(local, "LocalPocket")
        else File(props("java.io.tmpdir") ?: "/tmp", "LocalPocket-desktop-dev")
    }

    /** The device name: the computer name on Windows (COMPUTERNAME), else the host name. */
    fun computerName(env: Map<String, String> = System.getenv()): String =
        env["COMPUTERNAME"]?.takeIf { it.isNotBlank() }
            ?: runCatching { InetAddress.getLocalHost().hostName.substringBefore('.') }.getOrNull()?.takeIf { it.isNotBlank() }
            ?: "Windows PC"

    /** Shown to nearby devices that are not in a group yet ("Windows PC" like the TXT default). */
    fun modelName(): String = System.getenv("LP_MODEL_NAME") ?: "Windows PC"
}
