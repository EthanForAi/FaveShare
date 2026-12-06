package com.localpocket.android

import com.localpocket.android.model.DeviceNames
import com.localpocket.android.model.TextClassifier
import com.localpocket.android.platform.*
import com.localpocket.android.ui.AddressParser
import com.localpocket.core.DeviceKind
import com.localpocket.core.NewClip
import org.junit.Assert.*
import org.junit.Test
import java.io.File
import java.nio.file.Files

class PlatformLogicTest {
    @Test fun byteSizesMatchTheIphoneInEveryRegion() {
        // Case: Fmt.bytes after Tr.installNumberFormat with US, German and Swiss German format locales.
        // Expected: like the iPhone's ByteCountFormatter: "524.3 MB" (not "524 MB"), "524,3 MB" in
        // Germany, "524.3 MB" in Switzerland; empty for an unknown size.
        try {
            com.localpocket.android.l10n.Tr.installNumberFormat(java.util.Locale.US)
            assertEquals("524.3 MB", com.localpocket.android.model.Fmt.bytes(524_288_000))
            com.localpocket.android.l10n.Tr.installNumberFormat(java.util.Locale.GERMANY)
            assertEquals("524,3 MB", com.localpocket.android.model.Fmt.bytes(524_288_000))
            com.localpocket.android.l10n.Tr.installNumberFormat(java.util.Locale.forLanguageTag("de-CH"))
            assertEquals("524.3 MB", com.localpocket.android.model.Fmt.bytes(524_288_000))
            assertEquals("", com.localpocket.android.model.Fmt.bytes(null))
        } finally { com.localpocket.core.CoreText.decimalSeparator = '.' }
    }

    @Test fun txtRecordMapsToEndpoint() {
        // Case: a resolved NSD service with the core's TXT keys (mixed case, trailing dot host).
        // Expected: kind android, name, code, group tag, invites flag and shared tag carried over; host without the dot.
        val e = DiscoveryTxt.endpoint("Pixel.local.", 47600, mapOf("K" to "android", "n" to "Pixel 9", "c" to "4F2K", "g" to "ab12", "i" to "1", "s" to "cd34"), "inst")
        assertEquals("Pixel.local", e.host); assertEquals(47600, e.port); assertEquals(DeviceKind.ANDROID, e.kind)
        assertEquals("Pixel 9", e.name); assertEquals("4F2K", e.shortCode); assertEquals("ab12", e.groupTag)
        assertTrue(e.acceptsInvites); assertEquals("cd34", e.sharedTag); assertEquals("inst", e.instanceName)
        // TXT j=1: takes "Ask to join" requests; anything else (or missing) does not.
        assertFalse(e.acceptsJoinRequests)
        assertTrue(DiscoveryTxt.endpoint("h", 1, mapOf("j" to "1")).acceptsJoinRequests)
        assertFalse(DiscoveryTxt.endpoint("h", 1, mapOf("j" to "0")).acceptsJoinRequests)
    }

    @Test fun txtRecordDefaultsAndSanitizes() {
        // Case: unknown kind, no name, a code with control characters and long-form alias keys.
        // Expected: kind OTHER, default name "Device", control chars stripped, alias "code" accepted; no invites.
        val e = DiscoveryTxt.endpoint("10.0.0.2", 1, mapOf("kind" to "toaster", "code" to "\u0007AB\u0000CD "))
        assertEquals(DeviceKind.OTHER, e.kind); assertEquals("Device", e.name); assertEquals("ABCD", e.shortCode); assertFalse(e.acceptsInvites)
        assertEquals(mapOf("v" to "2", "x" to ""), DiscoveryTxt.decodeAttributes(mapOf("v" to "2".toByteArray(), "x" to null)))
    }

