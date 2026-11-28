package com.localpocket.windows

import com.localpocket.core.NewClip
import com.localpocket.core.Settings
import com.localpocket.windows.platform.*
import com.localpocket.windows.platform.ClipboardRules.Captured
import com.localpocket.windows.platform.ClipboardRules.Skip
import kotlinx.coroutines.runBlocking
import java.awt.image.BufferedImage
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.file.Files
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertIs
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** Clipboard format decisions, concealed markers, CF_HDROP, DIB, and the 500 ms watcher. */
class ClipboardTest {
    private fun snap(vararg formats: String, text: String? = null, files: List<String>? = null, png: ByteArray? = null, dib: ByteArray? = null,
                     dwords: Map<String, Int> = emptyMap(), owner: String? = null) =
        FakeSnapshot(formats.toSet(), text, files, png, dib, dwords, owner)

    // MARK: Markers

    @Test fun ownWritesAreSkipped() {
        // Case: FaveShare's own copy (our marker format) with text.
        // Expected: OWN_WRITE, whatever the concealed setting.
        assertEquals(Skip.OWN_WRITE, ClipboardRules.skipReason(snap(ClipFormats.TEXT, ClipFormats.OWN_WRITE, text = "x"), skipConcealed = false))
    }

    @Test fun excludeFromMonitorAlwaysSkipped() {
        // Case: an app set ExcludeClipboardContentFromMonitorProcessing, with "skip private copies" off.
        // Expected: EXCLUDED (the copying app asked monitors to ignore it).
        assertEquals(Skip.EXCLUDED, ClipboardRules.skipReason(snap(ClipFormats.TEXT, ClipFormats.EXCLUDE_MONITOR, text = "pw"), skipConcealed = false))
    }

    @Test fun passwordManagerMarkersFollowTheSetting() {
        // Case: CanIncludeInClipboardHistory = 0, = 1, and "Clipboard Viewer Ignore", with the setting on and off.
        // Expected: 0 and Viewer Ignore → CONCEALED when on, recorded when off; = 1 is recorded.
        val zero = snap(ClipFormats.TEXT, ClipFormats.CAN_INCLUDE_IN_HISTORY, text = "pw", dwords = mapOf(ClipFormats.CAN_INCLUDE_IN_HISTORY to 0))
        val one = snap(ClipFormats.TEXT, ClipFormats.CAN_INCLUDE_IN_HISTORY, text = "ok", dwords = mapOf(ClipFormats.CAN_INCLUDE_IN_HISTORY to 1))
        val ignore = snap(ClipFormats.TEXT, ClipFormats.VIEWER_IGNORE, text = "pw")
        assertEquals(Skip.CONCEALED, ClipboardRules.skipReason(zero, true))
        assertEquals(Skip.CONCEALED, ClipboardRules.skipReason(ignore, true))
        assertNull(ClipboardRules.skipReason(one, true))
        assertNull(ClipboardRules.skipReason(zero, false))
        assertNull(ClipboardRules.skipReason(ignore, false))
    }

    @Test fun excludedAppsAndEmpty() {
        // Case: a copy owned by KeePass.exe when "keepass.exe" is excluded (case differs), and an empty clipboard.
        // Expected: EXCLUDED_APP; EMPTY; another app is recorded.
        assertEquals(Skip.EXCLUDED_APP, ClipboardRules.skipReason(snap(ClipFormats.TEXT, text = "x", owner = "KeePass.exe"), true, listOf("keepass.exe")))
        assertNull(ClipboardRules.skipReason(snap(ClipFormats.TEXT, text = "x", owner = "notepad.exe"), true, listOf("keepass.exe")))
        assertEquals(Skip.EMPTY, ClipboardRules.skipReason(snap(), true))
    }

    // MARK: Priority

    @Test fun filesWinOverEverything() {
        // Case: File Explorer copy: CF_HDROP plus a text rendering of the paths.
        // Expected: Files with the full paths.
        val c = ClipboardRules.read(snap(ClipFormats.HDROP, ClipFormats.TEXT, files = listOf("C:\\a.pdf", "C:\\b.png"), text = "C:\\a.pdf"))
        assertEquals(Captured.Files(listOf("C:\\a.pdf", "C:\\b.png")), c)
    }

    @Test fun pngBeforeDibAndText() {
        // Case: a screenshot (PNG + CF_DIB, no text); then a browser "Copy image" (PNG + HTML, no plain text).
        // Expected: Image with the PNG bytes, mime image/png, both times.
        val png = Dib.png(BufferedImage(2, 2, BufferedImage.TYPE_INT_ARGB))
        val a = ClipboardRules.read(snap(ClipFormats.PNG, ClipFormats.DIB, png = png))
        assertIs<Captured.Image>(a); assertTrue(png.contentEquals(a.bytes)); assertEquals("image/png", a.mime)
        val b = ClipboardRules.read(snap(ClipFormats.PNG, ClipFormats.HTML, png = png))
        assertIs<Captured.Image>(b)
    }

