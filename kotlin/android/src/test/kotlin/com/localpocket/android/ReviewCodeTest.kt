package com.localpocket.android

import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createComposeRule
import com.localpocket.shared.state.ReviewUnlock
import com.localpocket.shared.state.SubscriptionState
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** The Play reviewer code: dialog in the paywall and Settings › Subscription (Robolectric, FakeCore). */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ReviewCodeTest {
    @get:Rule val rule = createComposeRule()

    private fun sub(code: String? = "AB3CD4EF5G") = SubscriptionState(false, null,
        object : SubscriptionState.Billing {
            override suspend fun entitlement() = SubscriptionState.State.Inactive
            override fun updates() = kotlinx.coroutines.flow.emptyFlow<Unit>()
            override suspend fun restore() {}
        }, ReviewUnlock(code, "2099-01-31", ReviewUnlock.MemoryStore()))

    @Test fun settingsDialogUnlocksAndRowShowsDate() {
        // Case: Settings › Subscription › Have a review code? → wrong code, then the code in lower case with spaces.
        // Expected: error for the wrong code; then the dialog closes, status reads "Unlocked for review until Jan 31, 2099",
        // the button is gone and paid features are allowed.
        val s = sub(); val h = rule.launch(sub = s); kotlinx.coroutines.runBlocking { s.refresh() }
        rule.onNodeWithTag("tab.settings").tap()
        rule.onNodeWithTag("review.open").performScrollTo().tap()
        rule.onNodeWithTag("review.field").performTextReplacement("WRONG12345")
        rule.onNodeWithTag("review.ok").tap()
        rule.waitText("That code didn't work.")
        rule.onNodeWithTag("review.field").performTextReplacement(" ab3cd 4ef5g ")
        rule.onNodeWithTag("review.ok").tap()
        rule.waitText("Unlocked for review until Jan 31, 2099")
        assertTrue(rule.onAllNodesWithTag("review.open").fetchSemanticsNodes().isEmpty())
        assertTrue(s.allowsPaidFeatures)
    }

    @Test fun paywallDialogUnlocks() {
        // Expected: the paywall's button opens the dialog; the right code closes the paywall.
        val s = sub(); val h = rule.launch(sub = s); kotlinx.coroutines.runBlocking { s.refresh() }
        rule.runOnIdle { h.model.showPaywall = true }
        rule.onNodeWithTag("review.open").performScrollTo().tap()
        rule.onNodeWithTag("review.field").performTextReplacement("AB3CD4EF5G")
        rule.onNodeWithTag("review.ok").tap()
        rule.waitUntil(5000) { !h.model.showPaywall }
        assertTrue(s.state.value is SubscriptionState.State.Review)
    }

    @Test fun hiddenWithoutConfig() {
        val s = sub(code = null); val h = rule.launch(sub = s); kotlinx.coroutines.runBlocking { s.refresh() }
        rule.onNodeWithTag("tab.settings").tap(); rule.waitForIdle()
        assertTrue(rule.onAllNodesWithTag("review.open").fetchSemanticsNodes().isEmpty())
    }
}
