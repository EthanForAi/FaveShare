package com.localpocket.android.platform

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class OfferChoiceTest {
    private val base = OfferChoice("base", null, listOf(990_000L))
    private val trial = OfferChoice("trial", "free-month", listOf(0L, 990_000L))

    // Case: Play lists the base plan first, then the free-month offer.
    // Expected: the free-month offer is bought, whatever the order.
    @Test fun freeMonthWinsWhateverTheOrder() {
        assertEquals("trial", chooseOffer(listOf(base, trial)))
        assertEquals("trial", chooseOffer(listOf(trial, base)))
    }

    // Case: the user already had the free month, so Play lists only the base plan (or another paid offer before it).
    // Expected: the base plan.
    @Test fun withoutFreeMonthTheBasePlan() {
        assertEquals("base", chooseOffer(listOf(base)))
        assertEquals("base", chooseOffer(listOf(OfferChoice("promo", "promo", listOf(490_000L, 990_000L)), base)))
    }

    // Case: Play lists no offers. Expected: nothing to buy.
    @Test fun noOffers() = assertNull(chooseOffer(emptyList()))
}
