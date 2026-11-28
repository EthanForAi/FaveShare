package com.localpocket.android

import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.test.ext.junit.runners.AndroidJUnit4
import com.localpocket.android.model.AppTab
import com.localpocket.android.platform.PastedContent
import com.localpocket.core.*
import com.localpocket.shared.fake.FakeCore
import com.localpocket.shared.state.SubscriptionState
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/** Compose UI tests of every screen and flow against FakeCore (same seeded library as MockCore). */
@RunWith(AndroidJUnit4::class)
class ScreensUiTest {
    @get:Rule val rule = createComposeRule()

    @Test fun onboardingCreateGroup() {
        // Case: fresh phone: This is my first device → name + password → Create group → Open FaveShare.
        // Expected: welcome shows the Android headline; Create is disabled for a short password; "Your group is ready"; tabs after Open; the core has a group with that person name.
        val h = rule.launch(FakeCore("Pixel 9", DeviceKind.ANDROID, seed = false, hasGroup = false))
        rule.onNodeWithText("Your favorites on all your devices").assertIsDisplayed()
        rule.onNodeWithTag("onboarding.firstDevice").tap()
        rule.onNodeWithTag("onboarding.createName").performTextReplacement("Wen")
        rule.onNodeWithTag("password.field").performTextReplacement("short")
        rule.onNodeWithTag("onboarding.create").assertIsNotEnabled()
        rule.onNodeWithTag("password.field").performTextReplacement("harbor-maple-71")
        rule.onNodeWithTag("onboarding.create").tap()
        rule.waitText("Your group is ready")
        rule.onNodeWithTag("onboarding.open").tap()
        rule.waitUntil(5000) { h.model.onboarding == null }
        rule.onNodeWithTag("tab.favorites").assertIsDisplayed()
        val g = runBlocking { h.core.groupState() }
        assertTrue(g.hasGroup); assertEquals("Wen", g.myPersonName)
    }

    @Test fun onboardingJoinWithWrongPasswordThenRight() {
        // Case: Type the code path → manual address → password tab with a wrong then the right password.
        // Expected: error with tries left after the wrong one; "You are in" after the right one.
        val h = rule.launch(FakeCore("Pixel 9", DeviceKind.ANDROID, seed = false, hasGroup = false))
        rule.onNodeWithTag("onboarding.scan").tap()
        rule.onNodeWithTag("scan.typeCode").tap()
        rule.onNodeWithTag("onboarding.continue").tap()
        rule.onNodeWithTag("onboarding.manual").tap()
        rule.onNodeWithTag("address.host").performTextReplacement("192.168.1.20")
        rule.onNodeWithTag("address.continue").tap()
        rule.onNodeWithText("Group password").tap()
        rule.onNodeWithTag("password.field").performTextReplacement("wrong-password")
        rule.onNodeWithTag("onboarding.join").tap()
        rule.waitUntil(5000) { rule.onAllNodesWithTag("onboarding.error", true).fetchSemanticsNodes().isNotEmpty() }
        rule.onNodeWithTag("password.field").performTextReplacement(FakeCore.DEMO_PASSWORD)
        rule.onNodeWithTag("onboarding.join").tap()
        rule.waitText("You are in")
        assertTrue(runBlocking { h.core.groupState().hasGroup })
    }

    @Test fun favoritesListSearchAndDetail() {
        // Case: seeded library; search "lemon"; open the result; pin it; go back.
        // Expected: six rows; search leaves the recipe only; detail shows link host and Open; pin toast; back to list.
        val h = rule.launch()
        rule.onNodeWithTag("favorite.row.Wi-Fi at grandma's").assertExists()
        rule.onNodeWithTag("search.field").performTextReplacement("lemon")
        rule.waitUntil(5000) { rule.onAllNodesWithTag("favorite.row.School pickup").fetchSemanticsNodes().isEmpty() }
        rule.onNodeWithTag("favorite.row.Lemon cake recipe").tap()
        rule.onNodeWithTag("detail.open").assertIsDisplayed()
        rule.onNodeWithText("example.com").assertIsDisplayed()
        rule.onNodeWithTag("detail.pin").tap()
        rule.waitToast("Pinned on all your devices")
        rule.onNodeWithTag("detail.open").tap()
        assertEquals("https://example.com/lemon-cake", h.platform.opened.last())
        rule.onNodeWithTag("toast").tap() // the toast sits over the top bar, as on the iPhone; a tap dismisses it
        rule.onNodeWithTag("detail.back").tap()
        rule.onNodeWithTag("favorites.list").assertExists()
    }