    @Test fun networkRuleIsWifiOrEthernetOnly() {
        // Case: the four transport combinations a phone sees.
        // Expected: Wi-Fi or Ethernet allow sync; cellular alone never does.
        assertTrue(NetworkRule.allowed(wifi = true, ethernet = false, cellular = false))
        assertTrue(NetworkRule.allowed(wifi = false, ethernet = true, cellular = false))
        assertTrue(NetworkRule.allowed(wifi = true, ethernet = false, cellular = true))
        assertFalse(NetworkRule.allowed(wifi = false, ethernet = false, cellular = true))
    }

    private class XorCipher : SecretCipher {
        override fun seal(plain: ByteArray) = plain.map { (it.toInt() xor 0x5a).toByte() }.toByteArray() + byteArrayOf(1)
        override fun open(sealed: ByteArray) = sealed.dropLast(1).map { (it.toInt() xor 0x5a).toByte() }.toByteArray()
    }

    @Test fun secretStoreRoundTripAndNoPlaintextOnDisk() {
        // Case: set / get / overwrite / delete a secret through the sealing store.
        // Expected: values round-trip, the file never holds the plaintext or the key name, delete removes it, a missing key is null.
        val dir = Files.createTempDirectory("sec").toFile()
        val s = KeystoreSecretStore(dir, XorCipher())
        assertNull(s.get("group.key"))
        s.set("group.key", "hunter2-secret".toByteArray())
        assertEquals("hunter2-secret", String(s.get("group.key")!!))
        val files = dir.listFiles()!!.filter { it.name.endsWith(".sec") }
        assertEquals(1, files.size)
        assertFalse(String(files[0].readBytes()).contains("hunter2")); assertFalse(files[0].name.contains("group"))
        s.set("group.key", "v2".toByteArray()); assertEquals("v2", String(s.get("group.key")!!))
        s.delete("group.key"); assertNull(s.get("group.key")); assertEquals(0, dir.listFiles()!!.count { it.name.endsWith(".sec") })
    }

    @Test fun secretStoreReturnsNullForUnreadableFile() {
        // Case: the sealed file can't be opened (key lost after a restore).
        // Expected: get returns null instead of throwing.
        val dir = Files.createTempDirectory("sec2").toFile()
        val bad = object : SecretCipher { override fun seal(plain: ByteArray) = plain; override fun open(sealed: ByteArray): ByteArray = throw IllegalStateException() }
        val s = KeystoreSecretStore(dir, bad); s.set("k", byteArrayOf(1)); assertNull(s.get("k"))
    }

    @Test fun textClassifier() {
        // Case: URLs, bare domains, plain text and shell snippets.
        // Expected: http(s) kept, bare domain → https, text with spaces not a link; code markers detected.
        assertEquals("https://example.com/a", TextClassifier.link(" https://example.com/a "))
        assertEquals("https://northwind.example/pricing", TextClassifier.link("northwind.example/pricing"))
        assertNull(TextClassifier.link("hello world")); assertNull(TextClassifier.link("ftp://x.y")); assertNull(TextClassifier.link("notalink"))
        assertTrue(TextClassifier.looksLikeCode("git commit -m x && git push")); assertFalse(TextClassifier.looksLikeCode("Buy milk"))
    }

    @Test fun deviceNames() {
        // Case: device name from Settings, model fallback, replacing a generic name.
        // Expected: Settings name wins; model when blank; a blank or "Android" name becomes the bare model; the model or a chosen name is kept (null); no model → null.
        assertEquals("Wen's Pixel", DeviceNames.initial(" Wen's Pixel ", "Pixel 9"))
        assertEquals("Pixel 9", DeviceNames.initial(null, "Pixel 9"))
        assertEquals("Android", DeviceNames.initial("", ""))
        assertEquals("Pixel 9", DeviceNames.replacementForGeneric("Android", "Pixel 9"))
        assertEquals("Pixel 9", DeviceNames.replacementForGeneric(" ", " Pixel 9 "))
        assertNull(DeviceNames.replacementForGeneric("Pixel 9", "Pixel 9"))
        assertNull(DeviceNames.replacementForGeneric("Kitchen phone", "Pixel 9"))
        assertNull(DeviceNames.replacementForGeneric("Android", " "))
    }

