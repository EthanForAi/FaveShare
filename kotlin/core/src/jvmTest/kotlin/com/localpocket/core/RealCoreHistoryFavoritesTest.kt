package com.localpocket.core

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.mapNotNull
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import java.io.File
import java.nio.file.Files
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** History → Favorites (saveClips, unfavoriteClip, favoriteTeam) through RustFaveCore with REAL Rust cores (temp folders, testMode). */
class RealCoreHistoryFavoritesTest {
    private val dirs = ArrayList<File>()
    private val cores = ArrayList<RustFaveCore>()

    private fun tempDir(name: String): File = Files.createTempDirectory("lp-histfav-$name-").toFile().also { dirs.add(it) }

    private fun start(name: String, kind: DeviceKind): RustFaveCore {
        val profile = if (kind == DeviceKind.ANDROID) RustFaveCore.Profile.PHONE else RustFaveCore.Profile.DESKTOP
        return RustFaveCore.start(tempDir(name), name, kind, MemorySecretStore(), profile, RustFaveCore.Options(networkAllowed = true, testMode = true))
            .also { cores.add(it) }
    }

    @AfterTest
    fun tearDown() = runBlocking {
        for (c in cores) runCatching { c.shutdown() }
        dirs.forEach { it.deleteRecursively() }
    }

    private suspend fun waitUntil(what: String, seconds: Long = 20, check: suspend () -> Boolean) {
        val deadline = System.currentTimeMillis() + seconds * 1000
        while (!check()) {
            if (System.currentTimeMillis() > deadline) throw AssertionError("timed out waiting for $what")
            delay(50)
        }
    }

    private suspend fun peerOf(c: RustFaveCore): PeerEndpoint {
        val info = assertNotNull(c.discoveryInfo())
        val t = info.txt
        return PeerEndpoint("127.0.0.1", info.port, t["n"] ?: "", DeviceKind.entries.firstOrNull { it.wireName == t["k"] } ?: DeviceKind.OTHER,
            t["c"], t["g"], info.instanceName, t["i"] == "1", t["s"], t["j"] == "1")
    }

    private suspend fun <T : Any> RustFaveCore.next(seconds: Long = 20, start: suspend () -> Unit, pick: suspend (CoreEvent) -> T?): T = coroutineScope {
        val got = async(Dispatchers.Default) { withTimeout(seconds * 1000) { events().mapNotNull(pick).first() } }
        delay(200)
        start()
        got.await()
    }

    /** A Windows core in its own group with an Only me "Recipes" and a Team "Family" collection. */
    private suspend fun solo(): Triple<RustFaveCore, String, String> {
        val pc = start("Ann's PC", DeviceKind.WINDOWS)
        pc.createGroup(GroupSecret.random(), "Ann")
        val recipes = pc.createCollection("Recipes", null)
        val family = pc.createCollection("Family", null)
        pc.setCollectionTeam(family, true)
        return Triple(pc, recipes, family)
    }

    private suspend fun RustFaveCore.clip(id: String) = history("").single { it.id == id }
    private suspend fun RustFaveCore.inCollection(id: String) = favorites(FavoriteQuery(collectionId = id))

    @Test
    fun saveClipsIntoOnlyMeAndTeamCollectionsThenMoveAndAlreadyThere() = runBlocking {
        // Case: 3 text clips saved to "Recipes" (Only me) in one call; one of them saved to "Family" (Team); the same
        // clip saved to "Family" again; a clip removed from History meanwhile.
        // Expected: SaveClipsResult(saved=3, 3 favorite ids); then moved=1; then alreadyThere=1; the removed clip counts
        // as not saved. History: favorited for all 3, favoriteTeam true only for the moved one; Recipes holds 2, Family 1.
        val (pc, recipes, family) = solo()
        val a = assertNotNull(pc.recordClip(NewClip(NewClip.Content.Text("Lemon cake"), null)))
        val b = assertNotNull(pc.recordClip(NewClip(NewClip.Content.Link("https://cake.example"), null)))
        val c = assertNotNull(pc.recordClip(NewClip(NewClip.Content.Code("val x = 1"), null)))
        val r1 = pc.saveClips(listOf(a, b, c), recipes)
        assertEquals(3, r1.saved); assertEquals(0, r1.moved); assertEquals(0, r1.notSaved); assertEquals(3, r1.favoriteIds.size)
        assertEquals("3 saved to “Recipes”", SaveClipsText.toast(r1, "Recipes").text)
        val r2 = pc.saveClips(listOf(a), family)
        assertEquals(SaveClipsResult(moved = 1, favoriteIds = listOf(r1.favoriteIds[0])), r2)
        val r3 = pc.saveClips(listOf(a), family)
        assertEquals(SaveClipsResult(alreadyThere = 1, favoriteIds = listOf(r1.favoriteIds[0])), r3)
        val removed = assertNotNull(pc.recordClip(NewClip(NewClip.Content.Text("removed meanwhile"), null)))
        pc.removeClips(listOf(removed))
        val r4 = pc.saveClips(listOf(removed), null)
        assertEquals(0, r4.inCollection); assertEquals(1, r4.notSaved)
        assertTrue(pc.clip(a).favorited); assertTrue(pc.clip(a).favoriteTeam)
        assertTrue(pc.clip(b).favorited); assertFalse(pc.clip(b).favoriteTeam)
        assertTrue(pc.clip(c).favorited); assertFalse(pc.clip(c).favoriteTeam)
        assertEquals(2, pc.inCollection(recipes).size)
        assertEquals(1, pc.inCollection(family).size)
    }

