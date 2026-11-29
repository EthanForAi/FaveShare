package com.localpocket.android

import com.localpocket.android.model.TextClassifier
import com.localpocket.android.model.TextClassifier.Shared
import com.localpocket.core.DeviceKind
import com.localpocket.core.FavoriteKind
import com.localpocket.core.FavoriteQuery
import com.localpocket.shared.fake.FakeCore
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** Share-in text → link or text, like the iPhone share extension keeps the link (TextClassifier.shared). */
class ShareTextTest {
    private val L = FavoriteKind.LINK
    private val T = FavoriteKind.TEXT

    @Test fun bareUrl() {
        // Case: a bare URL, with and without a subject; surrounded by whitespace and a newline; a bare domain.
        // Expected: Link with the URL as body; title = the subject or null; the domain normalised to https.
        assertEquals(Shared("https://example.com/x", null, L), TextClassifier.shared("https://example.com/x", null))
        assertEquals(Shared("https://example.com/x", "Example page", L), TextClassifier.shared("https://example.com/x", "Example page"))
        assertEquals(Shared("https://example.com/x", null, L), TextClassifier.shared("  https://example.com/x \n", null))
        assertEquals(Shared("https://example.com/x", null, L), TextClassifier.shared("example.com/x", null))
    }

    @Test fun titleThenUrl() {
        // Case: "Some title https://example.com/x" without a subject; with a subject; title on its own line (YouTube style);
        // "Title — URL"; "Check this out: URL." (sentence punctuation after the URL).
        // Expected: Link with just the URL; title = the text around it (separators and trailing punctuation dropped), or the subject when given.
        assertEquals(Shared("https://example.com/x", "Some title", L), TextClassifier.shared("Some title https://example.com/x", null))
        assertEquals(Shared("https://example.com/x", "Page title", L), TextClassifier.shared("Some title https://example.com/x", "Page title"))
        assertEquals(Shared("https://youtu.be/abc", "Cute cats", L), TextClassifier.shared("Cute cats\nhttps://youtu.be/abc", null))
        assertEquals(Shared("https://example.com/x", "Title", L), TextClassifier.shared("Title — https://example.com/x", null))
        assertEquals(Shared("https://example.com/x", "Check this out", L), TextClassifier.shared("Check this out: https://example.com/x.", null))
    }

    @Test fun urlThenTrailingText() {
        // Case: "https://example.com/x via FaveApp"; a URL in brackets whose path has its own brackets.
        // Expected: Link "https://example.com/x" titled "via FaveApp"; Link "https://example.com/a_(b)" titled "Docs".
        assertEquals(Shared("https://example.com/x", "via FaveApp", L), TextClassifier.shared("https://example.com/x via FaveApp", null))
        assertEquals(Shared("https://example.com/a_(b)", "Docs", L), TextClassifier.shared("Docs (https://example.com/a_(b))", null))
    }

    @Test fun twoUrlsStayText() {
        // Case: two different URLs; the same URL twice; two URLs with a subject.
        // Expected: Text with the text as shared (nothing dropped); title = the subject or null.
        val two = "Links: https://a.example/1 and https://b.example/2"
        assertEquals(Shared(two, null, T), TextClassifier.shared(two, null))
        val same = "https://example.com/x https://example.com/x"
        assertEquals(Shared(same, null, T), TextClassifier.shared(same, null))
        assertEquals(Shared(two, "Two links", T), TextClassifier.shared(two, "Two links"))
    }

    @Test fun noUrl() {
        // Case: plain text, with a subject; a non-web scheme; "http://" with no host; a shell command with a clone URL.
        // Expected: Text (subject as title); Text; Text; Code (the command is kept whole, not turned into a link).
        assertEquals(Shared("Buy milk", null, T), TextClassifier.shared("Buy milk", null))
        assertEquals(Shared("Buy milk", "Shopping", T), TextClassifier.shared("Buy milk", "Shopping"))
        assertEquals(Shared("ftp://x.example/file and more", null, T), TextClassifier.shared("ftp://x.example/file and more", null))
        assertEquals(Shared("see http:// later", null, T), TextClassifier.shared("see http:// later", null))
        val cmd = "git clone https://github.com/x/y && cd y"
        assertEquals(Shared(cmd, null, FavoriteKind.CODE), TextClassifier.shared(cmd, null))
    }

