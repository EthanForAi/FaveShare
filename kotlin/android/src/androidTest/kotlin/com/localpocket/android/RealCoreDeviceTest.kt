package com.localpocket.android

import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Color
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import com.localpocket.android.platform.KeystoreCipher
import com.localpocket.android.platform.KeystoreSecretStore
import com.localpocket.android.platform.ThumbnailService
import com.localpocket.core.*
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File

/** The REAL Rust core inside the app process on the emulator. Every test uses its own data dir. */
@RunWith(AndroidJUnit4::class)
class RealCoreDeviceTest {
    @get:Rule val compose = createEmptyComposeRule()
    private val ctx = InstrumentationRegistry.getInstrumentation().targetContext

    private fun dir(name: String) = File(ctx.cacheDir, "rt-$name-${System.nanoTime()}").apply { mkdirs() }

    @Test fun keystoreSecretRoundTrip() {
        // Case: the Keystore-sealed store on the device: set, read back through a NEW store instance, delete.
        // Expected: the value survives a new instance (same Keystore key), the file is not the plaintext, delete removes it.
        val d = dir("sec")
        KeystoreSecretStore(d, KeystoreCipher("test.alias")).set("group.secret", "harbor-maple-71".toByteArray())
        val again = KeystoreSecretStore(d, KeystoreCipher("test.alias"))
        assertEquals("harbor-maple-71", String(again.get("group.secret")!!))
        assertFalse(String(d.listFiles()!!.first { it.name.endsWith(".sec") }.readBytes(), Charsets.ISO_8859_1).contains("harbor"))
        again.delete("group.secret"); assertNull(again.get("group.secret"))
    }

    @Test fun restartKeepsIdentityAndGroup() = runBlocking {
        // Case: start the core with Keystore secrets, create a group and a note, shut down, start again on the same folder.
        // Expected: same device id, still in the group, the note is still there.
        val d = dir("id"); val sec = File(d, "secrets")
        fun start() = RustFaveCore.start(File(d, "LocalPocket"), "Pixel", DeviceKind.ANDROID, KeystoreSecretStore(sec), RustFaveCore.Profile.PHONE,
            RustFaveCore.Options(networkAllowed = false, testMode = true))
        val a = start()
        val id = a.deviceId
        val secret = GroupSecret.random()
        a.createGroup(secret, "Wen")
        val note = a.createText("Door", "Code 4821", FavoriteKind.TEXT, null)
        a.shutdown()
        val b = start()
        assertEquals(id, b.deviceId)
        assertTrue(b.groupState().hasGroup); assertEquals("Wen", b.groupState().myPersonName)
        assertEquals("Code 4821", b.favorite(note).body)
        assertEquals(secret, b.revealPassword()) // the internal password survives in the Keystore store
        b.shutdown()
    }

    @Test fun createImportSearchAndThumbnail() = runBlocking {
        // Case: create a note, import a PNG and a text file, search, then run the thumbnail jobs.
        // Expected: search finds each by word; the import keeps the original name; a duplicate import reports "already in";
        // the image gets a thumbnail (JPEG) and the job list is then empty.
        val core = RustFaveCore.start(dir("lib"), "Pixel", DeviceKind.ANDROID, MemorySecretStore(), RustFaveCore.Profile.PHONE, RustFaveCore.Options(networkAllowed = false, testMode = true))
        core.createText("Lemon cake", "Zest two lemons", FavoriteKind.TEXT, null)
        val png = File(dir("in"), "beach.png").apply {
            val b = Bitmap.createBitmap(1200, 800, Bitmap.Config.ARGB_8888); b.eraseColor(Color.BLUE)
            outputStream().use { b.compress(Bitmap.CompressFormat.PNG, 100, it) }
        }
        val txt = File(dir("in2"), "packing list.txt").apply { writeText("towels") }
        val img = core.importFile(png.path, null, null)
        core.importFile(txt.path, null, null)
        assertEquals(listOf("Lemon cake"), core.favorites(FavoriteQuery("lemons")).map { it.title })
        assertEquals("packing list.txt", core.favorite(core.favorites(FavoriteQuery("packing")).single().id).filename)
        assertNotNull(core.importFile(png.path, null, null).alreadyIn)
        val made = ThumbnailService(core, CoroutineScope(Dispatchers.Default)).runOnce()
        assertTrue("thumbnails made: $made", made >= 1)
        assertNotNull(core.favorite(img.favoriteId).summary.thumbnailPath)
        assertTrue(core.node.thumbnailJobs(50u).none { it.favoriteId == img.favoriteId })
        core.shutdown()
    }

    @Test fun shareInIntentSavesThroughTheApp() {
        // Case: another app shares text (ACTION_SEND) and a file (ACTION_SEND with a FileProvider stream) to FaveShare.
        // Expected: the share card shows; Save stores the link as a LINK favorite and the file under its original name.
        val app = ctx.applicationContext as FaveApp
        app.shutdownForTests()
        app.options = LaunchOptions(freshData = true, unlocked = true, noClipboardCheck = true)
        val send = Intent(ctx, ShareActivity::class.java).setAction(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, "https://example.com/recipe")
        ActivityScenario.launch<ShareActivity>(send).use {
            compose.waitUntil(10_000) { compose.onAllNodesWithTag("share.save").fetchSemanticsNodes().isNotEmpty() }; compose.onNodeWithTag("share.save").tap()
            compose.waitUntil(10_000) { runBlocking { app.holder!!.core.favorites(FavoriteQuery()).any { it.kind == FavoriteKind.LINK } } }
        }
        val f = File(ctx.cacheDir, "share/t1/Menu card.pdf").apply { parentFile!!.mkdirs(); writeBytes(ByteArray(5000) { 7 }) }
        val uri = com.localpocket.android.platform.ShareOut.uri(ctx, f)
        val sendFile = Intent(ctx, ShareActivity::class.java).setAction(Intent.ACTION_SEND).setType("application/pdf").putExtra(Intent.EXTRA_STREAM, uri)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        ActivityScenario.launch<ShareActivity>(sendFile).use {
            compose.waitUntil(10_000) { compose.onAllNodesWithTag("share.save").fetchSemanticsNodes().isNotEmpty() }; compose.onNodeWithTag("share.save").tap()
            compose.waitUntil(10_000) { runBlocking { app.holder!!.core.favorites(FavoriteQuery()).any { it.title.startsWith("Menu card") } } }
        }
        val core = app.holder!!.core
        val fav = runBlocking { core.favorites(FavoriteQuery("Menu")).single() }
        assertEquals("Menu card.pdf", runBlocking { core.favorite(fav.id).filename })
        app.shutdownForTests()
        app.options = LaunchOptions()
    }
}
