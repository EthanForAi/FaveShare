package com.localpocket.core

import com.localpocket.core.ffi.FfiLogConfig
import com.localpocket.core.ffi.FfiLogLevel
import java.io.File
import java.time.LocalDateTime
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale
import java.util.TimeZone

/**
 * The on-device activity log (docs/activity-log.md), a thin wrapper over the core's writer
 * (`lp-ffi/src/activity_log.rs`). Start it at launch, **before** the core starts.
 *
 * Never pass user content (favorite text, titles, URLs, file names, clipboard, tags, collection
 * names, search text, typed codes, passwords): only ids, kinds, counts, sizes and error texts.
 *
 * Before [start] (fake cores, previews, unit tests without the native library) every call is a
 * no-op apart from [recent], an in-memory tail of the last lines that tests read.
 */
object ActivityLog {
    /** Where lines go once started. Tests may replace it. */
    interface Backend {
        fun start(dir: String, process: String, utcOffsetMinutes: Int, header: List<String>)
        fun event(level: Level, area: String, message: String)
        fun info(): Info?
        fun export(destDir: String, fileName: String, header: List<String>): String
        fun clear()
    }

    enum class Level { DEBUG, INFO, WARN, ERROR }

    data class Info(val dir: String, val files: List<String>, val totalBytes: Long)

    /** What goes into the header lines (spec "Header"). */
    data class HeaderInfo(
        val appVersion: String,
        val build: String,
        val edition: String,
        val osName: String,
        val osVersion: String,
        val deviceModel: String,
        val deviceName: String,
        val locale: Locale = Locale.getDefault(),
        val timeZone: TimeZone = TimeZone.getDefault(),
    )

    @Volatile private var backend: Backend? = null
    @Volatile var header: List<String> = emptyList(); private set
    private val tail = ArrayDeque<String>()
    private const val TAIL_MAX = 500

    val isStarted: Boolean get() = backend != null

    fun header(h: HeaderInfo): List<String> = listOf(
        "App ${h.appVersion} (${h.build}) ${h.edition}".trim(),
        "${h.osName} ${h.osVersion}".trim(),
        "Device: ${h.deviceModel} \"${h.deviceName}\"",
        "Locale: ${h.locale.toLanguageTag()}",
        "Time zone: ${h.timeZone.id}",
    )

    /** Starts the writer in [dir] (created if missing). Returns false (and stays a no-op) on failure. */
    @Synchronized
    fun start(dir: File, header: List<String>, process: String = "app", using: Backend = RustBackend): Boolean {
        this.header = header
        val offset = TimeZone.getDefault().getOffset(System.currentTimeMillis()) / 60_000
        return try {
            using.start(dir.path, process, offset, header)
            backend = using
            true
        } catch (t: Throwable) {
            backend = null
            false
        }
    }

    /** Tests: forget the backend and the tail. */
    @Synchronized
    fun resetForTests() { backend = null; header = emptyList(); synchronized(tail) { tail.clear() } }

    fun debug(area: String, message: String) = log(Level.DEBUG, area, message)
    fun info(area: String, message: String) = log(Level.INFO, area, message)
    /** A tap or choice by the user. */
    fun ui(message: String) = log(Level.INFO, "ui", message)
    /** A screen or sheet shown. */
    fun screen(name: String) = log(Level.INFO, "screen", name)
    fun warn(area: String, message: String) = log(Level.WARN, area, message)
    fun error(area: String, message: String) = log(Level.ERROR, area, message)
    /** An error shown to the user (snackbar, toast, dialog) with its text. */
    fun shown(message: String) = log(Level.WARN, "error", message)

    fun log(level: Level, area: String, message: String) {
        synchronized(tail) {
            tail.addLast("${level.name} $area $message")
            while (tail.size > TAIL_MAX) tail.removeFirst()
        }
        val b = backend ?: return
        runCatching { b.event(level, area, message) }
    }

    /** The last lines logged in this process (`LEVEL area message`), for tests. */
    fun recent(): List<String> = synchronized(tail) { tail.toList() }

    fun info(): Info? = backend?.let { runCatching { it.info() }.getOrNull() }

    /** Merges every file into one `.txt` in [destDir]; returns its path, or null when not started. */
    fun export(destDir: File, fileName: String): File? {
        val b = backend ?: return null
        return runCatching { File(b.export(destDir.path, fileName, header)) }.getOrNull()
    }

    fun clear() { backend?.let { runCatching { it.clear() } } }