    @Test fun manualAddress() {
        // Case: host, host:port, [v6]:port, bad input.
        // Expected: endpoints with the right host/port; null for spaces, empty or out-of-range ports.
        assertEquals("192.168.1.20" to 47600, AddressParser.parse("192.168.1.20", "47600")!!.let { it.host to it.port })
        assertEquals("10.0.0.5" to 5000, AddressParser.parse("10.0.0.5:5000", "47600")!!.let { it.host to it.port })
        assertEquals("fe80::1" to 9, AddressParser.parse("[fe80::1]:9", "")!!.let { it.host to it.port })
        assertNull(AddressParser.parse("a b", "1")); assertNull(AddressParser.parse("", "1")); assertNull(AddressParser.parse("h", "70000"))
    }

    @Test fun pastedContentToClip() {
        // Case: text, code, link, image file and document file from the clipboard.
        // Expected: Text/Code/Link clips; images become ImageData with their bytes; other files stay references.
        assertTrue(PastedContent.fromString("Buy milk")!!.asClip().content is NewClip.Content.Text)
        assertTrue(PastedContent.fromString("npm i && npm test")!!.asClip().content is NewClip.Content.Code)
        assertEquals(PastedContent.Link("https://a.example/x"), PastedContent.fromString("https://a.example/x"))
        assertNull(PastedContent.fromString("   "))
        val f = File.createTempFile("paste", ".png").apply { writeBytes(byteArrayOf(1, 2, 3)) }
        val img = PastedContent.FileCopy(f.path, "image/png").asClip().content as NewClip.Content.ImageData
        assertArrayEquals(byteArrayOf(1, 2, 3), img.bytes); assertEquals("image/png", img.mime)
        assertEquals(NewClip.Content.File(f.path, false), PastedContent.FileCopy(f.path, "application/pdf").asClip().content)
        assertEquals(PastedContent.Text("a").fingerprint(), PastedContent.Text("a").fingerprint())
        assertNotEquals(PastedContent.Text("a").fingerprint(), PastedContent.Text("b").fingerprint())
    }

    @Test fun thumbnailMath() {
        // Case: large landscape, portrait, small and degenerate sizes.
        // Expected: long side capped at 512 keeping aspect; small images untouched; zero stays zero.
        assertEquals(512 to 384, ThumbnailMath.fit(4032, 3024))
        assertEquals(288 to 512, ThumbnailMath.fit(1080, 1920))
        assertEquals(300 to 200, ThumbnailMath.fit(300, 200))
        assertEquals(0 to 0, ThumbnailMath.fit(0, 10))
    }

    @Test fun safeNames() {
        // Case: names from other apps with slashes, empty and dot names.
        // Expected: one path component, never empty or a dot name.
        assertEquals("a-b.txt", InboxNames.safe("a/b.txt", "F")); assertEquals("F", InboxNames.safe("  ", "F")); assertEquals("F", InboxNames.safe("..", "F"))
    }

    @Test fun shareNameKeepsAPictureAPicture() {
        // Case: Copy/Share/View of a received History clip. The core now hands a named file
        // ("Image.png", "Beach.jpg") but the clip's own name may be empty or lack an extension.
        // Expected: a blank name falls back to the source file's name; a name without an extension
        // gets the source's, so the FileProvider URI says image/png and pastes as a picture; a name
        // with its own extension, or a source without one (stored assets), is left alone.
        assertEquals("Image.png", ShareOut.shareName("", "Image.png"))
        assertEquals("Image.png", ShareOut.shareName(null, "Image.png"))
        assertEquals("Beach.png", ShareOut.shareName("Beach", "Beach.png"))
        assertEquals("Beach.jpg", ShareOut.shareName("Beach.jpg", "Image.png"))
        assertEquals("Notes", ShareOut.shareName("Notes", "3f9a0c1b2d"))
        assertEquals("a-b.pdf", ShareOut.shareName("a/b", "File.pdf"))
    }
}
