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
import kotlin.test.assertFailsWith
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
    fun removingMyPhoneTellsThePhone() = runTest {
        // Case: the PC removes the phone (one of my own devices).
        // Expected: the PC shows one member; the phone's holder sees removedFromGroup.
        val pc = FakeCore("PC", DeviceKind.WINDOWS, seed = false, now = TickClock())
        val phone = FakeCore("Pixel", DeviceKind.ANDROID, seed = false, now = TickClock())
        FakeCore.link(pc, phone)
        val s = DevicesState(pc, uiScope())
        val p = DevicesState(phone, uiScope()); advanceUntilIdle()
        assertEquals(true, s.isMine(s.ui.value.group!!.members.first { it.id == phone.deviceId }))
        s.removeMember(phone.deviceId); advanceUntilIdle()
        assertEquals(1, s.ui.value.group?.members?.size)
        assertEquals(true, p.ui.value.removedFromGroup)
    }

    @Test
    fun teammatesGoOnlyAsAWholePerson() = runTest {
        // Case: a group with teammate Anna (iPhone + MacBook). Try to remove Anna's iPhone alone
        // through the holder, then directly through the core; then "Remove Anna".
        // Expected: two people (me, Anna with 2 devices, not mine); the holder ignores the single
        // device; the core refuses it (Invalid); removing the person drops both her devices and the
        // group is no longer a team.
        val core = emptyFake(group = true)
        val anna = core.addTeammate("Anna", "Anna's iPhone" to DeviceKind.IPHONE, "Anna's MacBook" to DeviceKind.MAC)
        val s = DevicesState(core, uiScope()); advanceUntilIdle()
        val people = s.ui.value.people
        assertEquals(listOf(true, false), people.map { it.isMe })
        assertEquals("Anna", people[1].name)
        assertEquals(listOf("Anna's iPhone", "Anna's MacBook"), people[1].devices.map { it.name })
        assertEquals(true, s.ui.value.group?.inShared)
        val iphone = people[1].devices[0]
        assertEquals(false, s.isMine(iphone))
        s.removeMember(iphone.id); advanceUntilIdle()
        assertEquals(3, s.ui.value.group?.members?.size)
        assertFailsWith<CoreError.Invalid> { core.removeMember(iphone.id) }
        s.removePerson(anna.personId); advanceUntilIdle()
        assertEquals(1, s.ui.value.group?.members?.size)
        assertEquals(false, s.ui.value.group?.inShared)
        s.removePerson(anna.personId); advanceUntilIdle()
        assertEquals("This item no longer exists.", s.error.value)
    }

    @Test
    fun renameAndPersonName() = runTest {
        // Case: rename this device; set my person name; set a blank one.
        // Expected: the new name in the member list and as my person name; an error for blank.
        val core = emptyFake(group = true)
        val s = DevicesState(core, uiScope()); advanceUntilIdle()
        s.renameThisDevice("Kitchen tablet"); advanceUntilIdle()
        assertEquals("Kitchen tablet", s.ui.value.group?.members?.first()?.name)
        s.setPersonName("Wen"); advanceUntilIdle()
        assertEquals("Wen", s.ui.value.group?.myPersonName)
        s.setPersonName("   "); advanceUntilIdle()
        assertNotNull(s.error.value)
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

    @Test
    fun askToJoinOnlyWhereAllowedAndOneAtATime() = runTest {
        // Case: nearby are the iPhone (not in a group) and the MacBook (in a group, j=1). Ask the
        // iPhone; ask the MacBook (stays waiting); ask again and invite while it waits; cancel.
        // Expected: joinable = [MacBook]; asking the iPhone fails (not found); the MacBook request
        // shows number 58 and makes the holder busy; a second ask and an invite are ignored while
        // busy; cancel clears it and the core no longer has an outgoing request.
        val core = emptyFake()
        val s = DevicesState(core, uiScope()); advanceUntilIdle()
        assertEquals(listOf("MacBook Air"), s.ui.value.joinable.map { it.model })
        assertNull(s.askToJoin("demo-iphone", "Ben"))
        assertEquals("This item no longer exists.", s.error.value)
        val r = assertNotNull(s.askToJoin("demo-mac", "Ben"))
        assertEquals("58", r.numberText)
        assertEquals(true, s.ui.value.busy)
        assertNull(s.askToJoin("demo-mac", "Ben"))
        assertNull(s.invite("demo-iphone", mine = false))
        assertEquals(r.id, core.outgoingJoinId)
        s.cancelJoinRequest(); advanceUntilIdle()
        assertNull(s.ui.value.outgoingJoin)
        assertEquals(false, s.ui.value.busy)
        assertNull(core.outgoingJoinId)
    }

    @Test
    fun askToJoinAnswers() = runTest {
        // Case: every answer a request can get (declined, busy, already a member, no answer,
        // failed), then joined.
        // Expected: each outcome lands in outgoingJoinAnswer with the Apple wording; Joined puts
        // this device in a shared group and drops the MacBook from the nearby list.
        val core = emptyFake()
        val s = DevicesState(core, uiScope()); advanceUntilIdle()
        val texts = mapOf(
            InviteOutcome.DECLINED to "MacBook Air said no this time",
            InviteOutcome.BUSY to "MacBook Air is answering someone else. Try again in a moment.",
            InviteOutcome.ALREADY_MEMBER to "You're already in this group",
            InviteOutcome.NO_ANSWER to "No answer from MacBook Air. Make sure FaveShare is open on it, then try again.",
            InviteOutcome.FAILED to "Couldn't join through MacBook Air. Try again.",
        )
        for ((o, text) in texts) {
            assertNotNull(s.askToJoin("demo-mac", null))
            core.simulateJoinAnswer(o); advanceUntilIdle()
            assertEquals(o, s.ui.value.outgoingJoinAnswer, "$o")
            assertEquals(text, DevicesState.joinOutcomeText(o, "MacBook Air"))
            assertEquals(false, s.ui.value.busy)
            s.cancelJoinRequest()
        }
        assertEquals(false, core.groupState().hasGroup)
        assertNotNull(s.askToJoin("demo-mac", "Ben"))
        core.simulateJoinAnswer(InviteOutcome.JOINED); advanceUntilIdle()
        assertEquals(InviteOutcome.JOINED, s.ui.value.outgoingJoinAnswer)
        assertEquals("You joined the shared group on MacBook Air", DevicesState.joinOutcomeText(InviteOutcome.JOINED, "MacBook Air"))
        assertEquals(true, s.ui.value.group?.hasGroup)
        assertEquals(true, s.ui.value.group?.inShared)
        assertEquals("Ben", s.ui.value.group?.myPersonName)
        assertEquals(emptyList(), s.ui.value.joinable)
    }

    @Test
    fun answerArrivingBeforeAskReturnsIsKept() = runTest {
        // Case: the fake answers Declined at once (inside askToJoin).
        // Expected: the holder still shows the request with its Declined answer.
        val core = emptyFake()
        core.demoJoinOutcome = InviteOutcome.DECLINED
        val s = DevicesState(core, uiScope()); advanceUntilIdle()
        val r = assertNotNull(s.askToJoin("demo-mac", null)); advanceUntilIdle()
        assertEquals(r, s.ui.value.outgoingJoin)
        assertEquals(InviteOutcome.DECLINED, s.ui.value.outgoingJoinAnswer)
    }

    @Test
    fun askToJoinNeedsTheNetwork() = runTest {
        // Case: Wi-Fi off, then ask.
        // Expected: no nearby devices and the network message.
        val core = emptyFake()
        core.setNetworkAllowed(false)
        val s = DevicesState(core, uiScope()); advanceUntilIdle()
        assertEquals(emptyList(), s.ui.value.joinable)
        assertNull(s.askToJoin("demo-mac", null))
        assertEquals("Sync waits for Wi-Fi. Nothing uses mobile data.", s.error.value)
    }

    @Test
    fun memberSideAcceptDeclineBusyMuteExpiry() = runTest {
        // Case (member's device, in a group): Anna asks; Ben asks while Anna's prompt shows;
        // decline Anna; Anna asks again within 10 minutes and after; let that one expire; Cy asks
        // and is accepted; answering a closed request.
        // Expected: Anna's request shows (holder incomingJoin, pendingJoinRequest); Ben is busy (no
        // prompt); declined → prompt gone; Anna muted (no prompt) until 10 minutes pass; the expired
        // prompt closes; accepting Cy adds person "Cy" as a teammate (shared group); a closed
        // request is "not found".
        var t = 1_800_000_000_000L
        val core = FakeCore("Studio PC", DeviceKind.WINDOWS, seed = false, now = { t })
        val s = DevicesState(core, uiScope()); advanceUntilIdle()
        core.simulateIncomingJoinRequest("Anna"); advanceUntilIdle()
        val anna = assertNotNull(s.ui.value.incomingJoin)
        assertEquals("Anna", anna.fromName)
        assertEquals("58", anna.numberText)
        assertEquals(anna, core.pendingJoinRequest())
        assertNull(core.receiveJoinRequest("Ben", DeviceKind.ANDROID))
        assertEquals(anna, s.ui.value.incomingJoin)
        s.answerJoinRequest(accept = false); advanceUntilIdle()
        assertNull(s.ui.value.incomingJoin)
        assertNull(core.receiveJoinRequest("Anna", DeviceKind.IPHONE))
        t += FakeCore.DECLINE_MUTE_MS - 1
        assertNull(core.receiveJoinRequest("Anna", DeviceKind.IPHONE))
        t += 2
        assertNotNull(core.receiveJoinRequest("Anna", DeviceKind.IPHONE)); advanceUntilIdle()
        assertNotNull(s.ui.value.incomingJoin)
        t += core.joinAnswerTimeoutMs
        assertNull(core.pendingJoinRequest()); advanceUntilIdle()
        assertNull(s.ui.value.incomingJoin)
        core.simulateIncomingJoinRequest("Cy", DeviceKind.ANDROID); advanceUntilIdle()
        val cy = assertNotNull(s.ui.value.incomingJoin)
        s.answerJoinRequest(accept = true); advanceUntilIdle()
        assertNull(s.ui.value.incomingJoin)
        val other = s.ui.value.people.single { !it.isMe }
        assertEquals("Cy", other.name)
        assertEquals(true, s.ui.value.group?.inShared)
        assertFailsWith<CoreError.NotFound> { core.answerJoinRequest(cy.id, true) }
    }

    @Test
    fun twoFakesAskAcceptAndRemoveAsAPerson() = runTest {
        // Case: Ben's phone (no group, linked to nothing) asks Wen's PC (in a group with Wen's
        // phone) to join; the PC shows the prompt and accepts; then the PC removes Ben.
        // Expected: the phone's request and the PC's prompt show the same number; after Accept the
        // phone hears JOINED and is in a shared group as "Ben" with Wen as a teammate; the PC lists
        // Ben as another person; removing Ben's person leaves the PC with only Wen's devices.
        val pc = FakeCore("Wen's PC", DeviceKind.WINDOWS, seed = false, now = TickClock())
        val wenPhone = FakeCore("Wen's Pixel", DeviceKind.ANDROID, seed = false, now = TickClock())
        FakeCore.link(pc, wenPhone)
        pc.setPersonName("Wen")
        val ben = emptyFake("Ben's Pixel")
        ben.joinTarget = pc
        val b = DevicesState(ben, uiScope())
        val w = DevicesState(pc, uiScope()); advanceUntilIdle()
        val r = assertNotNull(b.askToJoin("demo-mac", "Ben")); advanceUntilIdle()
        val prompt = assertNotNull(w.ui.value.incomingJoin)
        assertEquals("Ben", prompt.fromName)
        assertEquals(r.numberText, prompt.numberText)
        w.answerJoinRequest(accept = true); advanceUntilIdle()
        assertEquals(InviteOutcome.JOINED, b.ui.value.outgoingJoinAnswer)
        assertEquals("Ben", b.ui.value.group?.myPersonName)
        assertEquals(true, b.ui.value.group?.inShared)
        assertEquals("Wen", b.ui.value.people.single { !it.isMe }.name)
        val benPerson = w.ui.value.people.single { !it.isMe }
        assertEquals("Ben", benPerson.name)
        assertEquals(listOf("Ben's Pixel"), benPerson.devices.map { it.name })
        w.removePerson(benPerson.id); advanceUntilIdle()
        assertEquals(listOf("Wen's PC", "Wen's Pixel"), w.ui.value.group?.members?.map { it.name })
    }

    @Test
    fun twoFakesDeclineCancelAndTimeout() = runTest {
        // Case: the phone asks the PC; the PC declines; the phone asks again at once; then (after
        // the mute) asks and cancels; then asks and the PC's prompt times out.
        // Expected: DECLINED; the second ask is DECLINED without any prompt on the PC; cancel
        // removes the PC's prompt; the timeout tells the phone NO_ANSWER and closes the prompt.
        var t = 1_800_000_000_000L
        val pc = FakeCore("PC", DeviceKind.WINDOWS, seed = false, now = { t })
        val phone = FakeCore("Pixel", DeviceKind.ANDROID, seed = false, hasGroup = false, now = { t })
        phone.joinTarget = pc
        val p = DevicesState(phone, uiScope())
        val w = DevicesState(pc, uiScope()); advanceUntilIdle()
        p.askToJoin("demo-mac", "Ben"); advanceUntilIdle()
        w.answerJoinRequest(accept = false); advanceUntilIdle()
        assertEquals(InviteOutcome.DECLINED, p.ui.value.outgoingJoinAnswer)
        p.cancelJoinRequest()
        p.askToJoin("demo-mac", "Ben"); advanceUntilIdle()
        assertEquals(InviteOutcome.DECLINED, p.ui.value.outgoingJoinAnswer)
        assertNull(w.ui.value.incomingJoin)
        p.cancelJoinRequest()
        t += FakeCore.DECLINE_MUTE_MS
        p.askToJoin("demo-mac", "Ben"); advanceUntilIdle()
        assertNotNull(w.ui.value.incomingJoin)
        p.cancelJoinRequest(); advanceUntilIdle()
        assertNull(w.ui.value.incomingJoin)
        p.askToJoin("demo-mac", "Ben"); advanceUntilIdle()
        assertNotNull(w.ui.value.incomingJoin)
        t += pc.joinAnswerTimeoutMs
        pc.expireJoinRequests(); advanceUntilIdle()
        assertNull(w.ui.value.incomingJoin)
        assertEquals(InviteOutcome.NO_ANSWER, p.ui.value.outgoingJoinAnswer)
        assertEquals(false, phone.groupState().hasGroup)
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
        // Expected: the Apple defaults (1 day, 500 MB, phone downloads Always, …); then 7 and ["keepass.exe"] in both the
        // holder and the core; a storage report with the 500 MB cache limit in bytes.
        val core = emptyFake()
        val s = SettingsState(core, uiScope()); advanceUntilIdle()
        assertEquals(Settings(), s.settings.value)
        assertEquals(1, s.settings.value?.historyRetentionDays)
        assertEquals(-1, s.settings.value?.phoneAutoDownloadMB)
        s.update { it.copy(historyRetentionDays = 7, excludedApps = it.excludedApps + "keepass.exe") }; advanceUntilIdle()
        assertEquals(7, s.settings.value?.historyRetentionDays)
        assertEquals(listOf("keepass.exe"), core.settings().excludedApps)
        s.loadStorage(); advanceUntilIdle()
        assertEquals(500L * 1_048_576, s.storage.value?.historyCacheLimitBytes)
        assertEquals(listOf(1, 7, 30, 90, 0), SettingsState.retentionChoices)
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
class OnboardingStateTest {
    @Test
    fun createAGroupNeedsNoPassword() = runTest {
        // Case: Welcome → Create with person name "Ann" (no password to type).
        // Expected: DONE (created); the core has a group with person "Ann" and a random 32-character
        // internal password nobody sees.
        val core = emptyFake()
        val s = OnboardingState(core, uiScope())
        assertEquals(OnboardingState.Step.WELCOME, s.ui.value.step)
        s.startCreate()
        s.create("  Ann ")
        assertEquals(OnboardingState.Step.DONE, s.ui.value.step)
        assertEquals(true, s.ui.value.created)
        assertEquals(true, core.groupState().hasGroup)
        assertEquals("Ann", core.groupState().myPersonName)
        assertEquals(32, core.revealPassword()?.length)
        // A second create fails (already in a group) and stays on CREATE.
        s.startCreate(); s.create(null)
        assertEquals(OnboardingState.Step.CREATE, s.ui.value.step)
        assertEquals("This device is already in a sync group.", s.error.value)
    }

    @Test
    fun stepsAndBack() = runTest {
        // Case: each welcome choice, then back; "joined".
        // Expected: ADD_MINE / INVITE / ASK_TO_JOIN / CREATE, each back to WELCOME; joined → DONE.
        val s = OnboardingState(emptyFake(), uiScope())
        for ((go, step) in listOf<Pair<() -> Unit, OnboardingState.Step>>(
            s::startAddMine to OnboardingState.Step.ADD_MINE, s::startInvite to OnboardingState.Step.INVITE,
            s::startAskToJoin to OnboardingState.Step.ASK_TO_JOIN, s::startCreate to OnboardingState.Step.CREATE,
        )) {
            go(); assertEquals(step, s.ui.value.step)
            s.back(); assertEquals(OnboardingState.Step.WELCOME, s.ui.value.step)
        }
        s.joined()
        assertEquals(OnboardingState.Step.DONE, s.ui.value.step)
        assertEquals(false, s.ui.value.created)
    }

    @Test
    fun groupSecretIsRandomAndLong() {
        // Case: two random secrets, and one from a fixed generator.
        // Expected: 32 characters from the unambiguous alphabet; different each time; the fixed
        // generator gives 32 × the first letter.
        val a = GroupSecret.random(); val b = GroupSecret.random()
        assertEquals(32, a.length)
        assert(a != b)
        assert(a.all { it.isLetterOrDigit() && it !in "lIO01" })
        assertEquals("a".repeat(32), GroupSecret.random { 0 })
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
