package com.localpocket.shared

import com.localpocket.shared.state.ReviewUnlock
import com.localpocket.shared.state.ReviewUnlock.Result
import com.localpocket.shared.state.SubscriptionState
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.emptyFlow
import kotlinx.coroutines.test.runTest
import java.time.Instant
import kotlin.test.*

class ReviewUnlockTest {
    private var clock = Instant.parse("2027-01-15T12:00:00Z").toEpochMilli()
    private val endMs = Instant.parse("2027-01-31T23:59:59.999Z").toEpochMilli()
    private fun unlock(code: String? = "AB3CD4EF5G", until: String? = "2027-01-31", store: ReviewUnlock.Store = ReviewUnlock.MemoryStore()) =
        ReviewUnlock(code, until, store) { clock }

    @Test fun validCodeUnlocksUntilEndOfDayUtc() {
        // Expected: Unlocked with the last millisecond of 2027-01-31 UTC; remembered in the store.
        val store = ReviewUnlock.MemoryStore(); val r = unlock(store = store)
        assertTrue(r.enabled); assertNull(r.activeUntilMs())
        assertEquals(Result.Unlocked(endMs), r.submit("AB3CD4EF5G"))
        assertTrue(store.accepted); assertEquals(endMs, r.activeUntilMs())
    }

    @Test fun wrongCodeIsRejected() {
        val store = ReviewUnlock.MemoryStore(); val r = unlock(store = store)
        assertEquals(Result.Wrong, r.submit("AB3CD4EF5H")); assertEquals(Result.Wrong, r.submit(""))
        assertFalse(store.accepted); assertNull(r.activeUntilMs())
    }

    @Test fun caseAndSpacesIgnored() {
        assertIs<Result.Unlocked>(unlock().submit("  ab3cd 4ef5g \n"))
    }

    @Test fun expiredByDate() {
        // Expected: the day itself still works; from 2027-02-01 00:00 UTC it's unavailable.
        clock = endMs; assertIs<Result.Unlocked>(unlock().submit("AB3CD4EF5G"))
        clock = endMs + 1; val r = unlock(); assertFalse(r.enabled); assertEquals(Result.Unavailable, r.submit("AB3CD4EF5G"))
    }

    @Test fun missingConfigIsOff() {
        for (r in listOf(unlock(code = null), unlock(until = null), unlock(code = " "), unlock(until = "soon"))) {
            assertFalse(r.enabled); assertEquals(Result.Unavailable, r.submit("AB3CD4EF5G")); assertNull(r.activeUntilMs())
        }
    }

    @Test fun lockoutAfterFiveWrongTries() {
        // Expected: 5 wrong tries, then even the right code waits 60 s; after that it works.
        val r = unlock()
        repeat(5) { assertEquals(Result.Wrong, r.submit("NOPE")) }
        assertEquals(Result.LockedOut(60), r.submit("AB3CD4EF5G"))
        clock += 59_000; assertEquals(Result.LockedOut(1), r.submit("AB3CD4EF5G"))
        clock += 1_000; assertIs<Result.Unlocked>(r.submit("AB3CD4EF5G"))
    }

    @Test fun acceptedStateExpires() {
        // Expected: remembered acceptance stops counting after the date, with no new submit.
        val store = ReviewUnlock.MemoryStore(accepted = true); val r = unlock(store = store)
        assertEquals(endMs, r.activeUntilMs())
        clock = endMs + 1; assertNull(r.activeUntilMs())
    }

    private class Billing(var s: SubscriptionState.State) : SubscriptionState.Billing {
        override suspend fun entitlement() = s
        override fun updates(): Flow<Unit> = emptyFlow()
        override suspend fun restore() {}
    }

    @Test fun subscriptionStateUsesReviewAndFallsBack() = runTest {
        // Expected: Inactive → code → Review(end) with paid features; after the date paid features
        // are off at once and refresh() shows the store's Inactive; a real subscription wins.
        val b = Billing(SubscriptionState.State.Inactive)
        val s = SubscriptionState(false, billing = b, review = unlock())
        s.refresh(); assertEquals(SubscriptionState.State.Inactive, s.state.value); assertFalse(s.allowsPaidFeatures)
        assertEquals(Result.Wrong, s.submitReviewCode("x")); assertFalse(s.allowsPaidFeatures)
        assertIs<Result.Unlocked>(s.submitReviewCode("ab3cd4ef5g"))
        assertEquals(SubscriptionState.State.Review(endMs), s.state.value); assertTrue(s.allowsPaidFeatures)
        clock = endMs + 1; assertFalse(s.allowsPaidFeatures)
        s.refresh(); assertEquals(SubscriptionState.State.Inactive, s.state.value)
        b.s = SubscriptionState.State.Active(null, false); s.refresh(); assertEquals(b.s, s.state.value)
    }
}