    @Test fun richTextWithPictureIsText() {
        // Case: Word/Excel copy: text + HTML/RTF + a picture rendering (CF_DIB).
        // Expected: Text (the picture is a rendering of the text, as on the Mac).
        val dib = Dib.fromImage(BufferedImage(3, 3, BufferedImage.TYPE_INT_RGB))
        assertEquals(Captured.Text("Quarterly totals"), ClipboardRules.read(snap(ClipFormats.TEXT, ClipFormats.RTF, ClipFormats.DIB, text = "Quarterly totals", dib = dib)))
        assertEquals(Captured.Text("cell"), ClipboardRules.read(snap(ClipFormats.TEXT, ClipFormats.HTML, ClipFormats.DIB, text = "cell", dib = dib)))
    }

    @Test fun dibOnlyBecomesPng() {
        // Case: an app that only puts CF_DIB on the clipboard (Paint).
        // Expected: Image, converted to a PNG that decodes to the same size.
        val src = BufferedImage(5, 4, BufferedImage.TYPE_INT_RGB).apply { setRGB(0, 0, 0xFF0000) }
        val c = ClipboardRules.read(snap(ClipFormats.DIB, dib = Dib.fromImage(src)))
        assertIs<Captured.Image>(c)
        val back = javax.imageio.ImageIO.read(c.bytes.inputStream())
        assertEquals(5, back.width); assertEquals(4, back.height)
        assertEquals(0xFFFF0000.toInt(), back.getRGB(0, 0))
    }

    @Test fun textClassification() {
        // Case: a URL, a mail link, a shell command, a code block, prose, whitespace.
        // Expected: Link, Link, Code, Code, Text, null.
        assertEquals(Captured.Link("https://example.com/a?b=1"), ClipboardRules.classify("  https://example.com/a?b=1\n"))
        assertEquals(Captured.Link("mailto:ann@example.com"), ClipboardRules.classify("mailto:ann@example.com"))
        assertEquals(Captured.Code("git pull && npm ci"), ClipboardRules.classify("git pull && npm ci"))
        val code = "fun main() {\n    println(\"hi\");\n}"
        assertEquals(Captured.Code(code), ClipboardRules.classify(code))
        assertEquals(Captured.Text("See you at the school gate at 3."), ClipboardRules.classify("See you at the school gate at 3."))
        assertNull(ClipboardRules.classify(" \n\t "))
        assertTrue(!ClipboardRules.isLink("https://a.com and more"))
        assertTrue(!ClipboardRules.isLink("file:///C:/x"))
    }

    @Test fun windowsShellCommandsAreCode() {
        // Case: short Windows commands.
        // Expected: recognised as code (icon only).
        assertTrue(ClipboardRules.looksLikeCode("winget install Git.Git"))
        assertTrue(ClipboardRules.looksLikeCode("dir C:\\Users"))
    }

    @Test fun filesAreFullReferences() {
        // Case: copying two documents in File Explorer.
        // Expected: two file clips, nameOnly = false (full references, like the direct Mac build), source app passed on.
        val clips = ClipboardRules.clips(Captured.Files(listOf("C:\\Docs\\a.pdf", "C:\\Docs\\b.docx")), "Explorer", tempDirs = emptyList())
        assertEquals(listOf(NewClip(NewClip.Content.File("C:\\Docs\\a.pdf", false), "Explorer"), NewClip(NewClip.Content.File("C:\\Docs\\b.docx", false), "Explorer")), clips)
    }

    @Test fun atMostTwentyFiles() {
        // Case: 25 files copied at once.
        // Expected: 20 clips (the Mac's cap).
        assertEquals(20, ClipboardRules.clips(Captured.Files((1..25).map { "C:\\f$it.txt" }), null, emptyList()).size)
    }

    @Test fun temporaryImagesBecomeCopies() {
        // Case: a chat app copied a picture as a file in the temp folder; and a picture in Documents.
        // Expected: the temp one becomes ImageData (its bytes, mime by extension); the Documents one stays a reference.
        val tmp = Files.createTempDirectory("chat").toFile()
        val pic = File(tmp, "img123.jpg").apply { writeBytes(byteArrayOf(1, 2, 3, 4)) }
        val clips = ClipboardRules.clips(Captured.Files(listOf(pic.path, "C:\\Users\\a\\Documents\\x.jpg")), "WeChat", tempDirs = listOf(tmp.path))
        val first = clips[0].content
        assertIs<NewClip.Content.ImageData>(first)
        assertTrue(byteArrayOf(1, 2, 3, 4).contentEquals(first.bytes)); assertEquals("image/jpeg", first.mime)
        assertEquals(NewClip.Content.File("C:\\Users\\a\\Documents\\x.jpg", false), clips[1].content)
        assertTrue(ClipboardRules.isTemporaryImage("C:\\Users\\a\\AppData\\Local\\Temp\\x.PNG", emptyList()))
        assertTrue(!ClipboardRules.isTemporaryImage("C:\\Users\\a\\AppData\\Local\\Temp\\x.pdf", emptyList()))
    }