    @Test fun detailCopyShareDeleteUndo() {
        // Case: text favorite detail: Copy, Share, Delete → confirm → Undo.
        // Expected: platform got the body for copy and share; delete toast with Undo; after Undo the favorite is back.
        val h = rule.launch()
        rule.onNodeWithTag("favorite.row.School pickup").tap()
        rule.onNodeWithTag("detail.copy").tap()
        rule.waitToast("Copied. Paste it in any app.")
        assertEquals("Tuesdays 15:30, gate B", h.platform.copied.last())
        rule.onNodeWithTag("detail.share").tap(); rule.waitForIdle()
        assertEquals("Tuesdays 15:30, gate B", h.platform.shared.last())
        rule.onNodeWithTag("detail.delete").tap()
        rule.onNodeWithTag("delete.confirm").tap()
        rule.waitToast("Deleted on both devices")
        rule.onNodeWithTag("toast.action").tap()
        rule.waitUntil(5000) { runBlocking { h.core.favorites(FavoriteQuery()).any { it.title == "School pickup" } } }
    }

    @Test fun collectionsChipsAndNewCollection() {
        // Case: tap the Recipes chip, then create "Kids" with the + chip.
        // Expected: Recipes shows only its favorite; the new collection is created and selected (empty state).
        val h = rule.launch()
        rule.onNodeWithTag("chip.Recipes").tap()
        rule.waitUntil(5000) { rule.onAllNodesWithTag("favorite.row.School pickup").fetchSemanticsNodes().isEmpty() }
        rule.onNodeWithTag("favorite.row.Lemon cake recipe").assertExists()
        rule.onNodeWithTag("chip.newCollection").tap()
        rule.onNodeWithTag("collection.newName").performTextReplacement("Kids")
        rule.onNodeWithTag("collection.newName.ok").tap()
        rule.waitText("No favorites here")
        assertTrue(h.model.collections.any { it.name == "Kids" })
    }

    @Test fun addNoteAndLink() {
        // Case: + → Write a note → Save; + → Add a link with bad then good input.
        // Expected: the note is saved; the link shows "That doesn't look like a web link." first, then saves as LINK.
        val h = rule.launch(FakeCore("Pixel 9", DeviceKind.ANDROID, seed = false))
        rule.onNodeWithTag("fab.add").tap()
        rule.onNodeWithTag("add.note").tap()
        rule.onNodeWithTag("compose.body").performTextReplacement("Grandma's cookie recipe")
        rule.onNodeWithTag("compose.save").tap()
        rule.waitUntil(5000) { runBlocking { h.core.favorites(FavoriteQuery()).size == 1 } }
        rule.onNodeWithTag("fab.add").tap()
        rule.onNodeWithTag("add.link").tap()
        rule.onNodeWithTag("compose.body").performTextReplacement("not a link")
        rule.onNodeWithTag("compose.save").tap()
        rule.onNodeWithText("That doesn't look like a web link.").assertIsDisplayed()
        rule.onNodeWithTag("compose.body").performTextReplacement("example.org/school")
        rule.onNodeWithTag("compose.save").tap()
        rule.waitUntil(5000) { runBlocking { h.core.favorites(FavoriteQuery()).any { it.kind == FavoriteKind.LINK } } }
    }

    @Test fun addPasteEmptyAndText() {
        // Case: Add › Paste with an empty clipboard, then with text.
        // Expected: "The clipboard is empty." toast; then the text is saved with "Pasted into Favorites".
        val h = rule.launch(FakeCore("Pixel 9", DeviceKind.ANDROID, seed = false))
        rule.onNodeWithTag("fab.add").tap()
        rule.onNodeWithTag("add.paste").tap()
        rule.waitToast("The clipboard is empty.")
        h.platform.clipboard = PastedContent.Text("Door code 4821")
        rule.onNodeWithTag("add.paste").tap()
        rule.waitToast("Pasted into Favorites")
        assertEquals("Door code 4821", runBlocking { h.core.favorites(FavoriteQuery()).single().title.let { h.core.favorite(h.core.favorites(FavoriteQuery()).single().id).body } })
    }

