package com.localpocket.core

import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertEquals

/**
 * Byte sizes read the same on Android and Windows as on the Mac and iPhone (Foundation's
 * ByteCountFormatter, countStyle .file). Regression: Android/Windows showed "524 MB" where the
 * Mac shows "524.3 MB", because MB lost its decimal at 10 MB and above.
 */
class BytesTest {
    @AfterTest fun reset() { CoreText.decimalSeparator = '.' }

    /** Output of `ByteCountFormatter(.file)` on macOS 26 (en_US) for each value, captured with swift. */
    private val apple = listOf(
        0L to "Zero KB",
        1L to "1 byte",
        2L to "2 bytes",
        999L to "999 bytes",
        1000L to "1 KB",
        1001L to "1 KB",
        1499L to "1 KB",
        1500L to "2 KB",
        1501L to "2 KB",
        9999L to "10 KB",
        10000L to "10 KB",
        99499L to "99 KB",
        99500L to "100 KB",
        999000L to "999 KB",
        999499L to "999 KB",
        999500L to "1 MB",
        999999L to "1 MB",
        1000000L to "1 MB",
        1049999L to "1 MB",
        1050000L to "1.1 MB",
        1500000L to "1.5 MB",
        9950000L to "10 MB",
        9999999L to "10 MB",
        10000000L to "10 MB",
        12000000L to "12 MB",
        12340000L to "12.3 MB",
        99950000L to "100 MB",
        524288000L to "524.3 MB",
        999949999L to "999.9 MB",
        999950000L to "1 GB",
        1000000000L to "1 GB",
        1004999999L to "1 GB",
        1005000000L to "1.01 GB",
        1500000000L to "1.5 GB",
        2000000000L to "2 GB",
        12345678901L to "12.35 GB",
        999994999999L to "999.99 GB",
        999995000000L to "1 TB",
        1000000000000L to "1 TB",
        1234567890123L to "1.23 TB",
        1000000000000000L to "1 PB",
        1234567890123456L to "1.23 PB",
        1000000000000000000L to "1 EB",
        Long.MAX_VALUE to "9.22 EB",
        -1L to "-1 byte",
        -1500L to "-2 KB",
        -524288000L to "-524.3 MB",
        -2L to "-2 bytes",
    )

    @Test
    fun matchesApplesByteCountFormatterValueForValue() {
        // Case: every value in the captured table, including unit boundaries, half-up rounding,
        // carries into the next unit, Long.MAX_VALUE and negatives.
        // Expected: exactly Apple's string for each one.
        for ((n, want) in apple) assertEquals(want, CoreText.defaultBytes(n), "bytes=$n")
    }

    @Test
    fun usesTheInstalledDecimalSeparator() {
        // Case: a region with a decimal comma (de_DE, fr_FR, …) is installed at app start.
        // Expected: "524,3 MB" / "1,01 GB" like Apple in those regions; whole numbers are unchanged.
        CoreText.decimalSeparator = ','
        assertEquals("524,3 MB", CoreText.defaultBytes(524_288_000))
        assertEquals("1,01 GB", CoreText.defaultBytes(1_005_000_000))
        assertEquals("2 KB", CoreText.defaultBytes(1500))
        assertEquals("999 bytes", CoreText.defaultBytes(999))
    }

    @Test
    fun bytesGoesThroughTheInstalledFormatter() {
        // Case: CoreText.bytes with the default formatter (what Android Fmt.bytes and Windows Fmt.bytes call).
        // Expected: the Apple-matching default.
        assertEquals("524.3 MB", CoreText.bytes(524_288_000))
    }
}
