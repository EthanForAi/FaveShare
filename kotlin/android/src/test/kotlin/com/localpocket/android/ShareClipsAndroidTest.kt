package com.localpocket.android

import android.content.ClipData
import android.content.Intent
import android.net.Uri
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createComposeRule
import com.localpocket.android.platform.ShareOut
import com.localpocket.android.ui.shareClips
import com.localpocket.core.*
import com.localpocket.shared.fake.FakeCore
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File
import java.nio.file.Files

/**
 * Share out of History and Favorites on Android (Robolectric, FakeCore): long-press → Share in
 * the selection bar (one clip or several, list order), files under their names, nothing to share
 * explained, the Favorites row menu, and the ACTION_SEND / ACTION_SEND_MULTIPLE intent itself.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ShareClipsAndroidTest {
    @get:Rule val rule = createComposeRule()

    private fun seed(core: FakeCore) = runBlocking {
        core.recordClip(NewClip(NewClip.Content.Text("Dentist Tuesday 9:00"), null))
        core.recordClip(NewClip(NewClip.Content.Link("https://school.example/menu"), null))
        core.recordClip(NewClip(NewClip.Content.Code("git pull"), null))
    }

    private fun row(text: String): SemanticsNodeInteraction {
        rule.onNodeWithTag("history.list").performScrollToNode(hasTestTag("history.row.$text"))
        return rule.onNodeWithTag("history.row.$text")
    }

    private fun openHistory(h: Harness, last: String = "git pull") {
        rule.waitUntil(5000) { h.model.started }
        rule.onNodeWithTag("tab.history").tap()
        rule.waitText(last)
    }

    private fun hc(id: String, kind: FavoriteKind, text: String, from: String? = null, received: ReceivedFile? = null) =
        HistoryClip(id, kind, text, null, 1_000, 6, "", pinned = false, sourceMissing = false, favorited = false, fromDevice = from, receivedFile = received)

    // MARK: History

    @Test fun longPressOneTextThenShareSendsExactlyThatText() {
        // Case: long-press "Dentist Tuesday 9:00", tap Share.
        // Expected: one share with text "Dentist Tuesday 9:00" and no files; selection mode ends.
        val core = FakeCore("Pixel 9", DeviceKind.ANDROID); seed(core)
        val h = rule.launch(core); openHistory(h)
        row("Dentist Tuesday 9:00").performTouchInput { longClick() }
        rule.waitText("1 selected")
        rule.onNodeWithTag("history.share").assertIsEnabled().tap()
        rule.waitUntil(5000) { h.platform.sharedMany.isNotEmpty() }
        assertEquals(listOf<Pair<String?, List<String?>>>("Dentist Tuesday 9:00" to emptyList()), h.platform.sharedMany)
        rule.waitUntil(5000) { h.model.historySelection == null }
    }

    @Test fun severalTextsGoAsOneTextInListOrder() {
        // Case: select all three (code, link, text: newest first) and Share.
        // Expected: one text "git pull\n\nhttps://school.example/menu\n\nDentist Tuesday 9:00", no files.
        val core = FakeCore("Pixel 9", DeviceKind.ANDROID); seed(core)
        val h = rule.launch(core); openHistory(h)
        row("git pull").performTouchInput { longClick() }
        rule.waitText("1 selected")
        row("Dentist Tuesday 9:00").performTouchInput { click() }
        row("https://school.example/menu").performTouchInput { click() }
        rule.waitText("3 selected")
        rule.onNodeWithTag("history.share").tap()
        rule.waitUntil(5000) { h.platform.sharedMany.isNotEmpty() }
        assertEquals("git pull\n\nhttps://school.example/menu\n\nDentist Tuesday 9:00", h.platform.sharedMany.single().first)
        assertEquals(emptyList<String?>(), h.platform.sharedMany.single().second)
    }

    @Test fun anImageCopiedHereGoesAsAFileWithTheText() {
        // Case: an image copied on this phone (a file "Beach.png") plus the text; both selected, Share.
        // Expected: text "Dentist Tuesday 9:00" and one file named "Beach.png".
        val core = FakeCore("Pixel 9", DeviceKind.ANDROID, seed = false)
        val png = File(Files.createTempDirectory("share").toFile(), "Beach.png").apply { writeBytes(byteArrayOf(1, 2, 3)) }
        runBlocking {
            core.recordClip(NewClip(NewClip.Content.Text("Dentist Tuesday 9:00"), null))
            core.recordClip(NewClip(NewClip.Content.File(png.path, nameOnly = false), null))
        }
        val h = rule.launch(core); openHistory(h, "Dentist Tuesday 9:00")
        val image = runBlocking { core.history("") }.first { !it.kind.isTextual }
        row(image.text).performTouchInput { longClick() }
        rule.waitText("1 selected")
        row("Dentist Tuesday 9:00").performTouchInput { click() }
        rule.waitText("2 selected")
        rule.onNodeWithTag("history.share").tap()
        rule.waitUntil(5000) { h.platform.sharedMany.isNotEmpty() }
        assertEquals("Dentist Tuesday 9:00", h.platform.sharedMany.single().first)
        assertEquals(listOf<String?>("Beach.png"), h.platform.sharedMany.single().second)
    }

    @Test fun aFileStillOnAnotherDeviceIsExplainedNotShared() {
        // Case: shareClips with only a video still on "Studio Mac" (not downloaded).
        // Expected: false, nothing shared, toast "Download it first: it's still on Studio Mac."
        val core = FakeCore("Pixel 9", DeviceKind.ANDROID, seed = false)
        val h = rule.launch(core)
        val away = hc("v", FavoriteKind.VIDEO, "Clip.mov", "Studio Mac", ReceivedFile(requested = false, downloaded = false, expiresAtMs = 9_000))
        val ok = runBlocking { shareClips(h.model, h.platform, listOf(away)) }
        assertFalse(ok)
        assertTrue(h.platform.sharedMany.isEmpty())
        rule.waitToast("Download it first: it's still on Studio Mac.")
    }

    @Test fun aFileWhoseCopyIsGoneSaysSo() {
        // Case: shareClips with an image the core can't give (ClipContent.Unavailable: unknown here).
        // Expected: false, nothing shared, toast "This copy is no longer available. Star clips you want to keep."
        val core = FakeCore("Pixel 9", DeviceKind.ANDROID, seed = false)
        val h = rule.launch(core)
        val gone = hc("missing-id", FavoriteKind.IMAGE, "Photo.png")
        val ok = runBlocking { shareClips(h.model, h.platform, listOf(gone)) }
        assertFalse(ok)
        assertTrue(h.platform.sharedMany.isEmpty())
        rule.waitToast("This copy is no longer available. Star clips you want to keep.")
    }

    // MARK: Favorites

    private fun openFavorites(h: Harness) {
        rule.waitUntil(5000) { h.model.started }
        rule.waitUntil(5000) { rule.onAllNodesWithTag("tab.favorites").fetchSemanticsNodes().isNotEmpty() }
        rule.onNodeWithTag("tab.favorites").tap()
        rule.waitUntil(5000) { rule.onAllNodesWithTag("favorites.list").fetchSemanticsNodes().isNotEmpty() }
        rule.waitText("Lemon cake recipe")
    }

    /** Scrolls the Favorites list to the row titled [title] (rows below the fold aren't composed). */
    private fun favRow(title: String): SemanticsNodeInteraction {
        rule.onNodeWithTag("favorites.list").performScrollToNode(hasTestTag("favorite.row.$title"))
        return rule.onNodeWithTag("favorite.row.$title")
    }

    @Test fun favoriteRowLongPressShareSendsTheText() {
        // Case: Favorites, long-press "School pickup" (text), Share; then "Lemon cake recipe" (link).
        // Expected: shareText("Tuesdays 15:30, gate B"), then shareText("https://example.com/lemon-cake").
        val h = rule.launch(FakeCore("Pixel 9", DeviceKind.ANDROID)); openFavorites(h)
        favRow("School pickup").performTouchInput { longClick() }
        rule.waitUntil(5000) { rule.onAllNodesWithTag("favorite.share").fetchSemanticsNodes().isNotEmpty() }
        rule.onNodeWithTag("favorite.share").tap()
        rule.waitUntil(5000) { h.platform.shared.isNotEmpty() }
        assertEquals(listOf("Tuesdays 15:30, gate B"), h.platform.shared)
        favRow("Lemon cake recipe").performTouchInput { longClick() }
        rule.waitUntil(5000) { rule.onAllNodesWithTag("favorite.share").fetchSemanticsNodes().isNotEmpty() }
        rule.onNodeWithTag("favorite.share").tap()
        rule.waitUntil(5000) { h.platform.shared.size == 2 }
        assertEquals("https://example.com/lemon-cake", h.platform.shared[1])
    }

    @Test fun favoriteRowShareOfAFileHereSharesTheFileUnderItsName() {
        // Case: long-press "Flight tickets.pdf" (a file on this phone), Share.
        // Expected: shareFile with the name "Flight tickets.pdf".
        val h = rule.launch(FakeCore("Pixel 9", DeviceKind.ANDROID)); openFavorites(h)
        favRow("Flight tickets.pdf").performTouchInput { longClick() }
        rule.waitUntil(5000) { rule.onAllNodesWithTag("favorite.share").fetchSemanticsNodes().isNotEmpty() }
        rule.onNodeWithTag("favorite.share").tap()
        rule.waitUntil(5000) { h.platform.shared.isNotEmpty() }
        assertEquals(listOf("file:Flight tickets.pdf"), h.platform.shared)
    }

    // MARK: The intent

    private val a = Uri.parse("content://com.localpocket.android.files/share/1/Beach.png")
    private val b = Uri.parse("content://com.localpocket.android.files/share/2/Sea.jpg")
    private val c = Uri.parse("content://com.localpocket.android.files/share/3/Doc.pdf")

    private fun streams(i: Intent): List<Uri> =
        (0 until (i.clipData?.itemCount ?: 0)).map { i.clipData!!.getItemAt(it).uri }

    @Test fun textOnlyIsPlainTextSend() {
        // Case: text "milk and eggs", no files.
        // Expected: ACTION_SEND, type text/plain, EXTRA_TEXT "milk and eggs", no stream, no clipData.
        val i = ShareOut.sendIntent("milk and eggs", emptyList(), emptyList())
        assertEquals(Intent.ACTION_SEND, i.action)
        assertEquals("text/plain", i.type)
        assertEquals("milk and eggs", i.getStringExtra(Intent.EXTRA_TEXT))
        assertNull(i.extras?.get(Intent.EXTRA_STREAM))
        assertNull(i.clipData)
    }

    @Test fun oneFileIsASingleStreamWithItsTypeAndTheText() {
        // Case: one PNG with text "look". Expected: ACTION_SEND, type image/png, EXTRA_STREAM the
        // URI, EXTRA_TEXT "look", clipData [the URI], read permission granted.
        val i = ShareOut.sendIntent("look", listOf(a), listOf("image/png"))
        assertEquals(Intent.ACTION_SEND, i.action)
        assertEquals("image/png", i.type)
        @Suppress("DEPRECATION") assertEquals(a, i.getParcelableExtra<Uri>(Intent.EXTRA_STREAM))
        assertEquals("look", i.getStringExtra(Intent.EXTRA_TEXT))
        assertEquals(listOf(a), streams(i))
        assertTrue(i.flags and Intent.FLAG_GRANT_READ_URI_PERMISSION != 0)
    }

    @Test fun severalFilesAreSendMultipleTypedByWhatTheyShare() {
        // Case: PNG + JPEG, no text. Expected: ACTION_SEND_MULTIPLE, type image/*, both streams in
        // order (extra and clipData), no EXTRA_TEXT.
        val i = ShareOut.sendIntent(null, listOf(a, b), listOf("image/png", "image/jpeg"))
        assertEquals(Intent.ACTION_SEND_MULTIPLE, i.action)
        assertEquals("image/*", i.type)
        @Suppress("DEPRECATION") assertEquals(arrayListOf(a, b), i.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM))
        assertEquals(listOf(a, b), streams(i))
        assertNull(i.getStringExtra(Intent.EXTRA_TEXT))
        // Case: PNG + PDF with text "two". Expected: type */*, EXTRA_TEXT "two", both streams.
        val j = ShareOut.sendIntent("two", listOf(a, c), listOf("image/png", "application/pdf"))
        assertEquals("*/*", j.type)
        assertEquals("two", j.getStringExtra(Intent.EXTRA_TEXT))
        assertEquals(listOf(a, c), streams(j))
    }

    @Test fun commonMimeCases() {
        // Case → Expected: same type → it; same family → family/*; mixed → */*; unknown (null) →
        // application/octet-stream when alone; none → */*; case is ignored.
        assertEquals("image/png", ShareOut.commonMime(listOf("image/png", "image/png")))
        assertEquals("image/*", ShareOut.commonMime(listOf("image/png", "image/jpeg")))
        assertEquals("*/*", ShareOut.commonMime(listOf("image/png", "video/mp4")))
        assertEquals("application/octet-stream", ShareOut.commonMime(listOf(null)))
        assertEquals("*/*", ShareOut.commonMime(emptyList()))
        assertEquals("image/png", ShareOut.commonMime(listOf("IMAGE/PNG", "image/png")))
    }

    @Test fun planPerKind() {
        // Case: ClipSharePlan.canShare and make for each kind and state (same rule as the iPhone).
        // Expected: text/link/code shareable; a file here shareable; away/missing/name-only not;
        // a single link goes trimmed; several texts join with a blank line in order.
        val here = hc("i", FavoriteKind.IMAGE, "A.png")
        val dl = hc("d", FavoriteKind.FILE, "B.pdf", "Mac", ReceivedFile(true, true, 9))
        val away = hc("w", FavoriteKind.FILE, "C.zip", "Mac", ReceivedFile(false, false, 9))
        val gone = here.copy(id = "g", sourceMissing = true)
        val name = here.copy(id = "n", nameOnly = true)
        for (k in listOf(FavoriteKind.TEXT, FavoriteKind.LINK, FavoriteKind.CODE)) assertTrue(ClipSharePlan.canShare(hc("t", k, "x")))
        assertTrue(ClipSharePlan.canShare(here)); assertTrue(ClipSharePlan.canShare(dl))
        assertFalse(ClipSharePlan.canShare(away)); assertFalse(ClipSharePlan.canShare(gone)); assertFalse(ClipSharePlan.canShare(name))
        assertEquals(ClipSharePlan(text = "https://a.b"), ClipSharePlan.make(listOf(hc("l", FavoriteKind.LINK, " https://a.b\n"))))
        assertEquals(ClipSharePlan(text = "one\n\ntwo", fileClipIds = listOf("i", "d"), skipped = listOf("w", "g", "n")),
            ClipSharePlan.make(listOf(hc("1", FavoriteKind.TEXT, "one"), here, dl, away, gone, name, hc("2", FavoriteKind.CODE, "two"))))
        assertTrue(ClipSharePlan.make(listOf(away)).isEmpty)
        assertTrue(ClipSharePlan.make(emptyList()).isEmpty)
    }
}
