package com.localpocket.shared

import com.localpocket.core.*
import com.localpocket.shared.fake.FakeCore
import kotlinx.coroutines.runBlocking
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

/** FakeCore's stand-in for the core's phone-clip rule (the gates the Windows tests rely on). */
class FakeCorePhoneClipTest {
    private val clip = HistoryClip("p1", FavoriteKind.TEXT, "Pick up milk", null, 5_000, 12, "", false, false, false, fromDevice = "Ann's Pixel")

    @Test
    fun answersOnceAndHonoursTheGates() = runBlocking {
        // Case: no answer; the setting off; clipboard sharing off; History off; back on with a
        // local change at the copy time (5 000), then 1 ms before it; then asked again.
        // Expected: null ×5; the clip; then null; taken ["p1"]; asks recorded [0,0,0,0,5000,4999,0].
        val c = FakeCore("Ann's PC", DeviceKind.WINDOWS, seed = false)
        assertNull(c.takePhoneClipForClipboard(0))
        c.phoneClipAnswer = clip
        val on = c.settings()
        c.updateSettings(on.copy(desktopClipToClipboard = false)); assertNull(c.takePhoneClipForClipboard(0))
        c.updateSettings(on.copy(clipboardSync = false)); assertNull(c.takePhoneClipForClipboard(0))
        c.updateSettings(on.copy(historyEnabled = false)); assertNull(c.takePhoneClipForClipboard(0))
        c.updateSettings(on)
        assertNull(c.takePhoneClipForClipboard(5_000))
        assertEquals(clip, c.takePhoneClipForClipboard(4_999))
        assertNull(c.takePhoneClipForClipboard(0))
        assertEquals(listOf("p1"), c.phoneClipsTaken.toList())
        assertEquals(listOf(0L, 0L, 0L, 0L, 5_000L, 4_999L, 0L), c.phoneClipAsks.toList())
    }
}
