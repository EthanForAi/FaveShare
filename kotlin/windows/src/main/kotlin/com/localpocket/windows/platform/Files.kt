package com.localpocket.windows.platform

import java.awt.Desktop
import java.awt.FileDialog
import java.awt.Frame
import java.io.File
import java.net.URI
import java.nio.file.Files
import java.nio.file.StandardCopyOption

/** Shell actions the screens use; a recording fake in tests (nothing opens on the test Mac). */
interface DesktopActions {
    fun open(path: String): Boolean
    /** Shows the file selected in File Explorer (Finder on the Mac dev build). */
    fun reveal(path: String): Boolean
    fun browse(url: String): Boolean
    /** The Open dialog; empty when cancelled. */
    fun pickFiles(title: String): List<File>
    /** The Save As dialog with [suggestedName]; null when cancelled. */
    fun saveAs(title: String, suggestedName: String): File?
}

class SystemDesktopActions : DesktopActions {
    override fun open(path: String): Boolean = runCatching { Desktop.getDesktop().open(File(path)); true }.getOrDefault(false)

    override fun reveal(path: String): Boolean = runCatching {
        val cmd = when {
            Os.isWindows -> listOf("explorer.exe", "/select,", File(path).absolutePath)
            Os.isMac -> listOf("open", "-R", path)
            else -> listOf("xdg-open", File(path).parent ?: path)
        }
        ProcessBuilder(cmd).start(); true
    }.getOrDefault(false)

    override fun browse(url: String): Boolean = runCatching { Desktop.getDesktop().browse(URI(url)); true }.getOrDefault(false)

    override fun pickFiles(title: String): List<File> {
        val d = FileDialog(null as Frame?, title, FileDialog.LOAD)
        d.isMultipleMode = true
        d.isVisible = true
        return d.files?.toList().orEmpty()
    }

    override fun saveAs(title: String, suggestedName: String): File? {
        val d = FileDialog(null as Frame?, title, FileDialog.SAVE)
        d.file = suggestedName
        d.isVisible = true
        val name = d.file ?: return null
        return File(d.directory ?: "", name)
    }
}

class RecordingDesktopActions : DesktopActions {
    val calls = ArrayList<String>()
    var picks: List<File> = emptyList()
    var saveTarget: File? = null
    override fun open(path: String): Boolean { calls.add("open $path"); return true }
    override fun reveal(path: String): Boolean { calls.add("reveal $path"); return true }
    override fun browse(url: String): Boolean { calls.add("browse $url"); return true }
    override fun pickFiles(title: String): List<File> { calls.add("pick"); return picks }
    override fun saveAs(title: String, suggestedName: String): File? { calls.add("saveAs $suggestedName"); return saveTarget }
}

/** Saving a favorite's file somewhere else ("Save as…"): copy, keep the original, never overwrite half a file. */
object FileExport {
    /** The name a file from another device gets on this PC (core rules: Windows-invalid characters, reserved names, length). */
    fun safeName(name: String, fallback: String = "File"): String =
        runCatching { com.localpocket.core.ffi.exportFileName(name, fallback) }.getOrElse { fallbackSafeName(name, fallback) }

    /** Same rules in Kotlin, used when the native library is not loaded (pure tests). */
    fun fallbackSafeName(name: String, fallback: String): String {
        var s = java.text.Normalizer.normalize(name, java.text.Normalizer.Form.NFC)
            .map { if (it in "<>:\"/\\|?*" || it.code < 32) '-' else it }.joinToString("")
            .trimEnd('.', ' ')
        if (s.isBlank()) s = fallback
        val base = s.substringBefore('.').uppercase()
        val reserved = setOf("CON", "PRN", "AUX", "NUL") + (1..9).flatMap { listOf("COM$it", "LPT$it") }
        if (base in reserved) s = "_$s"
        return s
    }

    /** Copies [source] to [target] through a temp file in the target folder. */
    fun copy(source: File, target: File) {
        val tmp = File(target.parentFile, ".${target.name}.faveshare-tmp")
        Files.copy(source.toPath(), tmp.toPath(), StandardCopyOption.REPLACE_EXISTING)
        Files.move(tmp.toPath(), target.toPath(), StandardCopyOption.REPLACE_EXISTING)
    }

    /** A text favorite saved as a file: `<title>.txt` (links as `.url` internet shortcuts). */
    fun textFileName(title: String, isLink: Boolean): String = safeName(title.take(80), "Note") + if (isLink) ".url" else ".txt"

    fun textFileContent(body: String, isLink: Boolean): ByteArray =
        if (isLink) "[InternetShortcut]\r\nURL=$body\r\n".toByteArray(Charsets.UTF_8) else body.toByteArray(Charsets.UTF_8)
}

/**
 * "Send to → FaveShare" (design §4): a shortcut to the installed app in the user's SendTo folder,
 * so files can be sent from File Explorer; the second launch hands them to the running app. Made
 * once with PowerShell's WScript.Shell (no extra native code). Windows installs only.
 */
object SendToShortcut {
    fun folder(env: Map<String, String> = System.getenv()): File? =
        env["APPDATA"]?.let { File(it, "Microsoft\\Windows\\SendTo") }

    /** The PowerShell command that writes the shortcut (single quotes escaped). */
    fun script(lnk: File, exe: String): String {
        fun q(s: String) = "'" + s.replace("'", "''") + "'"
        return "\$s=(New-Object -ComObject WScript.Shell).CreateShortcut(${q(lnk.path)});" +
            "\$s.TargetPath=${q(exe)};\$s.IconLocation=${q("$exe,0")};\$s.Description='FaveShare';\$s.Save()"
    }

    /** Creates the shortcut if missing. Returns true when it exists afterwards. */
    fun ensure(exe: String?): Boolean {
        if (!Os.isWindows || exe == null) return false
        val dir = folder() ?: return false
        val lnk = File(dir, "FaveShare.lnk")
        if (lnk.isFile) return true
        return runCatching {
            ProcessBuilder("powershell.exe", "-NoProfile", "-NonInteractive", "-Command", script(lnk, exe))
                .redirectErrorStream(true).start().waitFor()
            lnk.isFile
        }.getOrDefault(false)
    }
}
