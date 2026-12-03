package com.localpocket.shared

import com.localpocket.core.*
import com.localpocket.shared.fake.FakeCore
import com.localpocket.shared.state.HistoryState
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import java.io.File
import java.nio.file.Files
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** History → Favorites in [HistoryState]: Save to collection, the star turned off, Undo, selection mode, paywall. */
@OptIn(ExperimentalCoroutinesApi::class)
class HistoryFavoritesStateTest {
    private val tmp: File = Files.createTempDirectory("hist-fav").toFile()
    @AfterTest fun cleanUp() { tmp.deleteRecursively() }

    private fun TestScope.holder(core: FaveCore, canAdd: () -> Boolean = { true }) =
        HistoryState(core, uiScope(), canAdd = canAdd).also { advanceUntilIdle() }

    private fun file(name: String, bytes: Int = 10) = File(tmp, name).also { it.writeBytes(ByteArray(bytes) { 7 }) }.path

    private suspend fun clip(s: HistoryState, c: NewClip.Content) = assertNotNull(s.record(NewClip(c, null)))
    private fun HistoryState.clip(id: String) = ui.value.clips.first { it.id == id }
    private suspend fun FaveCore.inCollection(id: String?) = favorites(FavoriteQuery(collectionId = id, unsortedOnly = id == null))

    @Test
    fun singleSaveOfEachKindToAChosenCollection() = runTest {
        // Case: text, link, code, image, file and video clips, each saved alone with "Save to collection" into "Recipes" (Only me).
        // Expected: each toast "Saved to “Recipes”" (success); 6 favorites in Recipes; every clip starred, favoriteTeam false.
        val core = emptyFake()
        val s = holder(core)
        val recipes = core.createCollection("Recipes", null)
        val ids = listOf(
            clip(s, NewClip.Content.Text("Lemon cake")),
            clip(s, NewClip.Content.Link("https://cake.example")),
            clip(s, NewClip.Content.Code("val x = 1")),
            clip(s, NewClip.Content.ImageData(byteArrayOf(1, 2, 3), "image/png")),
            clip(s, NewClip.Content.File(file("list.pdf"), false)),
            clip(s, NewClip.Content.File(file("party.mp4"), false)),
        )
        advanceUntilIdle()
        for (id in ids) {
            val t = assertNotNull(s.saveToCollection(listOf(id), recipes, "Recipes"))
            assertEquals("Saved to “Recipes”", t.text)
            assertTrue(t.allSaved)
            assertEquals(HistoryState.Notice("Saved to “Recipes”", success = true), s.saveNotice.value)
        }
        advanceUntilIdle()
        assertEquals(6, core.inCollection(recipes).size)
        assertEquals(setOf(FavoriteKind.TEXT, FavoriteKind.LINK, FavoriteKind.CODE, FavoriteKind.IMAGE, FavoriteKind.FILE, FavoriteKind.VIDEO),
            core.inCollection(recipes).map { it.kind }.toSet())
        assertTrue(s.ui.value.clips.all { it.favorited && !it.favoriteTeam })
    }

    @Test
    fun batchSaveToUnsortedAndTeamCollection() = runTest {
        // Case: select 3 text clips (selection mode), save them to Unsorted; then save 2 new clips to the Team collection "Family".
        // Expected: "3 saved to “Unsorted”", selection mode left; then "2 saved to “Family”", those clips favoriteTeam true.
        val core = emptyFake()
        val s = holder(core)
        val family = core.createCollection("Family", null)
        core.setCollectionTeam(family, true)
        val a = clip(s, NewClip.Content.Text("a")); val b = clip(s, NewClip.Content.Text("b")); val c = clip(s, NewClip.Content.Text("c"))
        advanceUntilIdle()
        s.startSelection(a); s.toggleSelected(b); s.toggleSelected(c)
        assertEquals(setOf(a, b, c), s.ui.value.selected)
        assertEquals("3 selected", s.selectionTitle)
        assertEquals("3 saved to “Unsorted”", s.saveToCollection(s.ui.value.selected.toList(), null, null)?.text)
        assertFalse(s.ui.value.selecting); assertEquals(emptySet(), s.ui.value.selected)
        assertEquals(3, core.inCollection(null).size)
        val d = clip(s, NewClip.Content.Text("d")); val e = clip(s, NewClip.Content.Text("e"))
        advanceUntilIdle()
        val t = assertNotNull(s.saveToCollection(listOf(d, e), family, "Family"))
        assertEquals("2 saved to “Family”", t.text); assertTrue(t.allSaved)
        advanceUntilIdle()
        assertTrue(s.clip(d).favoriteTeam); assertTrue(s.clip(e).favoriteTeam); assertFalse(s.clip(a).favoriteTeam)
    }

