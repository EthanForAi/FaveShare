package com.localpocket.core

import kotlin.concurrent.Volatile

/**
 * Wording of the lines the core adapters produce (delivery lines, member status, "stored as",
 * errors). Mirrors apple/.../LocalPocketKit/CoreText.swift: the keys are the English source
 * strings of the Apple String Catalogs, so the apps translate them with the same catalog.
 *
 * Plain English by default (tests). An app installs [translator] at start, e.g. a lookup into
 * the exported Compose string resources (`:shared` `Strings.byEnglish`).
 */
object CoreText {
    /** English source string → translated format string (Apple placeholders: %@, %lld, %d). */
    @Volatile
    var translator: (String) -> String = { it }

    /** Formats bytes like the apps do ("1.2 MB"; decimal units as Apple's ByteCountFormatter .file). */
    @Volatile
    var byteFormatter: (Long) -> String = ::defaultBytes

    fun l(key: String): String = translator(key)

    fun f(key: String, vararg args: Any): String = format(l(key), *args)

    fun bytes(n: Long): String = byteFormatter(n)

    /** Apple-style format: `%@`, `%lld`, `%ld`, `%d`, `%u`, positional `%1$@`, and `%%`. */
    fun format(fmt: String, vararg args: Any): String {
        val out = StringBuilder()
        var i = 0
        var next = 0
        while (i < fmt.length) {
            val c = fmt[i]
            if (c != '%' || i + 1 >= fmt.length) { out.append(c); i++; continue }
            if (fmt[i + 1] == '%') { out.append('%'); i += 2; continue }
            var j = i + 1
            var pos: Int? = null
            val digits = StringBuilder()
            while (j < fmt.length && fmt[j].isDigit()) { digits.append(fmt[j]); j++ }
            if (digits.isNotEmpty() && j < fmt.length && fmt[j] == '$') { pos = digits.toString().toInt() - 1; j++ } else j = i + 1
            while (j < fmt.length && fmt[j] in "lhqz") j++
            if (j < fmt.length && fmt[j] in "@dius") {
                val idx = pos ?: next++
                out.append(args.getOrNull(idx)?.toString() ?: "")
                i = j + 1
            } else { out.append(c); i++ }
        }
        return out.toString()
    }

    /**
     * Decimal separator of the user's region ("1.5 MB" / "1,5 MB"), as Apple's ByteCountFormatter
     * uses it. An app installs it at start from the format locale (DecimalFormatSymbols).
     */
    @Volatile
    var decimalSeparator: Char = '.'

    /**
     * Apple's `ByteCountFormatter` with `.file` (decimal) units, matched value for value on macOS:
     * "Zero KB"; "1 byte" / "N bytes" below 1,000; KB with no decimals, MB with one, GB…EB with two;
     * rounded half up; trailing zeros dropped; a value that rounds to 1,000 moves up a unit
     * (999,500 → "1 MB"); "-" before negatives. Integer arithmetic, so no floating-point drift.
     */
    fun defaultBytes(n: Long): String {
        if (n == 0L) return "Zero KB"
        if (n < 0) return "-" + unsignedBytes(0uL - n.toULong())
        return unsignedBytes(n.toULong())
    }

    private val byteUnits = listOf("KB", "MB", "GB", "TB", "PB", "EB")
    private val byteDecimals = intArrayOf(0, 1, 2, 2, 2, 2)

    private fun pow10(e: Int): ULong { var r = 1uL; repeat(e) { r *= 10uL }; return r }

    private fun unsignedBytes(n: ULong): String {
        if (n < 1000uL) return if (n == 1uL) "1 byte" else "$n bytes"
        var u = 0 // index into byteUnits: the largest unit with n >= 1000^(u+1)
        while (u < byteUnits.size - 1 && n >= pow10(3 * (u + 2))) u++
        while (true) {
            val d = byteDecimals[u]
            val step = pow10(3 * (u + 1) - d)
            val q = n / step + (if (n % step >= (step + 1uL) / 2uL) 1uL else 0uL) // half up, no overflow
            val scale = pow10(d)
            if (q >= 1000uL * scale && u < byteUnits.size - 1) { u++; continue }
            val whole = q / scale
            val frac = if (d == 0) "" else (q % scale).toString().padStart(d, '0').trimEnd('0')
            return if (frac.isEmpty()) "$whole ${byteUnits[u]}" else "$whole$decimalSeparator$frac ${byteUnits[u]}"
        }
    }

    // Where it lives
    fun delivery(code: DeliveryCode, percent: Int? = null): String = when (code) {
        DeliveryCode.SAVED_HERE -> l("Saved here")
        DeliveryCode.UP_TO_DATE -> l("Up to date")
        DeliveryCode.SENDING -> l("Sending…")
        DeliveryCode.WAITING_FOR_WIFI -> l("Waiting for Wi-Fi")
        DeliveryCode.OFFLINE -> l("Offline · catches up when it is back")
        DeliveryCode.DOWNLOADS_WHEN_OPENED -> l("Downloads when opened")
        DeliveryCode.DOWNLOADING -> if (percent != null) f("Downloading… %lld%%", percent) else l("Downloading…")
        DeliveryCode.DIFFERENT_VERSION -> l("Has a different version")
        DeliveryCode.NOT_PAIRED -> l("Not paired")
        DeliveryCode.PAUSED -> l("Sync paused")
        DeliveryCode.UPDATE_REQUIRED -> l("Needs a FaveShare update")
        DeliveryCode.OTHER -> ""
    }

    // Devices
    fun member(code: MemberStatusCode, online: Boolean, pendingChanges: Int = 0): String = when (code) {
        MemberStatusCode.THIS_DEVICE -> thisDevice
        MemberStatusCode.UP_TO_DATE -> if (online) l("Nearby · up to date") else l("Up to date")
        MemberStatusCode.SENDING -> if (pendingChanges > 0) f("Nearby · sending %lld changes", pendingChanges) else l("Nearby · sending…")
        MemberStatusCode.WAITING_FOR_NETWORK -> l("Off Wi-Fi · catches up when it is back")
        MemberStatusCode.PAUSED -> l("Sync paused")
        MemberStatusCode.OFFLINE -> l("Not nearby · catches up when it is back")
        MemberStatusCode.UPDATE_REQUIRED -> l("Needs a FaveShare update")
        MemberStatusCode.RECEIVING -> l("Receiving…")
        MemberStatusCode.CONNECTED -> if (online) l("Nearby") else l("Not nearby")
    }

    val thisDevice: String get() = l("This device")

    // Library
    val unsorted: String get() = l("Unsorted")

    fun kindWord(kind: FavoriteKind): String = when (kind) {
        FavoriteKind.TEXT -> l("Text")
        FavoriteKind.LINK -> l("Link")
        FavoriteKind.IMAGE -> l("Image")
        FavoriteKind.VIDEO -> l("Video")
        FavoriteKind.FILE -> l("File")
        FavoriteKind.CODE -> l("Code")
    }

    // History "stored as"
    fun storedTextCharacters(n: Int): String = f("Text · %lld characters", n)
    fun storedTextBytes(n: Long): String = f("Text · %lld bytes", n)
    val storedReference: String get() = l("Reference only · 0 bytes copied")
    val storedReferenceMissing: String get() = l("Reference — source missing")
    val storedNameOnly: String get() = l("File name only · drag it in to save")
    fun storedCachedCopy(size: String): String = f("Temporary copy · %@ · cleared after 7 days", size)
    val storedExpired: String get() = l("Temporary copy expired")
}