    @Test fun messageWithOneUrlStaysText() {
        // Case: a message over several lines with one URL in the middle.
        // Expected: Text with the whole message (it is a note, not a title for the link).
        val msg = "Hi mum,\nlook at this https://example.com/x\nLove, Wen"
        assertEquals(Shared(msg, null, T), TextClassifier.shared(msg, null))
    }

    @Test fun whitespace() {
        // Case: blank text; empty text; a title and URL padded with spaces; a blank subject.
        // Expected: null, null; Link titled "Some title"; the blank subject is ignored (title from the text, or null for a bare URL).
        assertNull(TextClassifier.shared("   \n ", null))
        assertNull(TextClassifier.shared("", "Subject"))
        assertEquals(Shared("https://example.com/x", "Some title", L), TextClassifier.shared("  Some title    https://example.com/x  ", null))
        assertEquals(Shared("https://example.com/x", "Some title", L), TextClassifier.shared("Some title https://example.com/x", "   "))
        assertEquals(Shared("https://example.com/x", null, L), TextClassifier.shared("https://example.com/x", " "))
        assertEquals(Shared("https://example.com/x", "Some title", L), TextClassifier.shared("Some title https://example.com/x", "  Some title  "))
    }

    @Test fun sharedItemFromText() {
        // Case: SharedItem.fromText (EXTRA_TEXT, EXTRA_SUBJECT): null text; blank text; title + URL; text + subject.
        // Expected: no items; no items; one item with just the URL, named "Some title", kind LINK; one TEXT item named "Note".
        assertEquals(emptyList<SharedItem>(), SharedItem.fromText(null, "Subject"))
        assertEquals(emptyList<SharedItem>(), SharedItem.fromText("  ", null))
        val link = SharedItem.fromText("Some title https://example.com/x", null)
        assertEquals(listOf(SharedItem(text = "https://example.com/x", name = "Some title")), link)
        assertEquals(FavoriteKind.LINK, link[0].kind)
        val text = SharedItem.fromText("Buy milk", "Note")
        assertEquals(listOf(SharedItem(text = "Buy milk", name = "Note")), text)
        assertEquals(FavoriteKind.TEXT, text[0].kind)
    }

    @Test fun shareSaverSavesTheLink() = runBlocking {
        // Case: ShareSaver (FakeCore) saves "Some title https://example.com/x"; "Cute cats\nhttps://youtu.be/abc" with subject
        // "Cute cats - YouTube"; two URLs with subject "Two links".
        // Expected: 3 favorites: Link body "https://example.com/x" title "Some title"; Link body "https://youtu.be/abc" title
        // "Cute cats - YouTube"; Text with the whole text, title "Two links".
        val core = FakeCore("Pixel", DeviceKind.ANDROID, seed = false)
        val saver = ShareSaver(core) { null }
        val two = "Links: https://a.example/1 and https://b.example/2"
        val ids = mutableListOf<String>()
        for ((text, subject) in listOf("Some title https://example.com/x" to null, "Cute cats\nhttps://youtu.be/abc" to "Cute cats - YouTube", two to "Two links")) {
            val before = core.favorites(FavoriteQuery()).map { it.id }.toSet()
            assertEquals(1, saver.save(SharedItem.fromText(text, subject), null))
            ids += core.favorites(FavoriteQuery()).map { it.id }.single { it !in before }
        }
        val got = ids.map { core.favorite(it) }.map { Triple(it.summary.kind, it.summary.title, it.body) }
        assertEquals(listOf(
            Triple(FavoriteKind.LINK, "Some title", "https://example.com/x"),
            Triple(FavoriteKind.LINK, "Cute cats - YouTube", "https://youtu.be/abc"),
            Triple(FavoriteKind.TEXT, "Two links", two),
        ), got)
    }
}
