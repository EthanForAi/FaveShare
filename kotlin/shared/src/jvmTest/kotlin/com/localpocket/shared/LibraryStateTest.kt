package com.localpocket.shared

import com.localpocket.core.*
import com.localpocket.shared.fake.FakeCore
import com.localpocket.shared.state.*
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import java.io.File
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** A clock that moves 1 s per reading, so "newest first" is deterministic. */
class TickClock(var t: Long = 1_800_000_000_000) : () -> Long {
    override fun invoke(): Long { t += 1000; return t }
}

fun emptyFake(name: String = "Pixel", kind: DeviceKind = DeviceKind.ANDROID, group: Boolean = false) =
    FakeCore(name, kind, seed = false, hasGroup = group, now = TickClock())

@OptIn(ExperimentalCoroutinesApi::class)
class FavoritesStateTest {
    private fun TestScope.holder(core: FaveCore, pageSize: Int = 100, canAdd: () -> Boolean = { true }) =
        FavoritesState(core, uiScope(), pageSize = pageSize, canAdd = canAdd).also { advanceUntilIdle() }

    @Test
    fun loadsTheSeededLibraryPinnedFirst() = runTest {
        // Case: a FakeCore with the sample library (6 favorites, "Wi-Fi at grandma's" pinned).
        // Expected: loaded with 6 items, the pinned one first, no further page; counts all = 6,
        // unsorted = 4.
        val core = FakeCore("Pixel", DeviceKind.ANDROID, now = TickClock())
        val s = holder(core)
        val ui = s.ui.value
        assertEquals(true, ui.loaded)
        assertEquals(6, ui.items.size)
        assertEquals("Wi-Fi at grandma's", ui.items[0].title)
        assertEquals(true, ui.items[0].pinned)
        assertEquals(false, ui.canLoadMore)
        assertEquals(6, ui.counts?.all)
        assertEquals(4, ui.counts?.unsorted)
    }

    @Test
    fun createdNotesAppearThroughTheLibraryEvent() = runTest {
        // Case: an empty library; create a note through the holder, then one directly in the core.
        // Expected: both appear (newest first) without calling reload by hand.
        val core = emptyFake()
        val s = holder(core)
        assertEquals(emptyList(), s.ui.value.items)
        val id = assertNotNull(s.createText(null, "Buy milk", FavoriteKind.TEXT))
        advanceUntilIdle()
        assertEquals(listOf(id), s.ui.value.items.map { it.id })
        val other = core.createText("Other", "x", FavoriteKind.TEXT, null)
        advanceUntilIdle()
        assertEquals(listOf(other, id), s.ui.value.items.map { it.id })
        assertEquals("Buy milk", s.ui.value.items[1].title)
    }

    @Test
    fun selectionFiltersByCollectionAndUnsorted() = runTest {
        // Case: two notes, one moved into "Recipes"; select the collection, then Unsorted, then All.
        // Expected: [recipe], [plain], both; a note created while Recipes is selected lands in Recipes.
        val core = emptyFake()
        val r = core.createCollection("Recipes", null)
        val a = core.createText(null, "plain", FavoriteKind.TEXT, null)
        val b = core.createText(null, "recipe", FavoriteKind.TEXT, r)
        val s = holder(core)
        s.select(Selection.Collection(r)); advanceUntilIdle()
        assertEquals(listOf(b), s.ui.value.items.map { it.id })
        val c = assertNotNull(s.createText(null, "cake", FavoriteKind.TEXT)); advanceUntilIdle()
        assertEquals(r, core.favorite(c).summary.collectionId)
        assertEquals(listOf(c, b), s.ui.value.items.map { it.id })
        s.select(Selection.Unsorted); advanceUntilIdle()
        assertEquals(listOf(a), s.ui.value.items.map { it.id })
        s.select(Selection.All); advanceUntilIdle()
        assertEquals(setOf(a, b, c), s.ui.value.items.map { it.id }.toSet())
    }

