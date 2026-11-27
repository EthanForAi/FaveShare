package com.localpocket.android

import com.localpocket.android.l10n.Tr
import com.localpocket.android.model.*
import com.localpocket.android.platform.PastedContent
import com.localpocket.android.platform.SyncControl
import com.localpocket.core.*
import com.localpocket.shared.fake.FakeCore
import com.localpocket.shared.state.SubscriptionState
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import java.util.Locale

@OptIn(ExperimentalCoroutinesApi::class)
class AppModelTest {
    class FakeSync(allowed: Boolean = true) : SyncControl {
        override val networkAllowed = MutableStateFlow(allowed)
        override val discovered = MutableStateFlow<List<PeerEndpoint>>(emptyList())
        var syncs = 0
        override suspend fun syncNow() { syncs++ }
        override suspend fun refreshAdvertisement() {}
    }

    @Before fun english() { Tr.install(Locale.ENGLISH) }

    private fun TestScope.model(core: FaveCore = FakeCore("Pixel", DeviceKind.ANDROID), sync: FakeSync = FakeSync(), sub: SubscriptionState = SubscriptionState(true),
                                clip: PastedContent? = null) =
        AppModel(core, backgroundScope, sync, sub, readClipboardIfChanged = { clip })

    @Test fun startDecidesOnboarding() = runTest(UnconfinedTestDispatcher()) {
        // Case: a core without a group, and one with a group.
        // Expected: WELCOME without a group, none with one; started set.
        val a = model(FakeCore("Pixel", DeviceKind.ANDROID, hasGroup = false)); a.start()
        assertEquals(OnboardingEntry.WELCOME, a.onboarding); assertTrue(a.started)
        val b = model(); b.start(); assertNull(b.onboarding); assertTrue(b.groupState!!.hasGroup)
    }

    @Test fun androidWordingOverridesIphone() = runTest(UnconfinedTestDispatcher()) {
        // Case: renaming this device shows the iPhone's toast key.
        // Expected: Android wording "This phone is now “Kitchen”".
        val m = model(); m.start(); m.renameThisDevice("  Kitchen ")
        assertEquals("This phone is now “Kitchen”", m.toast?.message)
        assertEquals("Kitchen", m.core.deviceName)
    }

    @Test fun deleteWithUndoRestores() = runTest(UnconfinedTestDispatcher()) {
        // Case: delete a favorite, then tap Undo on the toast.
        // Expected: toast "Deleted on both devices" with "Undo"; the favorite is in trash, then back in the list.
        val m = model(); m.start()
        val id = m.core.createText("Note", "Body", FavoriteKind.TEXT, null)
        m.delete(id)
        assertEquals("Deleted on both devices", m.toast?.message); assertEquals("Undo", m.toast?.actionTitle)
        assertTrue(m.core.trash().any { it.id == id })
        m.toast!!.action!!.invoke(); advanceUntilIdle()
        assertTrue(m.core.favorites(FavoriteQuery()).any { it.id == id })
    }

    @Test fun paidGateOpensPaywall() = runTest(UnconfinedTestDispatcher()) {
        // Case: unsubscribed user saves a pasted text and asks for a download.
        // Expected: requirePaid false, paywall shown, nothing saved.
        val core = FakeCore("Pixel", DeviceKind.ANDROID, seed = false)
        val m = model(core, sub = SubscriptionState(false, SubscriptionState.State.Inactive)); m.start()
        assertFalse(m.saveFavorite(PastedContent.Text("hi"), null))
        assertTrue(m.showPaywall); assertEquals(0, core.favorites(FavoriteQuery()).size)
    }

    @Test fun pasteSavesLinkAndCode() = runTest(UnconfinedTestDispatcher()) {
        // Case: Add › Paste with a link and with a shell snippet.
        // Expected: kinds LINK and CODE; toast "Pasted into Favorites".
        val core = FakeCore("Pixel", DeviceKind.ANDROID, seed = false)
        val m = model(core); m.start()
        assertTrue(m.saveFavorite(PastedContent.Link("https://a.example"), null))
        assertTrue(m.saveFavorite(PastedContent.Text("git pull && make"), null))
        assertEquals(setOf(FavoriteKind.LINK, FavoriteKind.CODE), core.favorites(FavoriteQuery()).map { it.kind }.toSet())
        assertEquals("Pasted into Favorites", m.toast?.message)
    }

    @Test fun clipboardOnOpenRespectsSettings() = runTest(UnconfinedTestDispatcher()) {
        // Case: app opens with new clipboard text; then the setting is turned off.
        // Expected: the clip is recorded once into History; with the setting off nothing is read.
        val core = FakeCore("Pixel", DeviceKind.ANDROID, seed = false)
        val m = model(core, clip = PastedContent.Text("copied on open")); m.start()
        m.checkClipboardOnOpen()
        assertEquals("copied on open", core.history("").first().text)
        m.updateSettings { it.copy(checkClipboardOnOpen = false) }; advanceUntilIdle()
        val n = core.history("").size
        m.checkClipboardOnOpen(); assertEquals(n, core.history("").size)
    }

    @Test fun downloadOffWifiWaits() = runTest(UnconfinedTestDispatcher()) {
        // Case: Download tapped while off Wi-Fi.
        // Expected: toast "Downloads wait for Wi-Fi.", no transfer started.
        val m = model(sync = FakeSync(false)); m.start()
        m.download("x")
        assertEquals("Downloads wait for Wi-Fi.", m.toast?.message); assertTrue(m.transfers.isEmpty())
    }

