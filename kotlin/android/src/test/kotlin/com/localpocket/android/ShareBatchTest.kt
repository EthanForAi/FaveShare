package com.localpocket.android

import android.content.Intent
import android.net.Uri
import com.localpocket.core.DeviceKind
import com.localpocket.core.FavoriteKind
import com.localpocket.shared.fake.FakeCore
import kotlinx.coroutines.runBlocking
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.File
import java.nio.file.Files
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue

/**
 * Sharing many mixed items from Android (docs/batch-clipboard.md): every stream keeps its own type
 * (photo, video, file) even when the share's type is a wildcard, and the whole batch is sent in one go.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ShareBatchTest {
    private val tmp: File = Files.createTempDirectory("share-batch").toFile()

    private val names = listOf("Beach.jpg", "Kids.heic", "Lease.pdf", "预算 表.xlsx", "Notes.txt", "Party.mp4")
    private val types = listOf("image/jpeg", "image/heic", "application/pdf", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", "text/plain", "video/mp4")
    private val uris = names.indices.map { Uri.parse("content://media/external/$it") }

    private fun multiple(type: String, list: List<Uri> = uris) = Intent(Intent.ACTION_SEND_MULTIPLE).apply {
        this.type = type
        putParcelableArrayListExtra(Intent.EXTRA_STREAM, ArrayList(list))
    }

    @Test fun aMixedShareKeepsEachItemsOwnType() {
        // Case: Photos/Files share 2 photos + 3 documents + 1 video with the wildcard type; the resolver knows
        // each item's type.
        // Expected: 6 items in order with their names; kinds IMAGE, IMAGE, FILE, FILE, FILE, VIDEO; each mime is
        // the item's own.
        val items = SharedItem.from(multiple("*/*"), { names[uris.indexOf(it)] }, { types[uris.indexOf(it)] })
        assertEquals(names, items.map { it.name })
        assertEquals(listOf(FavoriteKind.IMAGE, FavoriteKind.IMAGE, FavoriteKind.FILE, FavoriteKind.FILE, FavoriteKind.FILE, FavoriteKind.VIDEO), items.map { it.kind })
        assertEquals(types, items.map { it.mime })
    }

    @Test fun withoutTheResolverTheShareTypeIsUsedUnlessItIsAWildcard() {
        // Case: the resolver knows nothing (null, blank, or a wildcard); the share type is "image/jpeg", then "image/*".
        // Expected: "image/jpeg" → every item IMAGE with that mime; "image/*" → no mime, FILE (as before).
        val jpeg = SharedItem.from(multiple("image/jpeg", uris.take(3)), { "x" }, { u -> listOf(null, " ", "video/*")[uris.indexOf(u)] })
        assertEquals(List(3) { FavoriteKind.IMAGE }, jpeg.map { it.kind })
        assertEquals(List(3) { "image/jpeg" }, jpeg.map { it.mime })
        val wild = SharedItem.from(multiple("image/*", uris.take(2)), { "x" })
        assertEquals(List(2) { FavoriteKind.FILE }, wild.map { it.kind })
        assertEquals(List<String?>(2) { null }, wild.map { it.mime })
    }

    @Test fun aResolverThatThrowsFallsBackToTheShareType() {
        // Case: the resolver throws (a provider that went away). Expected: the share type "video/mp4" is used.
        val items = SharedItem.from(multiple("video/mp4", uris.take(1)), { "Clip.mp4" }, { throw SecurityException("gone") })
        assertEquals(FavoriteKind.VIDEO, items.single().kind)
    }

    @Test fun fiftyItemsStayFifty() {
        // Case: a share of 50 streams. Expected: 50 items, in order.
        val many = (1..50).map { Uri.parse("content://media/external/f$it") }
        val items = SharedItem.from(multiple("*/*", many), { it.lastPathSegment }, { "application/pdf" })
        assertEquals((1..50).map { "f$it" }, items.map { it.name })
    }

    @Test fun theWholeMixedBatchArrivesOnThePcWithItsKinds() = runBlocking {
        // Case: the share card's sender sends the 6 mixed items (plus a note) to Ann's PC.
        // Expected: "Sent to Ann's PC"; the PC's History has 7 sent rows whose kinds and names match, in order.
        com.localpocket.android.l10n.Tr.install(java.util.Locale.ENGLISH)
        val phone = FakeCore("Ann's Pixel", DeviceKind.ANDROID, seed = false)
        val pc = FakeCore("Ann's PC", DeviceKind.WINDOWS, seed = false)
        FakeCore.link(phone, pc)
        val items = SharedItem.from(multiple("*/*"), { names[uris.indexOf(it)] }, { types[uris.indexOf(it)] }) + SharedItem(text = "Dinner at 7")
        val copy: suspend (SharedItem) -> String? = { File(File(tmp, it.name!!.hashCode().toString()).apply { mkdirs() }, it.name!!).apply { writeBytes(ByteArray(500) { 1 }) }.path }
        val target = phone.sendTargets().single()
        val r = ShareSender(phone, copy).send(target, items)
        assertTrue(r.message, r.ok)
        assertEquals("Sent to Ann's PC", r.message)
        val h = pc.history("").filter { it.sent }.sortedBy { it.copiedAtMs }
        assertEquals(7, h.size)
        assertEquals(listOf(FavoriteKind.IMAGE, FavoriteKind.IMAGE, FavoriteKind.FILE, FavoriteKind.FILE, FavoriteKind.FILE, FavoriteKind.VIDEO, FavoriteKind.TEXT), h.map { it.kind })
        assertEquals(names + "Dinner at 7", h.map { it.text })
    }
}