    @Test
    fun searchIsDebounced() = runTest {
        // Case: type "har", then "harbor" 100 ms later; check before and after the 250 ms debounce.
        // Expected: the list is unchanged at 200 ms after the last keystroke (1 core query so far
        // after loading) and shows only the harbor note after 250 ms, with one more query.
        val core = emptyFake()
        val h = core.createText(null, "Harbor walk", FavoriteKind.TEXT, null)
        core.createText(null, "Groceries", FavoriteKind.TEXT, null)
        val s = holder(core)
        val calls = core.favoritesCalls
        s.setSearch("har"); advanceTimeBy(100)
        s.setSearch("harbor"); advanceTimeBy(200); runCurrent()
        assertEquals(2, s.ui.value.items.size)
        assertEquals(calls, core.favoritesCalls)
        advanceTimeBy(60); runCurrent()
        assertEquals(listOf(h), s.ui.value.items.map { it.id })
        assertEquals("harbor", s.ui.value.search)
        assertEquals(calls + 1, core.favoritesCalls)
    }

    @Test
    fun kindFilterAndPaging() = runTest {
        // Case: 5 notes and 2 links with page size 3; load more twice; then filter links.
        // Expected: 3 items and canLoadMore; 6 and canLoadMore; 7 and not; LINKS shows the 2 links.
        val core = emptyFake()
        repeat(5) { core.createText(null, "note $it", FavoriteKind.TEXT, null) }
        repeat(2) { core.createText(null, "https://e.com/$it", FavoriteKind.LINK, null) }
        val s = holder(core, pageSize = 3)
        assertEquals(3, s.ui.value.items.size); assertEquals(true, s.ui.value.canLoadMore)
        s.loadMore(); advanceUntilIdle()
        assertEquals(6, s.ui.value.items.size); assertEquals(true, s.ui.value.canLoadMore)
        s.loadMore(); advanceUntilIdle()
        assertEquals(7, s.ui.value.items.size); assertEquals(false, s.ui.value.canLoadMore)
        s.setKind(KindFilter.LINKS); advanceUntilIdle()
        assertEquals(listOf(FavoriteKind.LINK, FavoriteKind.LINK), s.ui.value.items.map { it.kind })
    }

    @Test
    fun errorsAreWordedAndCleared() = runTest {
        // Case: create a blank note; then clear the error.
        // Expected: null id, error "Write something first."; null after clearError.
        val s = holder(emptyFake())
        assertNull(s.createText(null, "   ", FavoriteKind.TEXT))
        assertEquals("Write something first.", s.error.value)
        s.clearError()
        assertNull(s.error.value)
    }

    @Test
    fun importShowsTheAlreadyInNotice() = runTest {
        // Case: import the same 10-byte file twice into the library.
        // Expected: no notice after the first; "Already saved in “Unsorted”. Added here too." after the second.
        val f = File.createTempFile("lpf", ".pdf").apply { writeBytes(ByteArray(10)); deleteOnExit() }
        val s = holder(emptyFake())
        assertNotNull(s.importFile(f.path))
        assertNull(s.alreadyInNotice.value)
        assertEquals("Unsorted", s.importFile(f.path)?.alreadyIn)
        assertEquals("Already saved in “Unsorted”. Added here too.", s.alreadyInNotice.value)
        s.clearNotice()
        assertNull(s.alreadyInNotice.value)
    }

    @Test
    fun addingIsGatedBySubscription() = runTest {
        // Case: canAdd says no; try to create a note.
        // Expected: null, paywallRequested true, nothing created in the core; dismiss resets it.
        val core = emptyFake()
        val s = holder(core, canAdd = { false })
        assertNull(s.createText(null, "x", FavoriteKind.TEXT))
        assertEquals(true, s.paywallRequested.value)
        assertEquals(0, core.counts().all)
        s.dismissPaywall()
        assertEquals(false, s.paywallRequested.value)
    }