    @Test fun savedMessageFollowsNetworkAndPeer() = runTest(UnconfinedTestDispatcher()) {
        // Case: a group with another device; Wi-Fi on, then off.
        // Expected: "Saved. On its way to your <name>." / "…reaches your <name> when it's nearby." / "…on Wi-Fi.".
        val a = FakeCore("Pixel", DeviceKind.ANDROID); val mac = FakeCore("MacBook", DeviceKind.MAC); FakeCore.link(a, mac)
        val sync = FakeSync(true); val m = model(a, sync); m.start()
        val other = m.groupState!!.members.first { !it.isThisDevice }
        val msg = m.savedMessage()
        assertTrue(msg == "Saved. On its way to your ${other.name}." || msg == "Saved. It reaches your ${other.name} when it's nearby.")
        sync.networkAllowed.value = false
        assertEquals("Saved. It will reach your ${other.name} on Wi-Fi.", m.savedMessage())
    }

    @Test fun eventsDriveToastsAndTransfers() = runTest(UnconfinedTestDispatcher()) {
        // Case: core events for progress, a requested-download finish, an arrival, a version mismatch, invites.
        // Expected: transfers map updated then cleared (no toast for an automatic download, one for a failure); toasts with the iPhone wording; incoming invite set and closed.
        val m = model(); m.start()
        m.handle(CoreEvent.TransferProgress("f1", 50, 100)); assertEquals(0.5, m.transfers["f1"]!!, 0.0001)
        m.handle(CoreEvent.TransferFinished("f1", true)); assertNull(m.transfers["f1"])
        assertNull(m.toast) // small automatic downloads arrive quietly
        m.handle(CoreEvent.TransferFinished("f1", false))
        assertEquals("The download didn't finish. It will try again.", m.toast?.message)
        m.handle(CoreEvent.ItemArrived("f2", "Recipe", "MacBook")); assertEquals("“Recipe” arrived from MacBook", m.toast?.message); assertTrue("f2" in m.arrived)
        m.handle(CoreEvent.TransferPaused("f3", TransferPauseReason.NetworkNotAllowed)); assertEquals(TransferPauseReason.NetworkNotAllowed, m.pausedTransfers["f3"])
        m.handle(CoreEvent.VersionMismatch("MacBook")); assertEquals("Update FaveShare on MacBook to keep syncing.", m.toast?.message)
        val inv = IncomingInvite(7u, "Wen's Mac", DeviceKind.MAC, "Wen", listOf("Wen"), 42)
        m.handle(CoreEvent.InviteReceived(inv)); assertEquals(inv, m.incomingInvite)
        m.handle(CoreEvent.InviteClosed(7u)); assertNull(m.incomingInvite)
    }

    @Test fun outgoingInviteOutcome() = runTest(UnconfinedTestDispatcher()) {
        // Case: invite a nearby device and it joins.
        // Expected: outgoing set with the number; answer JOINED recorded with the joined name; outcome text.
        val core = FakeCore("Pixel", DeviceKind.ANDROID); val m = model(core); m.start()
        val d = core.nearbyDevices().first()
        m.invite(d, mine = false)
        val o = m.outgoing!!; assertEquals(d.model, o.model)
        m.handle(CoreEvent.InviteAnswered(o.invite.id, InviteOutcome.JOINED, "Anna's iPhone"))
        assertEquals(InviteOutcome.JOINED, m.outgoing!!.outcome)
        assertEquals("Anna's iPhone joined your shared group", m.outcomeText(InviteOutcome.JOINED, "Anna's iPhone"))
        assertEquals("X said no this time", m.outcomeText(InviteOutcome.DECLINED, "X"))
    }

    @Test fun inviteLinkWhileInGroupWarns() = runTest(UnconfinedTestDispatcher()) {
        // Case: a faveshare://join link opens while already in a group, then on a fresh phone.
        // Expected: warning toast with the phone wording; on the fresh phone the invite is pending and onboarding shows.
        val m = model(); m.start()
        m.openInviteLink("faveshare://join?h=10.0.0.2&p=47600&c=ABCD2345&k=mine")
        assertTrue(m.toast!!.message.startsWith("This phone already syncs")); assertNull(m.pendingInvite)
        val f = model(FakeCore("Pixel", DeviceKind.ANDROID, hasGroup = false)); f.start(); f.onboarding = null
        f.openInviteLink("faveshare://join?h=10.0.0.2&p=47600&c=ABCD2345&k=mine")
        assertEquals("10.0.0.2", f.pendingInvite!!.host); assertEquals(OnboardingEntry.WELCOME, f.onboarding)
    }

    @Test fun collectionsAndKeepOffline() = runTest(UnconfinedTestDispatcher()) {
        // Case: create a collection, share it with the team, make it Only me; keep offline off Wi-Fi.
        // Expected: collection listed; toasts with its name; keep offline off Wi-Fi says it downloads on Wi-Fi.
        val m = model(sync = FakeSync(false)); m.start()
        val id = m.createCollection("  Recipes ")!!
        assertEquals("Collection “Recipes” created", m.toast?.message)
        val c = m.collections.first { it.id == id }
        m.setCollectionTeam(c, true); assertEquals("“Recipes” is shared with your team", m.toast?.message)
        m.setCollectionTeam(c, false); assertEquals("“Recipes” is Only me now", m.toast?.message)
        val img = m.core.favorites(FavoriteQuery()).firstOrNull { !it.kind.isTextual } ?: return@runTest
        m.setKeepOffline(img.id, true, isRemote = true)
        assertEquals("Kept offline. It downloads on Wi-Fi.", m.toast?.message)
    }
}
