package com.localpocket.shared

import com.localpocket.core.*
import com.localpocket.shared.fake.FakeCore
import kotlinx.coroutines.runBlocking
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

/** FakeCore's stand-in for the core's desktop-clip rule (the gates the app tests rely on). */
class FakeCoreDesktopClipTest {
    private val clip = HistoryClip("c1", FavoriteKind.TEXT, "Dinner at 7", null, 1, 11, "", false, false, false, fromDevice = "Ann's Mac")

    @Test
    fun answersUntilAppliedAndHonoursTheGates() = runBlocking {
        // Case: no answer set; an answer set; desktopClipToClipboard off; clipboardSync off; History off; back on;
        // marked applied (twice).
        // Expected: null; the answer; null; null; null; the answer; then null forever; applied list ["c1"]; 7 asks.
        val c = FakeCore("Pixel", DeviceKind.ANDROID, seed = false)
        assertNull(c.desktopClipForClipboard())
        val d = DesktopClip(clip, DesktopClipAction.Text)
        c.desktopClipAnswer = d
        assertEquals(d, c.desktopClipForClipboard())
        val on = c.settings()
        c.updateSettings(on.copy(desktopClipToClipboard = false)); assertNull(c.desktopClipForClipboard())
        c.updateSettings(on.copy(clipboardSync = false)); assertNull(c.desktopClipForClipboard())
        c.updateSettings(on.copy(historyEnabled = false)); assertNull(c.desktopClipForClipboard())
        c.updateSettings(on); assertEquals(d, c.desktopClipForClipboard())
        c.markDesktopClipApplied("c1"); c.markDesktopClipApplied("c1")
        assertNull(c.desktopClipForClipboard())
        assertEquals(listOf("c1"), c.desktopClipsApplied.toList())
        assertEquals(7, c.desktopClipAsks)
        // Expected: the setting defaults to on and survives a settings round trip.
        assertEquals(true, Settings().desktopClipToClipboard)
        c.updateSettings(on.copy(desktopClipToClipboard = false))
        assertEquals(false, c.settings().desktopClipToClipboard)
    }
}
