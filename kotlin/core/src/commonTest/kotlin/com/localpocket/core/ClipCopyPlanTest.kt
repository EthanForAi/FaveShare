package com.localpocket.core

import kotlin.test.AfterTest
import kotlin.test.BeforeTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** Copy of several selected items (Ctrl+C on Windows): [ClipCopyPlan] and its toast, the same rule as the Mac's. */
class ClipCopyPlanTest {
    private var old: (String) -> String = { it }
    @BeforeTest fun english() { old = CoreText.translator; CoreText.translator = { it } }
    @AfterTest fun restore() { CoreText.translator = old }

    private fun item(id: String, kind: FavoriteKind, text: String = "", here: Boolean = true) = ClipCopyPlan.Item(id, kind, text, here)

    @Test fun textsLinksAndCodeAreJoinedOnePerLineInOrder() {
        // Case: link "https://a.example", text "milk", code "git pull" (list order).
        // Expected: exactly ClipCopyPlan(text "https://a.example\nmilk\ngit pull", link false, textIds [l, t, c], total 3);
        // toast "Copied 3 items." (success).
        val p = ClipCopyPlan.make(listOf(item("l", FavoriteKind.LINK, "https://a.example"), item("t", FavoriteKind.TEXT, "milk"), item("c", FavoriteKind.CODE, "git pull")))
        assertEquals(ClipCopyPlan(text = "https://a.example\nmilk\ngit pull", textIds = listOf("l", "t", "c"), total = 3), p)
        assertEquals(ClipCopyText.Toast("Copied 3 items.", true), ClipCopyText.toast(p, 3))
    }

    @Test fun aSingleLinkIsFlaggedCodeIsNot() {
        // Case: (1) one link; (2) one code; (3) a link plus a picture not here.
        // Expected: link true / false / true; (3) skips the picture.
        assertTrue(ClipCopyPlan.make(listOf(item("l", FavoriteKind.LINK, "https://a.example"))).link)
        val code = ClipCopyPlan.make(listOf(item("c", FavoriteKind.CODE, "git pull")))
        assertFalse(code.link)
        assertEquals("git pull", code.text)
        val p = ClipCopyPlan.make(listOf(item("l", FavoriteKind.LINK, "https://a.example"), item("p", FavoriteKind.IMAGE, here = false)))
        assertTrue(p.link)
        assertEquals(listOf("p"), p.skipped)
    }

    @Test fun onePictureKeepsItsImageDataSeveralFilesDoNot() {
        // Case: (1) one picture; (2) picture + file; (3) one video; (4) a picture not here + a picture here.
        // Expected: imageData true, false, false, true; files in list order.
        assertTrue(ClipCopyPlan.make(listOf(item("p", FavoriteKind.IMAGE))).imageData)
        val two = ClipCopyPlan.make(listOf(item("p", FavoriteKind.IMAGE), item("f", FavoriteKind.FILE)))
        assertFalse(two.imageData)
        assertEquals(listOf("p", "f"), two.fileIds)
        assertFalse(ClipCopyPlan.make(listOf(item("v", FavoriteKind.VIDEO))).imageData)
        val four = ClipCopyPlan.make(listOf(item("a", FavoriteKind.IMAGE, here = false), item("b", FavoriteKind.IMAGE)))
        assertTrue(four.imageData)
        assertEquals(listOf("b"), four.fileIds)
        assertEquals(listOf("a"), four.skipped)
    }

    @Test fun mixedTextAndFilesCopiesFilesOnly() {
        // Case: text, picture, link, file.
        // Expected: no text; files [p, f]; textLeftOut 2; toast "Copied the files. Text isn't copied with them: copy it on its own." (not success).
        val p = ClipCopyPlan.make(listOf(item("t", FavoriteKind.TEXT, "a"), item("p", FavoriteKind.IMAGE), item("l", FavoriteKind.LINK, "b"), item("f", FavoriteKind.FILE)))
        assertNull(p.text)
        assertEquals(listOf("p", "f"), p.fileIds)
        assertEquals(2, p.textLeftOut)
        assertEquals(ClipCopyText.Toast("Copied the files. Text isn't copied with them: copy it on its own.", false), ClipCopyText.toast(p, 2))
    }

    @Test fun textWithFilesNotHereCopiesTheText() {
        // Case: text "a", a picture not here, text "b".
        // Expected: text "a\nb"; skipped [p]; toast "Copied 2 of 3. The others aren't on this Mac." (the Windows app says PC).
        val p = ClipCopyPlan.make(listOf(item("a", FavoriteKind.TEXT, "a"), item("p", FavoriteKind.IMAGE, here = false), item("b", FavoriteKind.TEXT, "b")))
        assertEquals("a\nb", p.text)
        assertEquals(listOf("p"), p.skipped)
        assertEquals(ClipCopyText.Toast("Copied 2 of 3. The others aren't on this Mac.", false), ClipCopyText.toast(p, 2))
    }

    @Test fun nothingHereAndAVanishedFile() {
        // Case: (1) two files, neither here; (2) three files planned, two written.
        // Expected: (1) ClipCopyPlan(skipped [a, b], total 2), toast "None of these are on this Mac."; (2) "Copied 2 of 3. …".
        val p = ClipCopyPlan.make(listOf(item("a", FavoriteKind.FILE, here = false), item("b", FavoriteKind.VIDEO, here = false)))
        assertEquals(ClipCopyPlan(skipped = listOf("a", "b"), total = 2), p)
        assertEquals(ClipCopyText.Toast("None of these are on this Mac.", false), ClipCopyText.toast(p, 0))
        val three = ClipCopyPlan.make(listOf(item("a", FavoriteKind.FILE), item("b", FavoriteKind.FILE), item("c", FavoriteKind.FILE)))
        assertEquals("Copied 2 of 3. The others aren't on this Mac.", ClipCopyText.toast(three, 2).text)
    }

    @Test fun historyClipItems() {
        // Case: text; own file; received picture downloaded; received picture not downloaded; name-only file; missing original.
        // Expected: here = true, true, true, false, false, false.
        fun c(kind: FavoriteKind, missing: Boolean = false, nameOnly: Boolean = false, r: ReceivedFile? = null) =
            HistoryClip("x", kind, "t", null, 0, 1, "", false, missing, false, nameOnly, if (r == null) null else "iPhone", r)
        val clips = listOf(c(FavoriteKind.TEXT), c(FavoriteKind.FILE), c(FavoriteKind.IMAGE, r = ReceivedFile(true, true, 9)),
            c(FavoriteKind.IMAGE, r = ReceivedFile(false, false, 9)), c(FavoriteKind.FILE, nameOnly = true), c(FavoriteKind.FILE, missing = true))
        assertEquals(listOf(true, true, true, false, false, false), clips.map { ClipCopyPlan.item(it).here })
    }
}
