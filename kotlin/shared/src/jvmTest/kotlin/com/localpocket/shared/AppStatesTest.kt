package com.localpocket.shared

import com.localpocket.core.*
import com.localpocket.shared.fake.FakeCore
import com.localpocket.shared.state.*
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull

@OptIn(ExperimentalCoroutinesApi::class)
class HistoryStateTest {
    @Test
    fun recordSearchPinClear() = runTest {
        // Case: record "hello", "world", "hello again"; search "hello" (debounced); pin "world";
        // clear history.
        // Expected: newest first; the search shows the 2 hello clips after 250 ms; clear keeps only
        // the pinned "world".
        val core = emptyFake()
        val s = HistoryState(core, uiScope()); advanceUntilIdle()
        val h = assertNotNull(s.record(NewClip(NewClip.Content.Text("hello"), "Notes")))
        val w = assertNotNull(s.record(NewClip(NewClip.Content.Text("world"), null)))
        val h2 = assertNotNull(s.record(NewClip(NewClip.Content.Text("hello again"), null)))
        advanceUntilIdle()
        assertEquals(listOf(h2, w, h), s.ui.value.clips.map { it.id })
        assertEquals("Text · 5 characters", s.ui.value.clips[2].storedAs)
        s.setSearch("hello"); advanceTimeBy(249); runCurrent()
        assertEquals(3, s.ui.value.clips.size)
        advanceTimeBy(2); runCurrent()
        assertEquals(listOf(h2, h), s.ui.value.clips.map { it.id })
        s.setSearch(""); advanceUntilIdle()
        s.setPinned(w, true); advanceUntilIdle()
        assertEquals(w, s.ui.value.clips[0].id)
        s.clear(); advanceUntilIdle()
        assertEquals(listOf(w), s.ui.value.clips.map { it.id })
    }

    @Test
    fun repeatIsNotRecordedTwice() = runTest {
        // Case: record the same text twice in a row.
        // Expected: an id, then null; one clip in History.
        val core = emptyFake()
        val s = HistoryState(core, uiScope()); advanceUntilIdle()
        assertNotNull(s.record(NewClip(NewClip.Content.Text("same"), null)))
        assertNull(s.record(NewClip(NewClip.Content.Text("same"), null)))
        advanceUntilIdle()
        assertEquals(1, s.ui.value.clips.size)
    }

    @Test
    fun starSavesToFavoritesWithTheRightNotice() = runTest {
        // Case: star a text clip; star a second clip with the same text (a copy already exists);
        // star with the subscription inactive.
        // Expected: "Saved to Favorites" and the clip marked favorited; "Saved. Also in “Unsorted”.";
        // paywallRequested with no new favorite.
        val core = emptyFake()
        val s = HistoryState(core, uiScope()); advanceUntilIdle()
        val a = assertNotNull(s.record(NewClip(NewClip.Content.Text("Lemon cake"), null)))
        advanceUntilIdle()
        assertNotNull(s.save(a))
        assertEquals("Saved to Favorites", s.notice.value)
        advanceUntilIdle()
        assertEquals(true, s.ui.value.clips[0].favorited)
        s.record(NewClip(NewClip.Content.Link("https://x.org"), null))
        val b = assertNotNull(s.record(NewClip(NewClip.Content.Text("Lemon cake"), null)))
        advanceUntilIdle()
        assertNotNull(s.save(b))
        assertEquals("Saved. Also in “Unsorted”.", s.notice.value)
        val gated = HistoryState(core, uiScope(), canAdd = { false }); advanceUntilIdle()
        val before = core.counts().all
        assertNull(gated.save(a))
        assertEquals(true, gated.paywallRequested.value)
        assertEquals(before, core.counts().all)
    }