    @Test
    fun alreadyFavoritedClipMovesAndAlreadyThereCounts() = runTest {
        // Case: star a clip (Unsorted), then "Save to collection" → "Work"; then save it to "Work" again.
        // Expected: "Saved to “Work”" both times; one favorite, now in Work, none left in Unsorted.
        val core = emptyFake()
        val s = holder(core)
        val work = core.createCollection("Work", null)
        val a = clip(s, NewClip.Content.Text("Agenda")); advanceUntilIdle()
        s.star(s.clip(a)); advanceUntilIdle()
        assertEquals(1, core.inCollection(null).size)
        assertEquals("Saved to “Work”", s.saveToCollection(listOf(a), work, "Work")?.text)
        assertEquals("Saved to “Work”", s.saveToCollection(listOf(a), work, "Work")?.text)
        assertEquals(0, core.inCollection(null).size)
        assertEquals(1, core.inCollection(work).size)
        assertEquals(1, core.counts().all)
    }

    @Test
    fun notDownloadedAndMissingClipsAreSkippedWithTheRightToast() = runTest {
        // Case: "Download automatically" Never on this phone; a picture copied on a linked Mac (not downloaded here), a name-only file (source missing) and a text, in
        // combinations: the picture alone; the name-only file alone; all three together.
        // Expected: "Download it first: it's still on MacBook Air." (warning); the SourceMissing message (warning);
        // "1 of 3 saved to “Unsorted”" (warning). canSaveToCollection is false only for the picture.
        val mac = FakeCore("MacBook Air", DeviceKind.MAC, seed = false, now = TickClock())
        val core = emptyFake(group = true)
        core.updateSettings(core.settings().copy(phoneAutoDownloadMB = 0)) // "Download automatically": Never
        FakeCore.link(mac, core)
        val s = holder(core)
        val pic = assertNotNull(mac.recordClip(NewClip(NewClip.Content.ImageData(byteArrayOf(9, 9), "image/png"), null)))
        val nameOnly = clip(s, NewClip.Content.File("/nowhere/x.pdf", true))
        val text = clip(s, NewClip.Content.Text("kept"))
        advanceUntilIdle()
        assertEquals(false, s.clip(pic).receivedFile?.downloaded)
        assertFalse(s.canSaveToCollection(s.clip(pic))); assertTrue(s.canSaveToCollection(s.clip(text)))
        val t1 = assertNotNull(s.saveToCollection(listOf(pic), null, null))
        assertEquals("Download it first: it's still on MacBook Air.", t1.text); assertFalse(t1.allSaved); assertTrue(t1.nothingSaved)
        assertEquals(false, s.saveNotice.value?.success)
        val t2 = assertNotNull(s.saveToCollection(listOf(nameOnly), null, null))
        assertEquals(CoreError.SourceMissing().message, t2.text); assertFalse(t2.allSaved)
        val t3 = assertNotNull(s.saveToCollection(listOf(pic, nameOnly, text), null, null))
        assertEquals("1 of 3 saved to “Unsorted”", t3.text); assertFalse(t3.allSaved); assertFalse(t3.nothingSaved)
        assertEquals(1, core.counts().all)
    }

    @Test
    fun unfavoriteOnlyMeIsImmediateAndUndoRestores() = runTest {
        // Case: star a clip (Only me), star it again (turn off), then Undo.
        // Expected: no confirmation; notice "Removed from Favorites" with Undo for the favorite; the star off and the
        // favorite in Recently Deleted; after Undo the star is on again and the favorite back.
        val core = emptyFake()
        val s = holder(core)
        val a = clip(s, NewClip.Content.Text("Soup")); advanceUntilIdle()
        s.star(s.clip(a)); advanceUntilIdle()
        assertTrue(s.clip(a).favorited)
        s.star(s.clip(a)); advanceUntilIdle()
        assertNull(s.teamConfirm.value)
        val n = assertNotNull(s.saveNotice.value)
        assertEquals("Removed from Favorites", n.text)
        val fav = assertNotNull(n.undoFavoriteId)
        assertFalse(s.clip(a).favorited)
        assertTrue(core.trash().any { it.id == fav })
        s.undo(fav); advanceUntilIdle()
        assertTrue(s.clip(a).favorited)
        assertFalse(core.trash().any { it.id == fav })
        assertNull(s.saveNotice.value)
    }