    @Test
    fun saveClipsOfAFileAndAMissingFileToUnsorted() = runBlocking {
        // Case: an image file clip and a file clip whose file was deleted before saving, saved together to Unsorted.
        // Expected: inCollection 1, missing 1 ("1 of 2 saved to “Unsorted”"); the saved favorite is an IMAGE.
        val (pc, _, _) = solo()
        val dir = tempDir("src")
        val pic = File(dir, "Beach.png").apply { writeBytes(ByteArray(3000) { (it % 251).toByte() }) }
        val gone = File(dir, "gone.pdf").apply { writeBytes(ByteArray(100)) }
        val p = assertNotNull(pc.recordClip(NewClip(NewClip.Content.File(pic.path, false), null)))
        val g = assertNotNull(pc.recordClip(NewClip(NewClip.Content.File(gone.path, false), null)))
        gone.delete()
        val r = pc.saveClips(listOf(p, g), null)
        assertEquals(1, r.inCollection); assertEquals(1, r.missing)
        assertEquals("1 of 2 saved to “Unsorted”", SaveClipsText.toast(r, null).text)
        assertEquals(FavoriteKind.IMAGE, pc.favorite(r.favoriteIds.single()).summary.kind)
    }

    @Test
    fun unfavoriteThenRestoreFollowsTheStar() = runBlocking {
        // Case: save a clip to "Family" (Team), unfavoriteClip it, restore the returned id; unfavoriteClip a clip that is
        // not a favorite.
        // Expected: unfavoriteClip returns the favorite id, the clip shows favorited=false, favoriteTeam=false and the
        // favorite is in trash; after restore favorited and favoriteTeam are true again; null for the non-favorite.
        val (pc, _, family) = solo()
        val a = assertNotNull(pc.recordClip(NewClip(NewClip.Content.Text("Trip plan"), null)))
        val plain = assertNotNull(pc.recordClip(NewClip(NewClip.Content.Text("plain"), null)))
        val fav = pc.saveClips(listOf(a), family).favoriteIds.single()
        assertTrue(pc.clip(a).favoriteTeam)
        assertEquals(fav, pc.unfavoriteClip(a))
        assertFalse(pc.clip(a).favorited); assertFalse(pc.clip(a).favoriteTeam)
        assertTrue(pc.trash().any { it.id == fav })
        pc.restore(listOf(fav))
        assertTrue(pc.clip(a).favorited); assertTrue(pc.clip(a).favoriteTeam)
        assertNull(pc.unfavoriteClip(plain))
        // A favorite deleted in Favorites turns the star off too.
        pc.delete(listOf(fav))
        assertFalse(pc.clip(a).favorited)
    }

    @Test
    fun aClipSentWithSendToIsSavedToACollection() = runBlocking {
        // Case: Ann's Pixel sends a picture and a note to Ann's PC; the PC saves both to "Recipes" in one call.
        // Expected: saved=2, nothing skipped (a sent file is already here); both History entries favorited; Recipes
        // holds an IMAGE "Dish.jpg" and a TEXT.
        val pc = start("Ann's PC", DeviceKind.WINDOWS)
        val phone = start("Ann's Pixel", DeviceKind.ANDROID)
        pc.createGroup(GroupSecret.random(), "Ann")
        pc.peersChanged(listOf(peerOf(phone)))
        waitUntil("phone nearby") { pc.nearbyDevices().isNotEmpty() }
        val near = pc.nearbyDevices().single()
        val got = phone.next(start = { pc.invite(near.id, mine = true) }) { (it as? CoreEvent.InviteReceived) }
        phone.answerInvite(got.invite.id, true, null)
        phone.peersChanged(listOf(peerOf(pc)))
        waitUntil("both online") { pc.syncStatus().onlinePeers == 1 && phone.syncStatus().onlinePeers == 1 }
        pc.peersChanged(listOf(peerOf(phone)))
        val recipes = pc.createCollection("Recipes", null)
        val pic = File(tempDir("src"), "Dish.jpg").apply { writeBytes(ByteArray(20_000) { (it % 251).toByte() }) }
        val arrival = pc.next(start = {
            phone.sendItems(pc.deviceId, listOf(SendItem(FavoriteKind.IMAGE, name = "Dish.jpg", mime = "image/jpeg", path = pic.path),
                SendItem(FavoriteKind.TEXT, text = "Bake 40 min")))
        }) { it as? CoreEvent.SentItemsArrived }
        val r = pc.saveClips(arrival.clipIds, recipes)
        assertEquals(2, r.saved); assertEquals(0, r.notSaved)
        assertTrue(arrival.clipIds.all { id -> pc.clip(id).favorited })
        val inRecipes = pc.inCollection(recipes)
        assertEquals(setOf(FavoriteKind.IMAGE, FavoriteKind.TEXT), inRecipes.map { it.summary().kind }.toSet())
        assertTrue(inRecipes.any { it.title == "Dish.jpg" })
    }

    @Test
    fun saveToADeletedCollectionThrows() = runBlocking {
        // Case: a collection is deleted, then a clip is saved into it.
        // Expected: a CoreError (the only case saveClips throws); the clip stays not favorited.
        val (pc, recipes, _) = solo()
        val a = assertNotNull(pc.recordClip(NewClip(NewClip.Content.Text("x"), null)))
        pc.deleteCollection(recipes, false)
        assertFailsWith<CoreError> { pc.saveClips(listOf(a), recipes) }
        assertFalse(pc.clip(a).favorited)
    }

    private fun FavoriteSummary.summary() = this
}
