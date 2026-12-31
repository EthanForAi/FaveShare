package com.localpocket.android

import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.test.ext.junit.runners.AndroidJUnit4
import com.localpocket.android.model.AppTab
import com.localpocket.android.platform.PastedContent
import com.localpocket.core.*
import com.localpocket.shared.fake.FakeCore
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
        // Case: fresh phone: This is my first device → name (no password) → Create group → Send link → Done.
        // Expected: welcome shows the Android headline and no Scan button; no password field; "Your group is ready" and the Get FaveShare step with the address; Send link shares the link and turns Skip into Done; tabs after Done; the core has a group with that person name.
        val h = rule.launch(FakeCore("Pixel 9", DeviceKind.ANDROID, seed = false, hasGroup = false))
        rule.onNodeWithText("Your favorites on all your devices").assertIsDisplayed()
        assertTrue(rule.onAllNodesWithTag("onboarding.scan").fetchSemanticsNodes().isEmpty())
        rule.onNodeWithTag("onboarding.firstDevice").tap()
        rule.onNodeWithTag("onboarding.createName").performTextReplacement("Wen")
        assertTrue(rule.onAllNodesWithTag("password.field").fetchSemanticsNodes().isEmpty())
        rule.onNodeWithTag("onboarding.create").tap()
        rule.waitText("Your group is ready")
        rule.onNodeWithText("Get FaveShare on your other device").assertExists()
        rule.onNodeWithTag("getApp.address").assertTextEquals("faveshare.wiseengage.ai/get")
        rule.onNodeWithText("Skip").assertExists()
        assertTrue(rule.onAllNodesWithTag("onboarding.back").fetchSemanticsNodes().isEmpty())
        rule.onNodeWithTag("getApp.send").tap()
        assertEquals(listOf("https://faveshare.wiseengage.ai/get"), h.platform.shared)
        rule.waitText("Done")
        rule.onNodeWithTag("onboarding.open").tap()
        rule.waitUntil(5000) { h.model.onboarding == null }
        rule.onNodeWithTag("tab.favorites").assertIsDisplayed()
        val g = runBlocking { h.core.groupState() }
        assertTrue(g.hasGroup); assertEquals("Wen", g.myPersonName)
    }

    @Test fun onboardingAskToJoin() {
        // Case: Ask to join → name "Ben" → Ask to join the MacBook → the MacBook accepts.
        // Expected: only the MacBook (in a group) is listed; the waiting sheet shows 58; after Joined the sheet says so and onboarding closes.
        val h = rule.launch(FakeCore("Pixel 9", DeviceKind.ANDROID, seed = false, hasGroup = false))
        rule.onNodeWithTag("onboarding.askToJoin").tap()
        rule.onNodeWithTag("askJoin.name").performTextReplacement("Ben")
        rule.onNodeWithTag("askJoin.ask.demo-mac").assertExists()
        assertTrue(rule.onAllNodesWithTag("askJoin.ask.demo-iphone").fetchSemanticsNodes().isEmpty())
        rule.onNodeWithTag("askJoin.ask.demo-mac").tap()
        rule.waitText("Waiting for someone on MacBook Air…")
        rule.onNodeWithText("58").assertExists()
        h.core.simulateJoinAnswer(InviteOutcome.JOINED)
        rule.waitText("You joined the shared group on MacBook Air")
        rule.onNodeWithTag("asking.done").tap()
        rule.waitUntil(5000) { h.model.onboarding == null }
        assertEquals("Ben", runBlocking { h.core.groupState() }.myPersonName)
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

    @Test fun devicesRenameAndNoPasswordUi() {
        // Case: Devices tab: rename this phone; look for the old password / Add a device / QR controls; open Add my device.
        // Expected: rename toast; no "Add a device", password or QR controls; Add my device lists nearby devices with Add and no QR fallback.
        val h = rule.launch()
        rule.onNodeWithTag("tab.devices").tap()
        rule.onNodeWithTag("devices.rename").tap()
        rule.onNodeWithTag("devices.deviceName").performTextReplacement("Kitchen phone")
        rule.onNodeWithTag("devices.deviceName.ok").tap()
        rule.waitToast("This phone is now “Kitchen phone”")
        for (tag in listOf("devices.add", "password.reveal", "devices.qr", "addMine.qr")) assertTrue(tag, rule.onAllNodesWithTag(tag).fetchSemanticsNodes().isEmpty())
        rule.onNodeWithTag("devices.addMine").performScrollTo().tap()
        rule.onNodeWithTag("nearby.add.demo-iphone").assertExists()
        assertTrue(rule.onAllNodesWithTag("addMine.qr").fetchSemanticsNodes().isEmpty())
        assertEquals("Kitchen phone", h.core.deviceName)
    }

    @Test fun devicesTeammateRemovedAsAPerson() {
        // Case: teammate Anna (two devices); tap "Remove Anna…" and confirm.
        // Expected: her device rows have no menu; the confirm dialog names Anna; after it she is gone.
        val core = FakeCore("Pixel 9", DeviceKind.ANDROID)
        val anna = core.addTeammate("Anna", "Anna's iPhone" to DeviceKind.IPHONE, "Anna's MacBook" to DeviceKind.MAC)
        val h = rule.launch(core)
        rule.onNodeWithTag("tab.devices").tap()
        rule.onNodeWithTag("member.Anna's iPhone").assertExists()
        assertTrue(rule.onAllNodesWithTag("member.menu.Anna's iPhone").fetchSemanticsNodes().isEmpty())
        rule.onNodeWithTag("devices.removePerson.${anna.personId}").performScrollTo().tap()
        rule.onNodeWithText("Remove Anna and all their devices?").assertExists()
        rule.onNodeWithTag("confirm.ok").tap()
        rule.waitUntil(5000) { h.model.groupState?.members?.size == 1 }
    }

    @Test fun joinRequestPromptAccept() {
        // Case: Anna asks to join this phone's group; Accept.
        // Expected: the prompt shows "Anna wants to join your shared group" and 58; after Accept the toast and Anna in the list.
        val h = rule.launch()
        h.core.simulateIncomingJoinRequest("Anna")
        rule.waitText("Anna wants to join your shared group")
        rule.onNodeWithText("58").assertExists()
        rule.onNodeWithTag("joinRequest.accept").tap()
        rule.waitToast("Anna joined your shared group")
        assertEquals("Anna", h.model.groupState?.people?.single { !it.isMe }?.name)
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

    @Test fun freeAppHasNoSubscriptionUi() {
        // Case: the Android app's own subscription (free, design D12): tap +, then open Devices and Settings.
        // Expected: + opens the Add sheet (no paywall); Devices shows no "Sync is paused" banner or Subscribe;
        // Settings has no Subscription section, Start Free Month, Restore Purchases or review code button.
        val h = rule.launch(sub = freeSubscription())
        rule.onNodeWithTag("fab.add").tap()
        rule.waitUntil(3000) { h.model.showAddSheet }
        assertEquals(0, rule.onAllNodesWithTag("paywall").fetchSemanticsNodes().size)
        h.model.showAddSheet = false
        rule.onNodeWithTag("tab.devices").tap()
        assertEquals(0, rule.onAllNodesWithTag("devices.subscribe").fetchSemanticsNodes().size)
        assertEquals(0, rule.onAllNodesWithText("Subscribe").fetchSemanticsNodes().size)
        rule.onNodeWithTag("tab.settings").tap()
        for (tag in listOf("subscription.status", "subscription.start", "subscription.manage", "subscription.restore", "review.open"))
            assertEquals(tag, 0, rule.onAllNodesWithTag(tag).fetchSemanticsNodes().size)
        for (text in listOf("Subscription", "Start Free Month", "Restore Purchases", "Have a review code?"))
            assertEquals(text, 0, rule.onAllNodesWithText(text).fetchSemanticsNodes().size)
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
        // Case: phone set to download files up to 20 MB by itself (the default is every file); a 30 MB favorite
        // arrives from the Mac, off Wi-Fi, so it is not on this phone yet.
        // Expected: "Not on this phone yet" card; button reads "Download on Wi-Fi"; tapping it says downloads wait for Wi-Fi; Share explains download first.
        val mac = FakeCore("MacBook", DeviceKind.MAC, seed = false)
        val phone = FakeCore("Pixel 9", DeviceKind.ANDROID, seed = false)
        FakeCore.link(phone, mac)
        runBlocking { phone.updateSettings(phone.settings().copy(phoneAutoDownloadMB = 20)) }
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
