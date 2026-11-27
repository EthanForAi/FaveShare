package com.localpocket.windows.model

import com.localpocket.core.CoreText
import com.localpocket.core.DeliveryCode
import com.localpocket.core.DeviceDelivery
import com.localpocket.core.DeviceInfo
import com.localpocket.core.FavoriteDetail
import com.localpocket.core.FavoriteKind
import com.localpocket.core.FavoriteSummary
import com.localpocket.core.KindFilter
import com.localpocket.core.MemberStatusCode
import com.localpocket.core.TransferPauseReason
import com.localpocket.windows.f
import com.localpocket.windows.t
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle
import java.util.Locale

/** Formatting shared by the screens (the Mac's Fmt). */
object Fmt {
    var zone: ZoneId = ZoneId.systemDefault()
    var locale: Locale = Locale.getDefault()

    fun short(s: String, n: Int = 34): String = if (s.length > n) s.take(n) + "…" else s

    fun bytes(n: Long): String = CoreText.bytes(n)

    /** "Just now", "5 min ago", "3 hr ago", "2 d ago" (the Mac's short relative style). */
    fun relative(atMs: Long, nowMs: Long = System.currentTimeMillis()): String {
        val secs = (nowMs - atMs) / 1000
        if (secs < 45) return t("Just now")
        val mins = maxOf(1, (secs + 30) / 60)
        return when {
            mins < 60 -> f("%lld min ago", mins)
            mins < 60 * 24 -> f("%lld hr ago", mins / 60)
            else -> f("%lld d ago", mins / (60 * 24))
        }
    }

    fun dayTime(ms: Long): String {
        val d = Instant.ofEpochMilli(ms).atZone(zone)
        val today = LocalDate.now(zone)
        val time = d.format(DateTimeFormatter.ofLocalizedTime(FormatStyle.SHORT).withLocale(locale))
        return when (d.toLocalDate()) {
            today, today.minusDays(1) -> day(ms).replaceFirstChar { it.titlecase(locale) } + " " + time
            else -> d.format(DateTimeFormatter.ofLocalizedDate(FormatStyle.MEDIUM).withLocale(locale)) + " " + time
        }
    }

    fun day(ms: Long): String {
        val d = Instant.ofEpochMilli(ms).atZone(zone).toLocalDate()
        val today = LocalDate.now(zone)
        if (d == today) return t("today")
        if (d == today.minusDays(1)) return t("yesterday")
        return d.format(DateTimeFormatter.ofPattern("MMM d", locale))
    }

    fun time(ms: Long): String = Instant.ofEpochMilli(ms).atZone(zone).format(DateTimeFormatter.ofLocalizedTime(FormatStyle.SHORT).withLocale(locale))

    fun rowDate(ms: Long, nowMs: Long = System.currentTimeMillis()): String {
        val d = Instant.ofEpochMilli(ms).atZone(zone)
        val now = Instant.ofEpochMilli(nowMs).atZone(zone)
        if (d.toLocalDate() == now.toLocalDate()) return time(ms)
        if (d.year == now.year) return d.format(DateTimeFormatter.ofPattern("MMM d", locale))
        return d.format(DateTimeFormatter.ofPattern("MMM d, yyyy", locale))
    }

    /** The row's second line: for text, what follows the title (not the title again). */
    fun rowDetail(item: FavoriteSummary): String {
        if (!item.kind.isTextual) return item.subtitle
        fun flat(s: String) = s.split(Regex("\\s+")).filter { it.isNotEmpty() }.joinToString(" ")
        var title = flat(item.title)
        while (true) {
            val cut = listOf("…", "...").firstOrNull { title.endsWith(it) } ?: break
            title = title.dropLast(cut.length)
        }
        title = title.trim()
        val body = flat(item.subtitle)
        if (title.isEmpty() || body.isEmpty()) return if (body.isEmpty()) kindName(item.kind) else item.subtitle
        if (body == title || title.startsWith(body)) return kindName(item.kind)
        if (!body.startsWith(title)) return item.subtitle
        val rest = body.drop(title.length).dropWhile { it.isWhitespace() || isPunctuation(it) }
        return if (rest.isEmpty()) kindName(item.kind) else "…$rest"
    }

    /** Unicode punctuation (Swift's Character.isPunctuation): "·", "…", "—", "、" … */
    private fun isPunctuation(ch: Char): Boolean = when (Character.getType(ch).toByte()) {
        Character.CONNECTOR_PUNCTUATION, Character.DASH_PUNCTUATION, Character.START_PUNCTUATION, Character.END_PUNCTUATION,
        Character.INITIAL_QUOTE_PUNCTUATION, Character.FINAL_QUOTE_PUNCTUATION, Character.OTHER_PUNCTUATION -> true
        else -> false
    }

    fun fileStamp(ms: Long): String = Instant.ofEpochMilli(ms).atZone(zone).format(DateTimeFormatter.ofPattern("yyyy-MM-dd HH.mm.ss"))

    fun deliveryLine(d: DeviceDelivery): String = when (d.code) {
        DeliveryCode.DOWNLOADING -> d.status.filter { it.isDigit() }.toIntOrNull()?.let { f("Downloading… %lld%%", it) } ?: t("Downloading…")
        DeliveryCode.OTHER -> d.status
        else -> CoreText.delivery(d.code)
    }

    fun memberLine(m: DeviceInfo): String = when (val c = m.statusCode) {
        null, MemberStatusCode.THIS_DEVICE -> m.status
        MemberStatusCode.CONNECTED -> t("Nearby")
        else -> CoreText.member(c, m.online, m.pendingChanges)
    }

    fun pauseReason(r: TransferPauseReason): String = when (r) {
        is TransferPauseReason.NoSpace -> f("Not enough space on this Mac. Free up %@ and it continues.", bytes(r.neededBytes))
        TransferPauseReason.NetworkNotAllowed -> t("Sync is paused or this Mac is off the network. It continues by itself.")
        TransferPauseReason.Disconnected -> t("The other device went away. It continues when it is back.")
    }

    fun size(d: FavoriteDetail): String = d.summary.byteSize?.let { bytes(it) } ?: f("%lld characters", (d.body ?: "").length)

    fun kindName(k: FavoriteKind): String = CoreText.kindWord(k)

    fun filterTitle(f: KindFilter): String = when (f) {
        KindFilter.ALL -> t("All")
        KindFilter.TEXT -> t("Text")
        KindFilter.LINKS -> t("Links")
        KindFilter.IMAGES -> t("Images")
        KindFilter.FILES -> t("Files")
    }
}
