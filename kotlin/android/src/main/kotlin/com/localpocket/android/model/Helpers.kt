package com.localpocket.android.model

import com.localpocket.android.l10n.t
import com.localpocket.android.l10n.tf
import com.localpocket.core.CoreText
import com.localpocket.core.DeviceInfo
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

    fun looksLikeCode(s: String): Boolean {
        val markers = listOf("&&", "$ ", "npm ", "git ", "func ", "=>", "();", "{ ", "</")
        return s.length < 400 && markers.any { s.contains(it) }
    }
}

/** Group password strength (at least 10 characters; same scoring as the Apple apps). */
enum class PasswordStrength(val fraction: Float, val labelKey: String) {
    TOO_SHORT(0.12f, "Use at least 10 characters"), WEAK(0.38f, "Weak"), FAIR(0.7f, "Good"), STRONG(1f, "Strong");

    companion object {
        fun evaluate(pw: String): PasswordStrength {
            val chars = pw.codePoints().toArray()
            if (chars.size < 10) return TOO_SHORT
            var classes = 0
            if (chars.any { Character.isLowerCase(it) }) classes++
            if (chars.any { Character.isUpperCase(it) }) classes++
            if (chars.any { Character.isDigit(it) }) classes++
            if (chars.any { !Character.isLetterOrDigit(it) }) classes++
            val unique = chars.toSet().size
            if (unique < 5) return WEAK
            val score = chars.size + classes * 3 + minOf(unique, 12)
            return if (score >= 32) STRONG else if (score >= 24) FAIR else WEAK
        }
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

/** This phone's name (design §4): the user's device name, else "<person>'s <model>", else the model. */
object DeviceNames {
    /** [settingsName]: Settings.Global.DEVICE_NAME; [model]: Build.MODEL. */
    fun initial(settingsName: String?, model: String): String =
        settingsName?.trim()?.takeIf { it.isNotEmpty() } ?: model.trim().ifEmpty { "Android" }

    /** Name after the person is known, when the current one is only the model (as the iPhone does). */
    fun withPerson(current: String, model: String, person: String?): String? {
        val p = person?.trim().orEmpty()
        if (p.isEmpty() || !isGeneric(current, model)) return null
        val n = tf("%@'s %@", p, model)
        return n.takeIf { it != current }
    }

    fun isGeneric(name: String, model: String): Boolean {
        val n = name.trim().lowercase()
        return n.isEmpty() || n == "android" || n == model.trim().lowercase()
    }
}