    @Test
    fun unfavoriteTeamAsksFirstCancelKeepsIt() = runTest {
        // Case: a clip saved to a Team collection; star off → Cancel; star off → "Remove for everyone".
        // Expected: teamConfirm holds the clip and nothing changes on Cancel; after confirm the star is off and
        // the notice says "Removed from Favorites"; the wording of the dialog is exact.
        val core = emptyFake()
        val s = holder(core)
        val fam = core.createCollection("Family", null); core.setCollectionTeam(fam, true)
        val a = clip(s, NewClip.Content.Text("Trip plan")); advanceUntilIdle()
        s.saveToCollection(listOf(a), fam, "Family"); advanceUntilIdle()
        assertTrue(s.clip(a).favoriteTeam)
        s.star(s.clip(a))
        assertEquals(a, s.teamConfirm.value?.id)
        s.cancelUnfavorite(); advanceUntilIdle()
        assertNull(s.teamConfirm.value)
        assertTrue(s.clip(a).favorited); assertEquals(1, core.inCollection(fam).size)
        assertEquals("Remove from Favorites for the team?", SaveClipsText.teamConfirmTitle)
        assertEquals("It's in a Team collection, so it leaves everyone's devices. You can restore it for 30 days.", SaveClipsText.teamConfirmMessage)
        assertEquals("Remove for everyone", SaveClipsText.teamConfirmButton)
        s.star(s.clip(a))
        assertNotNull(s.confirmUnfavorite()); advanceUntilIdle()
        assertFalse(s.clip(a).favorited)
        assertEquals("Removed from Favorites", s.saveNotice.value?.text)
        assertEquals(0, core.inCollection(fam).size)
    }

    @Test
    fun starFollowsADeleteAndRestoreInFavorites() = runTest {
        // Case: star a clip; delete its favorite from Favorites (core.delete emits only LibraryChanged); restore it.
        // Expected: the star turns off after the delete and on again after the restore, without a HistoryChanged.
        val core = emptyFake()
        val s = holder(core)
        val a = clip(s, NewClip.Content.Text("Note")); advanceUntilIdle()
        val fav = assertNotNull(s.save(a)).favoriteId; advanceUntilIdle()
        assertTrue(s.clip(a).favorited)
        core.delete(listOf(fav)); advanceUntilIdle()
        assertFalse(s.clip(a).favorited)
        core.restore(listOf(fav)); advanceUntilIdle()
        assertTrue(s.clip(a).favorited)
    }

    @Test
    fun paywallBlocksSavingButNotUnfavorite() = runTest {
        // Case: subscription locked: Save to collection, and the star on a non-favorite; then the star on a clip that
        // was saved before (unlocked holder).
        // Expected: nothing saved, paywallRequested true, null toast; the star off still removes the favorite.
        val core = emptyFake()
        val open = holder(core)
        val a = clip(open, NewClip.Content.Text("saved before")); val b = clip(open, NewClip.Content.Text("new"))
        advanceUntilIdle()
        open.star(open.clip(a)); advanceUntilIdle()
        val locked = holder(core, canAdd = { false })
        assertNull(locked.saveToCollection(listOf(b), null, null))
        assertTrue(locked.paywallRequested.value)
        locked.star(locked.clip(b))
        assertEquals(1, core.counts().all)
        locked.star(locked.clip(a)); advanceUntilIdle()
        assertEquals("Removed from Favorites", locked.saveNotice.value?.text)
        assertFalse(locked.clip(a).favorited)
        assertEquals(0, core.counts().all)
    }

    @Test
    fun selectionModeEnterToggleExit() = runTest {
        // Case: start selection on a clip, toggle a second, toggle the first off, remove the second clip, exit.
        // Expected: {a}, {a,b}, {b}; after the remove the selection is empty but still in selection mode; exit clears it.
        val core = emptyFake()
        val s = holder(core)
        val a = clip(s, NewClip.Content.Text("a")); val b = clip(s, NewClip.Content.Text("b")); advanceUntilIdle()
        assertFalse(s.ui.value.selecting)
        s.startSelection(a); assertTrue(s.ui.value.selecting); assertEquals(setOf(a), s.ui.value.selected)
        s.toggleSelected(b); assertEquals(setOf(a, b), s.ui.value.selected)
        s.toggleSelected(a); assertEquals(setOf(b), s.ui.value.selected)
        assertEquals("1 selected", s.selectionTitle)
        s.remove(listOf(b)); advanceUntilIdle()
        assertTrue(s.ui.value.selecting); assertEquals(emptySet(), s.ui.value.selected)
        assertNull(s.saveToCollection(emptyList(), null, null))
        s.exitSelection(); assertFalse(s.ui.value.selecting)
    }
}
