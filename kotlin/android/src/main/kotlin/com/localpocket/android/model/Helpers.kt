package com.localpocket.android.model

import com.localpocket.android.l10n.t
import com.localpocket.android.l10n.tf
import com.localpocket.core.CoreText
import com.localpocket.core.DeviceInfo
import com.localpocket.core.FavoriteKind
import com.localpocket.core.MemberStatusCode
import java.net.URI
import java.text.DateFormat
import java.util.Calendar
import java.util.Date

/** Classifies pasted or shared text (port of TextClassifier). */
object TextClassifier {
    private val bareDomain = Regex("^([A-Za-z0-9-]+\\.)+[A-Za-z]{2,}(/\\S*)?$")

    /** http(s) URL with a host, or a bare domain (normalised to https). */
    fun link(raw: String): String? {
        val s = raw.trim()
        if (s.isEmpty() || s.contains(' ') || s.contains('\n')) return null
        val u = runCatching { URI(s) }.getOrNull()
        if (u != null && u.scheme?.lowercase() in setOf("http", "https") && !u.host.isNullOrEmpty()) return s
        if (bareDomain.matches(s)) {
            val v = runCatching { URI("https://$s") }.getOrNull()
            if (v?.host?.contains('.') == true) return "https://$s"
        }
        return null
    }

    /** What a share-in text becomes: a link (body = the URL) or text/code (body = the text as shared). */
    data class Shared(val body: String, val title: String?, val kind: FavoriteKind)

    private val webUrl = Regex("""https?://[^\s<>"]+""", RegexOption.IGNORE_CASE)

    /**
     * Share-in text (EXTRA_TEXT) and its EXTRA_SUBJECT → what to save. The iPhone share extension
     * keeps the link when an app shares a URL with its text (it drops the text and titles the link
     * with the share's own text). Android apps put both in one string ("Title https://…"), so:
     * - a bare link → Link, titled with the subject;
     * - code (a shell line with a clone URL) → Code, as before;
     * - exactly one http(s) URL and the rest on one line → Link, titled with the subject, else the rest;
     * - several URLs, a rest over several lines (a message), or no URL → Text, titled with the subject.
     * Null for blank text.
     */
    fun shared(text: String, subject: String?): Shared? {
        val s = text.trim()
        if (s.isEmpty()) return null
        val title = subject?.trim()?.takeIf { it.isNotEmpty() }
        link(s)?.let { return Shared(it, title, FavoriteKind.LINK) }
        if (looksLikeCode(text)) return Shared(text, title, FavoriteKind.CODE)
        val urls = webUrl.findAll(s).map { trimUrl(it.value) to it.range.first }.filter { link(it.first) != null }.toList()
        if (urls.size == 1) {
            val (url, start) = urls[0]
            val rest = (s.substring(0, start) + " " + s.substring(start + url.length)).trim()
            if (!rest.contains('\n')) {
                val line = rest.replace(Regex("""\(\s*\)|\[\s*\]"""), " ").replace(Regex("\\s+"), " ").trim(' ', '.', ',', ';', ':', '-', '–', '—', '|', '·', '•')
                return Shared(url, title ?: line.ifEmpty { null }, FavoriteKind.LINK)
            }
        }
        return Shared(text, title, FavoriteKind.TEXT)
    }

    /** Drops sentence punctuation after a URL ("see https://x.com/a." → "https://x.com/a"), and an unmatched closing bracket. */
    private fun trimUrl(u: String): String {
        var s = u
        while (s.isNotEmpty()) {
            val last = s.last()
            val pair = mapOf(')' to '(', ']' to '[', '}' to '{')[last]
            s = when {
                last in ".,;:!?'" -> s.dropLast(1)
                pair != null && s.count { it == last } > s.count { it == pair } -> s.dropLast(1)
                else -> return s
            }
        }
        return s
    }

    fun looksLikeCode(s: String): Boolean {
        val markers = listOf("&&", "$ ", "npm ", "git ", "func ", "=>", "();", "{ ", "</")
        return s.length < 400 && markers.any { s.contains(it) }
    }
}

/** Formatting shared by screens (port of Fmt). */
object Fmt {
    fun bytes(n: Long?): String = n?.let { CoreText.bytes(it) } ?: ""

    fun relative(atMs: Long, nowMs: Long = System.currentTimeMillis()): String {
        val d = nowMs - atMs
        if (kotlin.math.abs(d) < 60_000) return t("Just now")
        return android.text.format.DateUtils.getRelativeTimeSpanString(atMs, nowMs, android.text.format.DateUtils.MINUTE_IN_MILLIS,
            android.text.format.DateUtils.FORMAT_ABBREV_RELATIVE).toString()
    }

    fun day(atMs: Long, nowMs: Long = System.currentTimeMillis()): String {
        val a = Calendar.getInstance().apply { timeInMillis = atMs }
        val b = Calendar.getInstance().apply { timeInMillis = nowMs }
        return if (a.get(Calendar.YEAR) == b.get(Calendar.YEAR) && a.get(Calendar.DAY_OF_YEAR) == b.get(Calendar.DAY_OF_YEAR))
            t("Today") + " " + DateFormat.getTimeInstance(DateFormat.SHORT).format(Date(atMs))
        else DateFormat.getDateInstance(DateFormat.MEDIUM).format(Date(atMs))
    }

    fun time(atMs: Long): String = DateFormat.getTimeInstance(DateFormat.SHORT).format(Date(atMs))

    /** Devices member line from the status code; the core's text only when no code is known. */
    fun memberLine(m: DeviceInfo): String = when (m.statusCode) {
        null, MemberStatusCode.THIS_DEVICE -> m.status
        else -> CoreText.member(m.statusCode!!, m.online, m.pendingChanges)
    }

    fun list(names: List<String>): String = when (names.size) {
        0 -> ""
        1 -> names[0]
        else -> names.dropLast(1).joinToString(", ") + " & " + names.last()
    }
}

/** This phone's name (design §4): the user's device name, else the model. Never the team name. */
object DeviceNames {
    /** [settingsName]: Settings.Global.DEVICE_NAME; [model]: Build.MODEL. */
    fun initial(settingsName: String?, model: String): String =
        settingsName?.trim()?.takeIf { it.isNotEmpty() } ?: model.trim().ifEmpty { "Android" }

    /**
     * The name to give this phone when its current one is truly generic (blank or "Android"):
     * the model. Null when the name is already the model or one the user chose. The team name is
     * never part of it: each device's name is its own, and a team name typed on another device
     * must not rename this phone.
     */
    fun replacementForGeneric(current: String, model: String): String? {
        val m = model.trim()
        val n = current.trim().lowercase()
        if (m.isEmpty() || !(n.isEmpty() || n == "android")) return null
        return m.takeIf { it != current }
    }

    fun isGeneric(name: String, model: String): Boolean {
        val n = name.trim().lowercase()
        return n.isEmpty() || n == "android" || n == model.trim().lowercase()
    }
}