    @Test fun historyPasteStarClear() {
        // Case: History tab: Paste a text, star it, then Clear history.
        // Expected: the clip row appears with "Only on this phone"; star saves to favorites (favorited); clear empties History.
        val h = rule.launch(FakeCore("Pixel 9", DeviceKind.ANDROID, seed = false))
        rule.onNodeWithTag("tab.history").tap()
        rule.onNodeWithText("Only on this phone.", substring = true).assertIsDisplayed()
        h.platform.clipboard = PastedContent.Text("Pickup at 15:30")
        rule.onNodeWithTag("history.paste").tap()
        rule.waitText("Pickup at 15:30")
        rule.onNodeWithTag("history.star").tap()
        rule.waitUntil(5000) { runBlocking { h.core.history("").first().favorited } }
        rule.onNodeWithTag("history.copy").tap()
        rule.waitUntil(5000) { h.platform.copied.lastOrNull() == "Pickup at 15:30" }
        rule.onNodeWithTag("history.more").tap()
        rule.onNodeWithTag("history.clear").tap()
        rule.onNodeWithTag("confirm.ok").tap()
        rule.waitText("Nothing here yet")
    }

    @Test fun devicesRenameAddDeviceChangePassword() {
        // Case: Devices tab: rename this phone; Add a device (show password, invite code); change password.
        // Expected: rename toast; password revealed; a device code + QR appear; password changed toast.
        val h = rule.launch()
        rule.onNodeWithTag("tab.devices").tap()
        rule.onNodeWithTag("devices.rename").tap()
        rule.onNodeWithTag("devices.deviceName").performTextReplacement("Kitchen phone")
        rule.onNodeWithTag("devices.deviceName.ok").tap()
        rule.waitToast("This phone is now “Kitchen phone”")
        rule.onNodeWithTag("devices.add").performScrollTo().tap()
        rule.onNodeWithTag("password.reveal").tap()
        rule.onNodeWithText(FakeCore.DEMO_PASSWORD).assertExists()
        rule.onNodeWithTag("devices.inviteMine").tap()
        rule.waitUntil(5000) { rule.onAllNodesWithTag("devices.deviceCode", true).fetchSemanticsNodes().isNotEmpty() }
        rule.onNodeWithTag("devices.qr").assertExists()
        rule.onNodeWithText("Done").performScrollTo().tap()
        assertEquals("Kitchen phone", h.core.deviceName)
    }

    @Test fun devicesLeaveGroupGoesToWelcome() {
        // Case: Stop syncing this phone → confirm.
        // Expected: toast and onboarding welcome (no group).
        val h = rule.launch()
        rule.onNodeWithTag("tab.devices").tap()
        rule.onNodeWithTag("devices.leave").performScrollTo().tap()
        rule.onNodeWithTag("confirm.ok").tap()
        rule.waitUntil(5000) { h.model.onboarding != null }
        assertFalse(runBlocking { h.core.groupState().hasGroup })
    }

    @Test fun settingsTogglesAndRecentlyDeleted() {
        // Case: turn off "Check clipboard when opening", pick 100 MB auto-download, open Recently Deleted and restore a deleted item.
        // Expected: settings saved in the core; trash lists the item; restore toast; the item is back.
        val h = rule.launch()
        val id = runBlocking { h.core.favorites(FavoriteQuery()).first { it.title == "Router admin" }.id.also { h.core.delete(listOf(it)) } }
        rule.onNodeWithTag("tab.settings").tap()
        rule.onNodeWithTag("settings.clipboard").tap()
        rule.onNodeWithTag("settings.autoDownload").performScrollTo().tap()
        rule.onNodeWithText("Up to 100 MB").tap()
        rule.waitUntil(5000) { runBlocking { h.core.settings().let { !it.checkClipboardOnOpen && it.phoneAutoDownloadMB == 100 } } }
        rule.onNodeWithTag("settings.trash").performScrollTo().tap()
        rule.onNodeWithTag("trash.row.Router admin").assertExists()
        rule.onNodeWithTag("trash.restore").tap()
        rule.waitToast("Restored on all your devices")
        rule.waitUntil(5000) { runBlocking { h.core.favorites(FavoriteQuery()).any { it.id == id } } }
    }

