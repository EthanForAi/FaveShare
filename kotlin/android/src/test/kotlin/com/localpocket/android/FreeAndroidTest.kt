package com.localpocket.android

import android.content.pm.PackageManager
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.test.core.app.ApplicationProvider
import com.localpocket.shared.state.SubscriptionState
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File

/**
 * Android is free (design D12, like Windows): no Play Billing, no paywall, no subscription UI,
 * sync never paused for subscription reasons (Robolectric, FakeCore).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class FreeAndroidTest {
    @get:Rule val rule = createComposeRule()

    @Test fun subscriptionIsTheWindowsOne() = runBlocking {
        // Case: the state FaveApp builds (freeSubscription()), before and after start/refresh/restore and a review code.
        // Expected: alwaysUnlocked, no review unlock, Active(null, false), allowsPaidFeatures true throughout;
        // a review code answers Unavailable (there is none on Android).
        val s = freeSubscription()
        assertTrue(s.alwaysUnlocked); assertNull(s.review)
        assertEquals(SubscriptionState.State.Active(null, false), s.state.value); assertTrue(s.allowsPaidFeatures)
        s.start(kotlinx.coroutines.CoroutineScope(kotlinx.coroutines.Dispatchers.Unconfined)); s.refresh(); s.restore()
        assertEquals(com.localpocket.shared.state.ReviewUnlock.Result.Unavailable, s.submitReviewCode("AB3CD4EF5G"))
        assertEquals(SubscriptionState.State.Active(null, false), s.state.value); assertTrue(s.allowsPaidFeatures)
    }

    @Test fun addOpensTheAddSheetNotAPaywall() {
        // Case: tap + on Favorites with the Android subscription.
        // Expected: the Add sheet opens; no node tagged "paywall" exists.
        val h = rule.launch(sub = freeSubscription())
        rule.onNodeWithTag("fab.add").tap()
        rule.waitUntil(3000) { h.model.showAddSheet }
        assertEquals(0, rule.onAllNodesWithTag("paywall").fetchSemanticsNodes().size)
    }

    @Test fun devicesShowNoSyncPausedBanner() {
        // Case: open the Devices tab with the Android subscription.
        // Expected: no "devices.subscribe" banner, no "Sync is paused…" text and no Subscribe button.
        rule.launch(sub = freeSubscription())
        rule.onNodeWithTag("tab.devices").tap(); rule.waitForIdle()
        assertEquals(0, rule.onAllNodesWithTag("devices.subscribe").fetchSemanticsNodes().size)
        assertEquals(0, rule.onAllNodesWithText("Sync is paused", substring = true).fetchSemanticsNodes().size)
        assertEquals(0, rule.onAllNodesWithText("Subscribe").fetchSemanticsNodes().size)
    }

    @Test fun settingsShowNoSubscriptionSection() {
        // Case: open Settings with the Android subscription.
        // Expected: Settings rendered (the Language row exists) but no subscription rows, review button or texts.
        rule.launch(sub = freeSubscription())
        rule.onNodeWithTag("tab.settings").tap(); rule.waitForIdle()
        assertTrue(rule.onAllNodesWithText("Language", substring = true).fetchSemanticsNodes().isNotEmpty())
        for (tag in listOf("subscription.status", "subscription.start", "subscription.manage", "subscription.restore", "review.open", "paywall"))
            assertEquals(tag, 0, rule.onAllNodesWithTag(tag).fetchSemanticsNodes().size)
        for (text in listOf("Subscription", "Start Free Month", "Manage Subscription", "Restore Purchases", "Have a review code?", "Not subscribed"))
            assertEquals(text, 0, rule.onAllNodesWithText(text).fetchSemanticsNodes().size)
    }

    @Test fun manifestHasNoBillingPermission() {
        // Case: the permissions the merged app manifest asks for (same dependencies in debug and release).
        // Expected: com.android.vending.BILLING is not among them; INTERNET still is (sanity check that we read it).
        val ctx = ApplicationProvider.getApplicationContext<android.app.Application>()
        val perms = ctx.packageManager.getPackageInfo(ctx.packageName, PackageManager.GET_PERMISSIONS).requestedPermissions.orEmpty().toList()
        assertTrue(perms.toString(), "android.permission.INTERNET" in perms)
        assertFalse(perms.toString(), "com.android.vending.BILLING" in perms)
    }

    @Test fun noStoreCodeLeftInTheApp() {
        // Case: every Kotlin source and the build script of the Android app (module dir is the test working dir).
        // Expected: none mentions Play Billing, the paywall, the reviewer code, LP_UNLOCKED or the share-sheet
        // "Saving needs a FaveShare subscription" message (0 hits).
        val sources = File("src/main").walkTopDown().filter { it.extension == "kt" }.toList() + File("build.gradle.kts")
        assertTrue(sources.size > 20)
        val banned = listOf("billingclient", "PlayBilling", "PaywallSheet", "showPaywall", "ReviewPrefs", "LP_REVIEW", "LP_UNLOCKED",
            "manageSubscription", "priceText", "Saving needs a FaveShare subscription", "Sending needs a FaveShare subscription", "Sync is paused. Subscribe", "libs.billing")
        val hits = sources.flatMap { f -> val text = f.readText(); banned.filter { it in text }.map { "${f.name}: $it" } }
        assertEquals(emptyList<String>(), hits)
    }
}
