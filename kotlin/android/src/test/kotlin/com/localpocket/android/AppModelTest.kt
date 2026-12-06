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

    @Test fun freeAndroidNeverGatesPaidFeatures() = runTest(UnconfinedTestDispatcher()) {
        // Case: the Android app's own subscription (freeSubscription(), design D12: Android is free) after start,
        // refresh and restore; then saving a pasted text.
        // Expected: always unlocked, state Active(null, inTrial=false), requirePaid true every time, the text is saved
        // (1 favorite, toast "Pasted into Favorites").
        val core = FakeCore("Pixel", DeviceKind.ANDROID, seed = false)
        val sub = freeSubscription()
        val m = model(core, sub = sub); m.start()
        sub.start(backgroundScope); sub.refresh(); sub.restore()
        assertTrue(sub.alwaysUnlocked)
        assertEquals(SubscriptionState.State.Active(null, false), sub.state.value)
        assertFalse(sub.isInTrial)
        assertTrue(m.requirePaid())
        assertTrue(m.saveFavorite(PastedContent.Text("hi"), null))
        assertEquals(1, core.favorites(FavoriteQuery()).size)
        assertEquals("Pasted into Favorites", m.toast?.message)
        assertTrue(m.requirePaid())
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

    @Test fun clipTransferWithoutFavoriteIsQuietUnlessItFailed() = runTest(UnconfinedTestDispatcher()) {
        // Case: TransferFinished with no favorite id — a History clip from my other device that downloaded
        // by itself (or a file this phone sent) — first ok, then failed.
        // Expected: ok: no toast (the History row shows it); failed: "The download didn't finish. It will try again."
        val m = model(); m.start()
        m.handle(CoreEvent.TransferFinished(null, true))
        assertNull(m.toast)
        m.handle(CoreEvent.TransferFinished(null, false))
        assertEquals("The download didn't finish. It will try again.", m.toast?.message)
    }

    @Test fun deviceInAnotherGroupToastOpensAddMyDevice() = runTest(UnconfinedTestDispatcher()) {
        // Case: PeerInOtherGroup("172.168.21.41:52346") — an address entered by hand reached a device of another group;
        // the user taps the toast's action.
        // Expected: WARN toast "The device at 172.168.21.41 is in another group. Add it with Add my device." with the
        // action "Add my device"; no sheet asked for before the tap; the tap selects DEVICES and asks for the sheet.
        val m = model(); m.start()
        m.tab = AppTab.FAVORITES
        m.handle(CoreEvent.PeerInOtherGroup("172.168.21.41:52346"))
        assertEquals("The device at 172.168.21.41 is in another group. Add it with Add my device.", m.toast?.message)
        assertEquals(ToastTone.WARN, m.toast?.tone)
        assertEquals("Add my device", m.toast?.actionTitle)
        assertFalse(m.addMineRequested)
        m.toast!!.action!!.invoke()
        assertEquals(AppTab.DEVICES, m.tab)
        assertTrue(m.addMineRequested)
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

    @Test fun createGroupNeedsNoPassword() = runTest(UnconfinedTestDispatcher()) {
        // Case: a fresh phone creates its group with person name " Ann ".
        // Expected: no error; in a group as "Ann"; the core got a random 32-character password.
        val core = FakeCore("Pixel", DeviceKind.ANDROID, hasGroup = false)
        val m = model(core); m.start()
        assertNull(m.createGroup(" Ann "))
        assertTrue(m.groupState!!.hasGroup); assertEquals("Ann", m.groupState!!.myPersonName)
        assertEquals(32, core.revealPassword()!!.length)
        assertEquals("This device is already in a sync group.", m.createGroup(null))
    }

    @Test fun askToJoinWaitsThenJoins() = runTest(UnconfinedTestDispatcher()) {
        // Case: a fresh phone in onboarding asks the MacBook (in a group) as "Ben"; a second ask and an
        // invite while waiting; the MacBook accepts.
        // Expected: joinable = [MacBook Air]; outgoingJoin waits (number 58) and makes the model busy;
        // the second ask and the invite do nothing; JOINED closes onboarding, the phone is in a shared
        // group as "Ben" and the outcome reads "You joined the shared group on MacBook Air".
        val core = FakeCore("Pixel", DeviceKind.ANDROID, hasGroup = false)
        val m = model(core); m.start(); m.reloadNearby()
        assertEquals(OnboardingEntry.WELCOME, m.onboarding)
        assertEquals(listOf("MacBook Air"), m.joinable.map { it.model })
        val mac = m.joinable.single()
        m.askToJoin(mac, " Ben ")
        val o = m.outgoingJoin!!
        assertEquals("58", o.request.numberText); assertNull(o.outcome); assertTrue(m.busy)
        m.askToJoin(mac, "Ben"); assertEquals(o, m.outgoingJoin)
        m.invite(m.nearby.first(), mine = false); assertNull(m.outgoing)
        core.simulateJoinAnswer(InviteOutcome.JOINED); advanceUntilIdle()
        assertEquals(InviteOutcome.JOINED, m.outgoingJoin!!.outcome)
        assertNull(m.onboarding)
        assertEquals("Ben", m.groupState!!.myPersonName); assertTrue(m.groupState!!.inShared)
        assertEquals("You joined the shared group on MacBook Air", m.joinOutcomeText(InviteOutcome.JOINED, "MacBook Air"))
    }

    @Test fun askToJoinCancelAndFastAnswers() = runTest(UnconfinedTestDispatcher()) {
        // Case: ask then cancel; then a MacBook that answers Busy at once; asking a device that isn't in
        // a group; asking off Wi-Fi.
        // Expected: cancel clears the sheet and withdraws the core request; the immediate Busy is still
        // shown with the Apple wording; a not-found toast; the Wi-Fi message.
        val core = FakeCore("Pixel", DeviceKind.ANDROID, hasGroup = false)
        val m = model(core); m.start(); m.reloadNearby()
        val mac = m.joinable.single()
        m.askToJoin(mac); assertNotNull(core.outgoingJoinId)
        m.cancelOutgoingJoin(m.outgoingJoin); assertNull(m.outgoingJoin); assertNull(core.outgoingJoinId)
        core.demoJoinOutcome = InviteOutcome.BUSY
        m.askToJoin(mac); advanceUntilIdle()
        assertEquals(InviteOutcome.BUSY, m.outgoingJoin!!.outcome)
        assertEquals("MacBook Air is answering someone else. Try again in a moment.", m.joinOutcomeText(InviteOutcome.BUSY, "MacBook Air"))
        m.outgoingJoin = null
        m.askToJoin(m.nearby.first { !it.canAskToJoin })
        assertEquals("This item no longer exists.", m.toast?.message); assertNull(m.outgoingJoin)
        core.setNetworkAllowed(false)
        m.askToJoin(mac)
        assertEquals("Sync waits for Wi-Fi. Nothing uses mobile data.", m.toast?.message)
    }

    @Test fun joinRequestPromptAcceptAndDecline() = runTest(UnconfinedTestDispatcher()) {
        // Case: Anna asks to join; decline. Cy asks; accept. The asker withdraws a third request.
        // Expected: incomingJoin shows Anna and clears on decline (no toast); accepting Cy toasts
        // "Cy joined your shared group" and lists Cy as another person; a withdrawn request clears.
        val core = FakeCore("Pixel", DeviceKind.ANDROID)
        val m = model(core); m.start()
        core.simulateIncomingJoinRequest("Anna"); advanceUntilIdle()
        val anna = m.incomingJoin!!; assertEquals("Anna", anna.fromName)
        assertTrue(m.answerJoinRequest(anna, accept = false)); assertNull(m.incomingJoin)
        core.simulateIncomingJoinRequest("Cy", DeviceKind.ANDROID); advanceUntilIdle()
        assertTrue(m.answerJoinRequest(m.incomingJoin!!, accept = true))
        assertEquals("Cy joined your shared group", m.toast?.message)
        assertEquals("Cy", m.groupState!!.people.single { !it.isMe }.name)
        core.simulateIncomingJoinRequest("Dee"); advanceUntilIdle()
        assertNotNull(m.incomingJoin)
        core.simulateJoinRequestClosed(); advanceUntilIdle()
        assertNull(m.incomingJoin)
        // A request that is gone by the time Accept is tapped: an error toast, and the sheet closes.
        val gone = IncomingJoinRequest(999uL, "Eve", DeviceKind.IPHONE, 1)
        m.incomingJoin = gone
        assertFalse(m.answerJoinRequest(gone, accept = true)); assertNull(m.incomingJoin)
    }

    @Test fun pendingJoinRequestShowsOnOpen() = runTest(UnconfinedTestDispatcher()) {
        // Case: a request is waiting before the app becomes active.
        // Expected: didBecomeActive puts it on screen.
        val core = FakeCore("Pixel", DeviceKind.ANDROID)
        core.simulateIncomingJoinRequest("Anna")
        val m = model(core); m.didBecomeActive()
        assertEquals("Anna", m.incomingJoin?.fromName)
    }

    @Test fun teammatesAreRemovedOnlyAsAPerson() = runTest(UnconfinedTestDispatcher()) {
        // Case: teammate Anna with two devices; removeDevice on her iPhone; then removePerson(Anna).
        // Expected: isMine false for her devices; removeDevice does nothing (still 3 members); removing
        // the person leaves only this phone.
        val core = FakeCore("Pixel", DeviceKind.ANDROID)
        core.addTeammate("Anna", "Anna's iPhone" to DeviceKind.IPHONE, "Anna's MacBook" to DeviceKind.MAC)
        val m = model(core); m.start()
        val anna = m.groupState!!.people.single { !it.isMe }
        assertFalse(AppModel.isMine(anna.devices[0], m.groupState))
        assertTrue(AppModel.isMine(m.groupState!!.members.first { it.isThisDevice }, m.groupState))
        m.removeDevice(anna.devices[0]); assertEquals(3, m.groupState!!.members.size)
        m.removePerson(anna); assertEquals(1, m.groupState!!.members.size)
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

    private fun TestScope.named(core: FaveCore, model: String) =
        AppModel(core, backgroundScope, FakeSync(), SubscriptionState(true), modelName = model)

    @Test fun autoNameNeverUsesTheTeamName() = runTest(UnconfinedTestDispatcher()) {
        // Case: phone named after its model ("Pixel 9"); the team name "WenXu Mac" is set (as if typed on the Mac), then the group reloads.
        // Expected: the device name stays "Pixel 9" (not "WenXu Mac's Pixel 9"); the team name is "WenXu Mac".
        val core = FakeCore("Pixel 9", DeviceKind.ANDROID)
        val m = named(core, "Pixel 9"); m.start()
        core.setPersonName("WenXu Mac"); m.reloadGroup()
        assertEquals("Pixel 9", core.deviceName)
        assertEquals("Pixel 9", m.groupState!!.members.first { it.isThisDevice }.name)
        assertEquals("WenXu Mac", m.groupState!!.myPersonName)
    }

    @Test fun autoNameReplacesOnlyAGenericName() = runTest(UnconfinedTestDispatcher()) {
        // Case: phone named "Android" (generic) with the team name "WenXu Mac" set; model "Pixel 9".
        // Expected: renamed to the bare model "Pixel 9", never "WenXu Mac's Pixel 9".
        val core = FakeCore("Android", DeviceKind.ANDROID)
        core.setPersonName("WenXu Mac")
        val m = named(core, "Pixel 9"); m.start(); m.reloadGroup()
        assertEquals("Pixel 9", core.deviceName)
    }

    @Test fun teamNameChangeLeavesDeviceNameAlone() = runTest(UnconfinedTestDispatcher()) {
        // Case: user renamed the phone "Kitchen phone"; later the team name changes to "Wen", then "WenXu Mac".
        // Expected: the device name stays "Kitchen phone" after each change; the team name follows ("WenXu Mac").
        val core = FakeCore("Pixel 9", DeviceKind.ANDROID)
        val m = named(core, "Pixel 9"); m.start()
        m.renameThisDevice("Kitchen phone")
        assertEquals("Kitchen phone", core.deviceName)
        for (team in listOf("Wen", "WenXu Mac")) {
            core.setPersonName(team); m.reloadGroup()
            assertEquals("Kitchen phone", core.deviceName)
        }
        assertEquals("WenXu Mac", m.groupState!!.myPersonName)
    }
}