    @Test
    fun historyOffRecordsNothingAndRemoveWorks() = runTest {
        // Case: record a clip, remove it; then turn History off and record again.
        // Expected: empty after remove; recording with History off returns null and adds nothing.
        val core = emptyFake()
        val s = HistoryState(core, uiScope()); advanceUntilIdle()
        val a = assertNotNull(s.record(NewClip(NewClip.Content.Text("x"), null)))
        s.remove(listOf(a)); advanceUntilIdle()
        assertEquals(emptyList(), s.ui.value.clips)
        core.updateSettings(core.settings().copy(historyEnabled = false))
        assertNull(s.record(NewClip(NewClip.Content.Text("y"), null)))
        advanceUntilIdle()
        assertEquals(emptyList(), s.ui.value.clips)
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
class DevicesStateTest {
    @Test
    fun peopleDevicesAndStatusLines() = runTest {
        // Case: a Windows fake linked with an Android fake, both in a group.
        // Expected: two members of one person (me), this device first with "This device"; the
        // phone "Nearby · up to date"; sync phase IDLE with 1 of 1 peers online.
        val pc = FakeCore("Studio PC", DeviceKind.WINDOWS, seed = false, now = TickClock())
        val phone = FakeCore("Pixel", DeviceKind.ANDROID, seed = false, now = TickClock())
        FakeCore.link(pc, phone)
        val s = DevicesState(pc, uiScope()); advanceUntilIdle()
        val ui = s.ui.value
        assertEquals(1, ui.people.size)
        assertEquals(true, ui.people[0].isMe)
        assertEquals(listOf("Studio PC", "Pixel"), ui.people[0].devices.map { it.name })
        assertEquals(listOf("This device", "Nearby · up to date"), ui.people[0].devices.map { it.status })
        assertEquals(listOf(DeviceKind.WINDOWS, DeviceKind.ANDROID), ui.people[0].devices.map { it.kind })
        assertEquals(SyncStatus(SyncPhase.IDLE, 1, 1, 0), ui.sync)
    }

    @Test
    fun removingThePhoneNudgesThePasswordAndTellsThePhone() = runTest {
        // Case: the PC removes the phone.
        // Expected: the PC shows one member and passwordChangeRecommended; the phone's holder sees
        // removedFromGroup.
        val pc = FakeCore("PC", DeviceKind.WINDOWS, seed = false, now = TickClock())
        val phone = FakeCore("Pixel", DeviceKind.ANDROID, seed = false, now = TickClock())
        FakeCore.link(pc, phone)
        val s = DevicesState(pc, uiScope())
        val p = DevicesState(phone, uiScope()); advanceUntilIdle()
        s.removeMember(phone.deviceId); advanceUntilIdle()
        assertEquals(1, s.ui.value.group?.members?.size)
        assertEquals(true, s.ui.value.group?.passwordChangeRecommended)
        assertEquals(true, p.ui.value.removedFromGroup)
    }

    @Test
    fun renamePasswordAndErrors() = runTest {
        // Case: rename this device, change the password to a short one then a long one, reveal it.
        // Expected: the new name in the member list; "Use at least 10 characters."; the new password.
        val core = emptyFake(group = true)
        val s = DevicesState(core, uiScope()); advanceUntilIdle()
        s.renameThisDevice("Kitchen tablet"); advanceUntilIdle()
        assertEquals("Kitchen tablet", s.ui.value.group?.members?.first()?.name)
        s.changePassword("short"); advanceUntilIdle()
        assertEquals("Use at least 10 characters.", s.error.value)
        s.changePassword("a much longer one"); advanceUntilIdle()
        assertEquals("a much longer one", s.revealPassword())
    }

    @Test
    fun nearbyInviteAndIncomingInvitation() = runTest {
        // Case: list nearby devices, invite the iPhone (answer: joined); then an invitation
        // arrives from "Wen's Mac" and is declined.
        // Expected: 2 nearby devices; the outgoing invite gets outcome JOINED; the incoming one shows
        // from "Wen's Mac" and is gone after declining.
        val core = emptyFake(group = true)
        val s = DevicesState(core, uiScope()); advanceUntilIdle()
        assertEquals(listOf("iPhone 17", "MacBook Air"), s.ui.value.nearby.map { it.model })
        val o = assertNotNull(s.invite("demo-iphone", mine = false))
        advanceUntilIdle()
        assertEquals(o, s.ui.value.outgoing)
        assertEquals(InviteOutcome.JOINED, s.ui.value.outgoingAnswer)
        core.simulateIncomingInvite()
        advanceUntilIdle()
        assertEquals("Wen's Mac", s.ui.value.incoming?.fromName)
        s.answer(accept = false); advanceUntilIdle()
        assertNull(s.ui.value.incoming)
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
class SyncStateTest {
    @Test
    fun networkAndPauseChangeThePhase() = runTest {
        // Case: an Android fake in a group linked to a PC; network off; on; pause sync in settings.
        // Expected: IDLE → WAITING_FOR_WIFI → IDLE → PAUSED. A Windows fake off the network is OFFLINE.
        val phone = FakeCore("Pixel", DeviceKind.ANDROID, seed = false, now = TickClock())
        val pc = FakeCore("PC", DeviceKind.WINDOWS, seed = false, now = TickClock())
        FakeCore.link(phone, pc)
        val s = SyncState(phone, uiScope()); advanceUntilIdle()
        assertEquals(SyncPhase.IDLE, s.status.value?.phase)
        s.networkChanged(false); advanceUntilIdle()
        assertEquals(SyncPhase.WAITING_FOR_WIFI, s.status.value?.phase)
        s.networkChanged(true); advanceUntilIdle()
        assertEquals(SyncPhase.IDLE, s.status.value?.phase)
        phone.updateSettings(phone.settings().copy(syncPaused = true)); advanceUntilIdle()
        assertEquals(SyncPhase.PAUSED, s.status.value?.phase)
        val w = SyncState(pc, uiScope()); advanceUntilIdle()
        w.networkChanged(false); advanceUntilIdle()
        assertEquals(SyncPhase.OFFLINE, w.status.value?.phase)
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
class SettingsStateTest {
    @Test
    fun defaultsUpdateAndStorage() = runTest {
        // Case: load settings, change retention to 7 days and add an excluded app, load storage.
        // Expected: the Apple defaults (30 days, 500 MB, …); then 7 and ["keepass.exe"] in both the
        // holder and the core; a storage report with the 500 MB cache limit in bytes.
        val core = emptyFake()
        val s = SettingsState(core, uiScope()); advanceUntilIdle()
        assertEquals(Settings(), s.settings.value)
        assertEquals(30, s.settings.value?.historyRetentionDays)
        s.update { it.copy(historyRetentionDays = 7, excludedApps = it.excludedApps + "keepass.exe") }; advanceUntilIdle()
        assertEquals(7, s.settings.value?.historyRetentionDays)
        assertEquals(listOf("keepass.exe"), core.settings().excludedApps)
        s.loadStorage(); advanceUntilIdle()
        assertEquals(500L * 1_048_576, s.storage.value?.historyCacheLimitBytes)
        assertEquals(listOf(7, 30, 90, 0), SettingsState.retentionChoices)
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
class OnboardingStateTest {
    private val ep = PeerEndpoint("192.168.1.5", 47600, "Ann's Mac", DeviceKind.MAC, "4821", null)

    @Test
    fun createAGroup() = runTest {
        // Case: Welcome → Create; a 5-character password; then a good one with a person name.
        // Expected: stays on CREATE with "Use at least 10 characters."; then DONE and the core has a
        // group with that person name.
        val core = emptyFake()
        val s = OnboardingState(core, uiScope())
        assertEquals(OnboardingState.Step.WELCOME, s.ui.value.step)
        s.startCreate()
        s.create("short", "Ann")
        assertEquals(OnboardingState.Step.CREATE, s.ui.value.step)
        assertEquals("Use at least 10 characters.", s.error.value)
        s.create("harbor-maple-71", "Ann")
        assertEquals(OnboardingState.Step.DONE, s.ui.value.step)
        assertEquals(true, core.groupState().hasGroup)
        assertEquals("Ann", core.groupState().myPersonName)
    }

    @Test
    fun joinAsNewPersonWithAWrongThenRightPassword() = runTest {
        // Case: Join → pick a device → wrong password → "I'm new" → back on PASSWORD with 4 tries
        // left; right password → "I'm new" named "Ben".
        // Expected: the wrong-password message with 4 tries; then DONE, in a group, person "Ben".
        val core = emptyFake()
        val s = OnboardingState(core, uiScope())
        s.startJoin()
        assertEquals(OnboardingState.Step.PICK_DEVICE, s.ui.value.step)
        s.pickDevice(ep)
        assertEquals(OnboardingState.Step.PASSWORD, s.ui.value.step)
        s.enterPassword("wrong password")
        assertEquals(OnboardingState.Step.WHO, s.ui.value.step)
        s.joinAsNewPerson("Ben")
        assertEquals(OnboardingState.Step.PASSWORD, s.ui.value.step)
        assertEquals(4, s.ui.value.attemptsLeft)
        assertEquals("That password didn't work. 4 tries left before a short wait.", s.error.value)
        s.enterPassword(FakeCore.DEMO_PASSWORD)
        s.joinAsNewPerson("Ben")
        assertEquals(OnboardingState.Step.DONE, s.ui.value.step)
        assertNull(s.error.value)
        assertEquals("Ben", core.groupState().myPersonName)
    }

    @Test
    fun addMyDeviceNeedsTheRightCode() = runTest {
        // Case: join with the right password as "Add my device" with a wrong code, then the right one
        // typed in lower case without the dash.
        // Expected: back on DEVICE_CODE with the code message; then DONE.
        val core = emptyFake()
        val s = OnboardingState(core, uiScope())
        s.startJoin(); s.pickDevice(ep); s.enterPassword(FakeCore.DEMO_PASSWORD); s.chooseMyDevice()
        assertEquals(OnboardingState.Step.DEVICE_CODE, s.ui.value.step)
        s.joinAsMyDevice("AAAA-BBBB")
        assertEquals(OnboardingState.Step.DEVICE_CODE, s.ui.value.step)
        assertEquals(
            "That code didn't match. On your other device, open Devices, tap Add my device and type the code it shows.",
            s.error.value,
        )
        s.joinAsMyDevice("k7q2m9xd")
        assertEquals(OnboardingState.Step.DONE, s.ui.value.step)
    }

    @Test
    fun inviteLinksAndBack() = runTest {
        // Case: a non-invite text; a family invite link then a name; and back from PASSWORD.
        // Expected: false with "That isn't a FaveShare code."; INVITE_NAME then DONE with person "Cy";
        // back from PASSWORD goes to PICK_DEVICE, from there to WELCOME.
        val core = emptyFake()
        val s = OnboardingState(core, uiScope())
        assertEquals(false, s.useInvite("hello"))
        assertEquals("That isn't a FaveShare code.", s.error.value)
        assertEquals(true, s.useInvite("faveshare://join?h=10.0.0.2&p=47600&c=K7Q2M9XD&k=family"))
        assertEquals(OnboardingState.Step.INVITE_NAME, s.ui.value.step)
        s.joinWithInvite("Cy")
        assertEquals(OnboardingState.Step.DONE, s.ui.value.step)
        assertEquals("Cy", core.groupState().myPersonName)
        val t = OnboardingState(emptyFake(), uiScope())
        t.startJoin(); t.pickDevice(ep); t.back()
        assertEquals(OnboardingState.Step.PICK_DEVICE, t.ui.value.step)
        t.back()
        assertEquals(OnboardingState.Step.WELCOME, t.ui.value.step)
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
class SubscriptionStateTest {
    private class FakeBilling(var state: SubscriptionState.State) : SubscriptionState.Billing {
        val changes = MutableSharedFlow<Unit>(extraBufferCapacity = 4)
        var restored = 0
        override suspend fun entitlement() = state
        override fun updates() = changes
        override suspend fun restore() { restored++ }
    }

    @Test
    fun gatingFollowsTheStore() = runTest {
        // Case: a store that says inactive, then a purchase (trial) arrives as an update; restore.
        // Expected: Checking allows (no paywall flash); Inactive blocks; Active(trial) allows with
        // isInTrial; restore asks the store once.
        val b = FakeBilling(SubscriptionState.State.Inactive)
        val s = SubscriptionState(alwaysUnlocked = false, billing = b)
        assertEquals(SubscriptionState.State.Checking, s.state.value)
        assertEquals(true, s.allowsPaidFeatures)
        s.start(uiScope()); advanceUntilIdle()
        assertEquals(SubscriptionState.State.Inactive, s.state.value)
        assertEquals(false, s.allowsPaidFeatures)
        b.state = SubscriptionState.State.Active(null, inTrial = true)
        b.changes.emit(Unit); advanceUntilIdle()
        assertEquals(true, s.allowsPaidFeatures)
        assertEquals(true, s.isInTrial)
        s.restore()
        assertEquals(1, b.restored)
    }

    @Test
    fun unlockedAndForcedStates() = runTest {
        // Case: alwaysUnlocked (Windows / debug); forced "inactive" and "trial"; an unknown value.
        // Expected: unlocked allows and never asks a store; forced states stay fixed; unknown → null.
        val u = SubscriptionState(alwaysUnlocked = true)
        u.start(uiScope()); advanceUntilIdle()
        assertEquals(SubscriptionState.State.Active(null, false), u.state.value)
        assertEquals(true, u.allowsPaidFeatures)
        val f = SubscriptionState(false, SubscriptionState.forcedState("inactive"), FakeBilling(SubscriptionState.State.Active(null, false)))
        f.start(uiScope()); advanceUntilIdle()
        assertEquals(SubscriptionState.State.Inactive, f.state.value)
        assertEquals(false, f.allowsPaidFeatures)
        assertEquals(SubscriptionState.State.Active(null, true), SubscriptionState.forcedState("TRIAL"))
        assertNull(SubscriptionState.forcedState("maybe"))
    }

    @Test
    fun appStateGatesAddingThroughTheSubscription() = runTest {
        // Case: FaveAppState with a forced inactive subscription; add a note through favorites.
        // Expected: the paywall is requested and the library stays empty.
        val core = emptyFake()
        val app = FaveAppState(core, uiScope(), SubscriptionState(false, SubscriptionState.State.Inactive))
        advanceUntilIdle()
        assertNull(app.favorites.createText(null, "x", FavoriteKind.TEXT))
        assertEquals(true, app.favorites.paywallRequested.value)
        assertEquals(0, core.counts().all)
    }
}