    @Test fun paywallWhenUnsubscribed() {
        // Case: unsubscribed: tap +; then Start Free Month.
        // Expected: the paywall opens (not the Add sheet) with the price line; Start asks Play; Settings shows "Not subscribed".
        val h = rule.launch(sub = SubscriptionState(false, SubscriptionState.State.Inactive))
        rule.onNodeWithTag("fab.add").tap()
        rule.onNodeWithTag("paywall").assertExists()
        rule.onNodeWithText("1 month free, then $0.99 a month").assertExists()
        rule.onNodeWithTag("paywall.buy").tap()
        rule.waitUntil(3000) { h.platform.bought }
        assertFalse(h.model.showAddSheet)
    }

    @Test fun incomingInviteAccept() {
        // Case: another device invites this phone to its shared group; the user accepts with a name.
        // Expected: sheet shows the inviter and the number; after Accept the sheet closes and the Devices tab shows.
        val h = rule.launch()
        h.core.simulateIncomingInvite()
        rule.waitUntil(5000) { h.model.incomingInvite != null }
        rule.onNodeWithTag("invite.title").assertIsDisplayed()
        rule.onNodeWithTag("invite.number").assertExists()
        rule.onNodeWithTag("invite.accept").performScrollTo().tap()
        rule.waitUntil(5000) { h.model.incomingInvite == null }
        assertEquals(AppTab.DEVICES, h.model.tab)
    }

    @Test fun conflictCardKeepBoth() {
        // Case: a favorite edited on two devices; open it; Keep both.
        // Expected: the conflict card shows both versions; Keep both → "Kept both versions".
        val h = rule.launch()
        val id = runBlocking { h.core.favorites(FavoriteQuery()).first { it.title == "School pickup" }.id }
        h.core.simulateConflict(id, "MacBook", "Wednesdays 16:00")
        rule.waitForIdle()
        rule.onNodeWithTag("favorite.row.School pickup").tap()
        rule.onNodeWithTag("detail.conflict").performScrollTo().assertIsDisplayed()
        rule.onNodeWithText("Wednesdays 16:00").assertExists()
        rule.onNodeWithTag("conflict.keepBoth").performScrollTo().tap()
        rule.waitToast("Kept both versions")
    }

    @Test fun remoteFileShowsDownloadCard() {
        // Case: a file favorite that is not on this phone yet (arrived from the Mac), off Wi-Fi.
        // Expected: "Not on this phone yet" card; button reads "Download on Wi-Fi"; tapping it says downloads wait for Wi-Fi; Share explains download first.
        val mac = FakeCore("MacBook", DeviceKind.MAC, seed = false)
        val phone = FakeCore("Pixel 9", DeviceKind.ANDROID, seed = false)
        FakeCore.link(phone, mac)
        val f = java.io.File(androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().targetContext.cacheDir, "big.pdf").apply { writeBytes(ByteArray(30_000_000)) }
        runBlocking { mac.importFile(f.path, null, null) }
        rule.launch(phone, allowed = false)
        rule.waitUntil(5000) { rule.onAllNodesWithTag("favorite.row.big.pdf").fetchSemanticsNodes().isNotEmpty() }
        val remote = runBlocking { phone.favorites(FavoriteQuery()).single().localState }
        rule.onNodeWithTag("favorite.row.big.pdf").tap()
        if (remote == AssetLocalState.REMOTE) {
            rule.onNodeWithText("Not on this phone yet").assertIsDisplayed()
            rule.onNodeWithText("Download on Wi-Fi").tap()
            rule.waitToast("Downloads wait for Wi-Fi.")
            rule.onNodeWithTag("detail.share").tap()
            rule.onNodeWithTag("share.blocked.download").assertExists()
        } else fail("FakeCore delivered the file eagerly; expected REMOTE on a phone")
    }
}
