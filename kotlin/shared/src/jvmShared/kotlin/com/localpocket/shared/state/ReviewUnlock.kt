package com.localpocket.shared.state

import java.security.MessageDigest
import java.time.LocalDate
import java.time.ZoneOffset

/**
 * Store reviewer access (Google Play): a code built into the release unlocks the paid features
 * until the end of [untilDate] (UTC). Off when either build value is missing. Once accepted it
 * is remembered through [store], but [activeUntilMs] re-checks the date every time, so after
 * the date the app falls back to the store's gating. 5 wrong tries lock the field for 1 minute.
 */
class ReviewUnlock(
    code: String?,
    untilIso: String?,
    private val store: Store,
    private val now: () -> Long = System::currentTimeMillis,
) {
    /** Where the accepted flag lives (SharedPreferences on Android). */
    interface Store {
        var accepted: Boolean
    }

    class MemoryStore(override var accepted: Boolean = false) : Store

    sealed interface Result {
        data class Unlocked(val untilMs: Long) : Result
        data object Wrong : Result
        data class LockedOut(val secondsLeft: Int) : Result
        /** Off (no build values) or past the date. */
        data object Unavailable : Result
    }

    private val code: String? = code?.let(::normalize)?.takeIf { it.isNotEmpty() }
    /** The last millisecond of the review day (UTC), or null when off. */
    val untilMs: Long? = untilIso?.trim()?.takeIf { it.isNotEmpty() }?.let {
        runCatching { LocalDate.parse(it).plusDays(1).atStartOfDay(ZoneOffset.UTC).toInstant().toEpochMilli() - 1 }.getOrNull()
    }

    /** Built with both values (the "Have a review code?" button shows only then, and before the date). */
    val enabled: Boolean get() = code != null && untilMs != null && now() <= untilMs

    /** The end of review access when a code was accepted and the date hasn't passed; else null. */
    fun activeUntilMs(): Long? = if (enabled && store.accepted) untilMs else null

    private var wrongCount = 0
    private var lockedUntil = 0L

    fun submit(input: String): Result {
        if (!enabled) return Result.Unavailable
        val t = now()
        if (t < lockedUntil) return Result.LockedOut(((lockedUntil - t + 999) / 1000).toInt())
        val ok = MessageDigest.isEqual(normalize(input).toByteArray(), code!!.toByteArray())
        if (ok) {
            wrongCount = 0; store.accepted = true
            return Result.Unlocked(untilMs!!)
        }
        wrongCount++
        if (wrongCount >= MAX_TRIES) { wrongCount = 0; lockedUntil = t + LOCKOUT_MS }
        return Result.Wrong
    }

    companion object {
        const val MAX_TRIES = 5
        const val LOCKOUT_MS = 60_000L
        private fun normalize(s: String) = s.filterNot { it.isWhitespace() }.uppercase()
    }
}