    /** `FaveShare-log-<device>-<YYYY-MM-DD-HHmm>.txt`, with characters files can't hold replaced. */
    fun exportFileName(deviceName: String, now: LocalDateTime = LocalDateTime.now(ZoneId.systemDefault())): String {
        val safe = deviceName.replace(Regex("[\\\\/:*?\"<>|\\p{Cntrl}]"), "-").trim().ifEmpty { "device" }
        return "FaveShare-log-$safe-${now.format(DateTimeFormatter.ofPattern("yyyy-MM-dd-HHmm"))}.txt"
    }

    /** "12 KB" / "1.4 MB" for the Settings row. */
    fun sizeText(bytes: Long): String = when {
        bytes < 1024 -> "$bytes bytes"
        bytes < 1024 * 1024 -> "${(bytes + 1023) / 1024} KB"
        else -> String.format(Locale.ROOT, "%.1f MB", bytes / 1048576.0)
    }

    /** Settings that changed, as "name: old → new" (switches and numbers; lists only as a count). */
    fun settingsDiff(a: Settings, b: Settings): List<String> {
        val out = ArrayList<String>()
        fun <T> d(name: String, x: T, y: T) { if (x != y) out += "$name: $x → $y" }
        d("historyEnabled", a.historyEnabled, b.historyEnabled)
        d("historyRetentionDays", a.historyRetentionDays, b.historyRetentionDays)
        d("historyCacheLimitMB", a.historyCacheLimitMB, b.historyCacheLimitMB)
        d("skipConcealed", a.skipConcealed, b.skipConcealed)
        if (a.excludedApps != b.excludedApps) out += "excludedApps: ${a.excludedApps.size} → ${b.excludedApps.size} apps"
        d("phoneAutoDownloadMB", a.phoneAutoDownloadMB, b.phoneAutoDownloadMB)
        d("checkClipboardOnOpen", a.checkClipboardOnOpen, b.checkClipboardOnOpen)
        d("syncPaused", a.syncPaused, b.syncPaused)
        d("clipboardSync", a.clipboardSync, b.clipboardSync)
        d("clipFileMinutes", a.clipFileMinutes, b.clipFileMinutes)
        d("sentToClipboard", a.sentToClipboard, b.sentToClipboard)
        d("desktopClipToClipboard", a.desktopClipToClipboard, b.desktopClipToClipboard)
        return out
    }

    /** One peer-list change: "3 peers: <instance> <kind> <code> g s i j; …" (no content). */
    fun peerSummary(peers: List<PeerEndpoint>): String =
        "${peers.size} peer${if (peers.size == 1) "" else "s"}" + if (peers.isEmpty()) "" else ": " + peers.joinToString("; ") { p ->
            listOf(p.instanceName ?: "?", p.kind.wireName, p.shortCode ?: "-",
                if (p.groupTag != null) "g" else "-", if (p.sharedTag != null) "s" else "-",
                "i=${if (p.acceptsInvites) 1 else 0}", "j=${if (p.acceptsJoinRequests) 1 else 0}").joinToString(" ")
        }

    /** A clip as kind and size only (never its text, URL or file name). */
    fun clipDescription(c: NewClip): String = when (val x = c.content) {
        is NewClip.Content.Text -> "text ${x.text.length} chars"
        is NewClip.Content.Link -> "link ${x.text.length} chars"
        is NewClip.Content.Code -> "code ${x.text.length} chars"
        is NewClip.Content.ImageData -> "image ${x.mime} ${x.bytes.size} bytes"
        is NewClip.Content.File -> "file ${if (x.nameOnly) "name only" else "${File(x.path).length()} bytes"}"
    }

    /** A button label safe for the log: labels holding a quoted name (“…”) are left out. */
    fun safeLabel(label: String): String = if (label.any { it == '“' || it == '"' || it == '«' || it == '「' || it == '„' }) "(named button)" else label

    /** The core's writer over UniFFI. */
    object RustBackend : Backend {
        override fun start(dir: String, process: String, utcOffsetMinutes: Int, header: List<String>) =
            com.localpocket.core.ffi.logStart(FfiLogConfig(dir, process, utcOffsetMinutes, header))
        override fun event(level: Level, area: String, message: String) =
            com.localpocket.core.ffi.logEvent(when (level) {
                Level.DEBUG -> FfiLogLevel.DEBUG; Level.INFO -> FfiLogLevel.INFO
                Level.WARN -> FfiLogLevel.WARN; Level.ERROR -> FfiLogLevel.ERROR
            }, area, message)
        override fun info(): Info? = com.localpocket.core.ffi.logInfo()?.let { Info(it.dir, it.files, it.totalBytes.toLong()) }
        override fun export(destDir: String, fileName: String, header: List<String>): String =
            com.localpocket.core.ffi.logExport(destDir, fileName, header)
        override fun clear() = com.localpocket.core.ffi.logClear()
    }
}