    @Test
    fun deletePinAndMoveGoThroughTheCore() = runTest {
        // Case: two notes; pin the older; move the newer into a collection; delete the older.
        // Expected: after pinning the older is first; after moving, the collection count is 1;
        // after deleting, the list has only the newer one and trash has the older.
        val core = emptyFake()
        val old = core.createText(null, "old", FavoriteKind.TEXT, null)
        val new = core.createText(null, "new", FavoriteKind.TEXT, null)
        val c = core.createCollection("C", null)
        val s = holder(core)
        s.setPinned(old, true); advanceUntilIdle()
        assertEquals(listOf(old, new), s.ui.value.items.map { it.id })
        s.move(listOf(new), c); advanceUntilIdle()
        assertEquals(mapOf(c to 1), s.ui.value.counts?.byCollection)
        s.delete(listOf(old)); advanceUntilIdle()
        assertEquals(listOf(new), s.ui.value.items.map { it.id })
        assertEquals(listOf(old), core.trash().map { it.id })
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
class CollectionsStateTest {
    @Test
    fun treesSplitOnlyMeAndTeam() = runTest {
        // Case: "Recipes" (Team) with child "Cakes", "Trips" (Only me) with child "Lisbon"; then
        // share Trips with the team.
        // Expected: onlyMe = Trips(0), Lisbon(1); team = Recipes(0), Cakes(1); after sharing, onlyMe is
        // empty and team lists Recipes, Cakes, Trips, Lisbon with depths 0,1,0,1.
        val core = emptyFake()
        val r = core.createCollection("Recipes", null)
        core.createCollection("Cakes", r)
        core.setCollectionTeam(r, true)
        val t = core.createCollection("Trips", null)
        core.createCollection("Lisbon", t)
        val s = CollectionsState(core, uiScope()); advanceUntilIdle()
        assertEquals(listOf("Trips" to 0, "Lisbon" to 1), s.ui.value.onlyMe.map { it.info.name to it.depth })
        assertEquals(listOf("Recipes" to 0, "Cakes" to 1), s.ui.value.team.map { it.info.name to it.depth })
        s.setTeam(t, true); advanceUntilIdle()
        assertEquals(emptyList(), s.ui.value.onlyMe)
        assertEquals(listOf("Recipes" to 0, "Cakes" to 1, "Trips" to 0, "Lisbon" to 1), s.ui.value.team.map { it.info.name to it.depth })
    }

    @Test
    fun createRenameDeleteAndErrors() = runTest {
        // Case: create "Books", rename it "Reading", create a blank-named one, delete Reading.
        // Expected: [Books] → [Reading]; error "Give the collection a name."; then no collections.
        val core = emptyFake()
        val s = CollectionsState(core, uiScope()); advanceUntilIdle()
        s.create("Books"); advanceUntilIdle()
        assertEquals(listOf("Books"), s.ui.value.all.map { it.name })
        val id = s.ui.value.all[0].id
        s.rename(id, "Reading"); advanceUntilIdle()
        assertEquals(listOf("Reading"), s.ui.value.all.map { it.name })
        s.create("  "); advanceUntilIdle()
        assertEquals("Give the collection a name.", s.error.value)
        s.delete(id, deleteContents = false); advanceUntilIdle()
        assertEquals(emptyList(), s.ui.value.all)
    }

    @Test
    fun orphanChildrenBecomeRoots() {
        // Case: tree() over a child whose parent is not in the list.
        // Expected: the child is a root (depth 0).
        val n = CollectionsState.tree(listOf(CollectionInfo("c", "Child", "missing", 0, 0)))
        assertEquals(listOf("c" to 0), n.map { it.info.id to it.depth })
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
class FavoriteDetailStateTest {
    @Test
    fun editsShowInTheDetail() = runTest {
        // Case: a note; rename, edit body and notes, set tags, pin.
        // Expected: the detail shows each change; tags cleaned and sorted ("a", "b").
        val core = emptyFake()
        val id = core.createText(null, "body", FavoriteKind.TEXT, null)
        val s = FavoriteDetailState(core, uiScope(), id); advanceUntilIdle()
        assertEquals("body", s.ui.value.detail?.body)
        s.rename("Title"); s.editBody("new body"); s.editNotes("n"); s.setTags(listOf("#b", "a", "a")); s.setPinned(true)
        advanceUntilIdle()
        val d = assertNotNull(s.ui.value.detail)
        assertEquals("Title", d.summary.title)
        assertEquals("new body", d.body)
        assertEquals("n", d.notes)
        assertEquals(listOf("a", "b"), d.tags)
        assertEquals(true, d.summary.pinned)
    }

    @Test
    fun deletedFavoriteIsGoneAndBlankBodyIsRefused() = runTest {
        // Case: edit a link's body to blank; then purge the favorite.
        // Expected: error "Add a link first." and the body unchanged; after purge, gone = true, detail null.
        val core = emptyFake()
        val id = core.createText(null, "https://e.com", FavoriteKind.LINK, null)
        val s = FavoriteDetailState(core, uiScope(), id); advanceUntilIdle()
        s.editBody(" "); advanceUntilIdle()
        assertEquals("Add a link first.", s.error.value)
        assertEquals("https://e.com", s.ui.value.detail?.body)
        core.delete(listOf(id)); core.purge(listOf(id)); advanceUntilIdle()
        assertEquals(true, s.ui.value.gone)
        assertNull(s.ui.value.detail)
    }

    @Test
    fun conflictCardResolves() = runTest {
        // Case: a simulated body conflict with "other text" from "Ann's Mac"; resolve with B.
        // Expected: the card shows field "body" and both texts; after B the body is "other text"
        // and there is no conflict.
        val core = emptyFake()
        val id = core.createText(null, "mine", FavoriteKind.TEXT, null)
        core.simulateConflict(id, "Ann's Mac", "other text")
        val s = FavoriteDetailState(core, uiScope(), id); advanceUntilIdle()
        val c = assertNotNull(s.ui.value.detail?.conflict)
        assertEquals("body", c.field)
        assertEquals("mine", c.a.text)
        assertEquals("other text", c.b.text)
        assertEquals("Ann's Mac", c.b.deviceName)
        s.resolveConflict(ConflictChoice.B); advanceUntilIdle()
        assertEquals("other text", s.ui.value.detail?.body)
        assertNull(s.ui.value.detail?.conflict)
    }

    @Test
    fun downloadProgressFollowsTransferEvents() = runTest {
        // Case: a phone fake with "Download automatically" set to 20 MB receives a 50 MB file from a
        // linked desktop, then downloads it.
        // Expected: the item arrives REMOTE ("Downloads when opened" here); download() returns REMOTE
        // and afterwards the detail is LOCAL with no progress.
        val mac = FakeCore("Mac", DeviceKind.MAC, seed = false, hasGroup = true, now = TickClock())
        val phone = FakeCore("Phone", DeviceKind.ANDROID, seed = false, hasGroup = true, now = TickClock())
        FakeCore.link(mac, phone)
        phone.updateSettings(phone.settings().copy(phoneAutoDownloadMB = 20))
        val f = File.createTempFile("big", ".mov").apply { deleteOnExit() }
        java.io.RandomAccessFile(f, "rw").use { it.setLength(50L * 1_048_576) }
        val id = mac.importFile(f.path, null, null).favoriteId
        val s = FavoriteDetailState(phone, uiScope(), id); advanceUntilIdle()
        assertEquals(AssetLocalState.REMOTE, s.ui.value.detail?.summary?.localState)
        assertEquals(DeliveryCode.DOWNLOADS_WHEN_OPENED, s.ui.value.detail?.deliveries?.first()?.code)
        assertEquals(AssetLocalState.REMOTE, s.download())
        advanceUntilIdle()
        assertEquals(AssetLocalState.LOCAL, s.ui.value.detail?.summary?.localState)
        assertNull(s.ui.value.progress)
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
class TrashStateTest {
    @Test
    fun restorePurgeAndEmpty() = runTest {
        // Case: delete three notes; restore one; purge one; empty the rest.
        // Expected: 3 items with 30 days left; 2; 1; 0 — and the restored one is back in the library.
        val core = emptyFake()
        val ids = (1..3).map { core.createText(null, "n$it", FavoriteKind.TEXT, null) }
        core.delete(ids)
        val s = TrashState(core, uiScope()); advanceUntilIdle()
        assertEquals(3, s.items.value.size)
        assertEquals(listOf(30, 30, 30), s.items.value.map { it.daysLeft })
        s.restore(listOf(ids[0])); advanceUntilIdle()
        assertEquals(2, s.items.value.size)
        s.purge(listOf(ids[1])); advanceUntilIdle()
        assertEquals(listOf(ids[2]), s.items.value.map { it.id })
        s.empty(); advanceUntilIdle()
        assertEquals(emptyList(), s.items.value)
        assertEquals(listOf(ids[0]), core.favorites(FavoriteQuery()).map { it.id })
    }
}

/** Two linked fakes: the FakeCore sync simulation the state-holder tests rely on. */
class FakeCoreTest {
    @Test
    fun linkedFakesSyncAndQueueOffline() = kotlinx.coroutines.runBlocking {
        // Case: link a Mac and a phone fake (both in a group); create on the Mac; then turn the
        // phone's network off, create again, turn it on.
        // Expected: the first note is on the phone at once, SYNCED on the Mac; the second waits
        // (WAITING on the Mac, absent on the phone) and arrives when the network is back.
        val mac = FakeCore("Mac", DeviceKind.MAC, seed = false, now = TickClock())
        val phone = FakeCore("Phone", DeviceKind.ANDROID, seed = false, now = TickClock())
        FakeCore.link(mac, phone)
        val a = mac.createText(null, "one", FavoriteKind.TEXT, null)
        assertEquals(listOf(a), phone.favorites(FavoriteQuery()).map { it.id })
        assertEquals(DeliveryState.SYNCED, mac.favorite(a).summary.delivery)
        phone.setNetworkAllowed(false)
        val b = mac.createText(null, "two", FavoriteKind.TEXT, null)
        assertEquals(DeliveryState.WAITING, mac.favorite(b).summary.delivery)
        assertTrue(phone.favorites(FavoriteQuery()).none { it.id == b })
        assertEquals(SyncPhase.WAITING_FOR_WIFI, phone.syncStatus().phase)
        phone.setNetworkAllowed(true)
        assertEquals(setOf(a, b), phone.favorites(FavoriteQuery()).map { it.id }.toSet())
        assertEquals(DeliveryState.SYNCED, mac.favorite(b).summary.delivery)
    }

    @Test
    fun defaultTitlesAndTagsFollowTheCoreRules() {
        // Case: a long first line, a short one after blank lines, and messy tags.
        // Expected: cut at a word boundary with "…" within 40 characters; the first non-empty
        // line; tags trimmed, "#" dropped, de-duplicated, sorted.
        assertEquals("The quick brown fox jumps over the lazy…", FakeCore.defaultTitle("The quick brown fox jumps over the lazy dog again"))
        assertEquals("Second", FakeCore.defaultTitle("\n\n  Second  \nthird"))
        assertEquals(listOf("a", "b"), FakeCore.cleanTags(listOf(" #b ", "a", "", "#", "a")))
        assertEquals("Device", FakeCore.sanitizedName("\u0007 "))
    }
}

/**
 * A scope for state holders on the test's scheduler (so advanceUntilIdle runs their work) that
 * is not a child of the test (so their endless event collectors do not keep runTest waiting).
 */
fun TestScope.uiScope(): kotlinx.coroutines.CoroutineScope =
    kotlinx.coroutines.CoroutineScope(kotlinx.coroutines.test.StandardTestDispatcher(testScheduler))