    @Test fun sourceAppNames() {
        // Case: owner process names as Windows reports them.
        // Expected: "chrome.exe" → "Chrome", "WINWORD.EXE" → "Winword", a full path → its file name; null/blank → null.
        assertEquals("Chrome", ClipboardRules.appDisplayName("chrome.exe"))
        assertEquals("Winword", ClipboardRules.appDisplayName("WINWORD.EXE"))
        assertEquals("Notepad", ClipboardRules.appDisplayName("C:\\Windows\\notepad.exe"))
        assertNull(ClipboardRules.appDisplayName(null)); assertNull(ClipboardRules.appDisplayName(""))
    }

    // MARK: CF_HDROP and DIB

    @Test fun dropFilesRoundTrip() {
        // Case: building the CF_HDROP payload for paths with spaces and CJK, and parsing it back.
        // Expected: DROPFILES header (pFiles = 20, fWide = 1), the same list back.
        val paths = listOf("C:\\a b\\x.pdf", "D:\\照片\\猫.jpg")
        val bytes = DropFiles.build(paths)
        val b = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN)
        assertEquals(20, b.getInt(0)); assertEquals(1, b.getInt(16))
        assertEquals(paths, DropFiles.parse(bytes))
    }

    @Test fun dropFilesAnsiAndGarbage() {
        // Case: an old ANSI CF_HDROP (fWide = 0) and truncated data.
        // Expected: the ANSI path is read; garbage gives an empty list.
        val ansi = ByteBuffer.allocate(20 + 8).order(ByteOrder.LITTLE_ENDIAN).putInt(20).putInt(0).putInt(0).putInt(0).putInt(0).put("C:\\x.t\u0000\u0000".toByteArray(Charsets.ISO_8859_1)).array()
        assertEquals(listOf("C:\\x.t"), DropFiles.parse(ansi))
        assertEquals(emptyList(), DropFiles.parse(byteArrayOf(1, 2)))
    }

    @Test fun dib24BottomUp() {
        // Case: a hand-made 2×2 24-bit bottom-up DIB (rows padded to 4 bytes).
        // Expected: pixels in the right places, opaque.
        val w = 2; val h = 2; val stride = 8
        val b = ByteBuffer.allocate(40 + stride * h).order(ByteOrder.LITTLE_ENDIAN)
        b.putInt(40).putInt(w).putInt(h).putShort(1).putShort(24).putInt(0).putInt(stride * h).putInt(0).putInt(0).putInt(0).putInt(0)
        // bottom row first: blue, green
        b.put(byteArrayOf(0xFF.toByte(), 0, 0, 0, 0xFF.toByte(), 0, 0, 0))
        // top row: red, white
        b.put(byteArrayOf(0, 0, 0xFF.toByte(), 0xFF.toByte(), 0xFF.toByte(), 0xFF.toByte(), 0, 0))
        val img = Dib.toImage(b.array())!!
        assertEquals(0xFFFF0000.toInt(), img.getRGB(0, 0))
        assertEquals(0xFFFFFFFF.toInt(), img.getRGB(1, 0))
        assertEquals(0xFF0000FF.toInt(), img.getRGB(0, 1))
        assertEquals(0xFF00FF00.toInt(), img.getRGB(1, 1))
    }

    @Test fun dib32ZeroAlphaIsOpaque() {
        // Case: a 32-bit BI_RGB DIB whose alpha bytes are all 0 (common), and the round trip of our own DIB.
        // Expected: pixels read as opaque; fromImage → toImage keeps colours.
        val src = BufferedImage(3, 2, BufferedImage.TYPE_INT_RGB).apply { setRGB(2, 1, 0x123456) }
        val bytes = Dib.fromImage(src)
        for (i in 40 until bytes.size step 4) bytes[i + 3] = 0
        val img = Dib.toImage(bytes)!!
        assertEquals(0xFF123456.toInt(), img.getRGB(2, 1))
        assertEquals(0xFF000000.toInt(), img.getRGB(0, 0))
    }

    @Test fun dibRejectsBadInput() {
        // Case: compressed (BI_RLE8), absurd size, truncated pixel data.
        // Expected: null each time (no crash, nothing recorded).
        fun header(w: Int, h: Int, bpp: Int, comp: Int) = ByteBuffer.allocate(40).order(ByteOrder.LITTLE_ENDIAN)
            .putInt(40).putInt(w).putInt(h).putShort(1).putShort(bpp.toShort()).putInt(comp).putInt(0).putInt(0).putInt(0).putInt(0).putInt(0).array()
        assertNull(Dib.toImage(header(2, 2, 8, 1)))
        assertNull(Dib.toImage(header(100_000, 2, 24, 0)))
        assertNull(Dib.toImage(header(10, 10, 24, 0)))
    }

    // MARK: Watcher

    private class Recorder { val clips = ArrayList<NewClip>() }

    @Test fun monitorRecordsEachChangeOnce() {
        // Case: another app copies text; the watcher polls twice without a new change; then a link is copied.
        // Expected: two clips recorded (text, link), with the source app; repeated polls without a change record nothing.
        val mem = MemoryClipboard()
        val rec = Recorder()
        val mon = ClipboardMonitor(mem, { Settings() }, { rec.clips.add(it) }, tempDirs = emptyList())
        runBlocking {
            mon.poll()
            mem.copy(snap(ClipFormats.TEXT, text = "Dentist Tue 9:00", owner = "outlook.exe"))
            assertEquals(1, mon.poll().size)
            assertEquals(0, mon.poll().size)
            mem.copy(snap(ClipFormats.TEXT, text = "https://faveshare.example/x"))
            mon.poll()
        }
        assertEquals(listOf(NewClip(NewClip.Content.Text("Dentist Tue 9:00"), "Outlook"), NewClip(NewClip.Content.Link("https://faveshare.example/x"), null)), rec.clips)
    }

    @Test fun monitorIgnoresOwnWritesAndPausedHistory() {
        // Case: FaveShare copies a favorite (own write); then History is paused and another app copies.
        // Expected: nothing recorded; access PAUSED while History is off, RUNNING after it is turned back on.
        val mem = MemoryClipboard()
        val rec = Recorder()
        var settings = Settings()
        val mon = ClipboardMonitor(mem, { settings }, { rec.clips.add(it) }, tempDirs = emptyList())
        runBlocking {
            mon.poll()
            mem.write(listOf(ClipWrite.Text("from FaveShare")))
            mon.poll()
            settings = settings.copy(historyEnabled = false)
            mem.copy(snap(ClipFormats.TEXT, text = "while paused"))
            mon.poll()
            assertEquals(ClipboardMonitor.Access.PAUSED, mon.access.value)
            settings = settings.copy(historyEnabled = true)
            mon.updateAccess()
        }
        assertTrue(rec.clips.isEmpty())
        assertEquals(ClipboardMonitor.Access.RUNNING, mon.access.value)
    }

    @Test fun monitorSkipsConcealedAndExcluded() {
        // Case: a password manager copy (CanIncludeInClipboardHistory = 0) and a copy from an excluded app.
        // Expected: neither recorded with the default settings + exclusion; the password copy is recorded once "skip" is off.
        val mem = MemoryClipboard()
        val rec = Recorder()
        var settings = Settings(excludedApps = listOf("bank.exe"))
        val mon = ClipboardMonitor(mem, { settings }, { rec.clips.add(it) }, tempDirs = emptyList())
        runBlocking {
            mon.poll()
            mem.copy(snap(ClipFormats.TEXT, ClipFormats.CAN_INCLUDE_IN_HISTORY, text = "hunter2!", dwords = mapOf(ClipFormats.CAN_INCLUDE_IN_HISTORY to 0)))
            mon.poll()
            mem.copy(snap(ClipFormats.TEXT, text = "IBAN", owner = "Bank.exe"))
            mon.poll()
            assertTrue(rec.clips.isEmpty())
            settings = settings.copy(skipConcealed = false)
            mem.copy(snap(ClipFormats.TEXT, ClipFormats.CAN_INCLUDE_IN_HISTORY, text = "hunter2!", dwords = mapOf(ClipFormats.CAN_INCLUDE_IN_HISTORY to 0)))
            mon.poll()
        }
        assertEquals(listOf(NewClip(NewClip.Content.Text("hunter2!"), null)), rec.clips)
    }

    @Test fun memoryWriterMarksOwnWrites() {
        // Case: writing text + files + an image together.
        // Expected: one write with the three items; the clipboard now carries the own-write marker and the three formats.
        val mem = MemoryClipboard()
        val png = Dib.png(BufferedImage(1, 1, BufferedImage.TYPE_INT_ARGB))
        assertTrue(mem.write(listOf(ClipWrite.Text("t"), ClipWrite.Files(listOf("C:\\a")), ClipWrite.Image(png))))
        assertEquals(setOf(ClipFormats.OWN_WRITE, ClipFormats.TEXT, ClipFormats.HDROP, ClipFormats.PNG), mem.current!!.formats)
        assertTrue(!mem.write(emptyList()))
    }
}
