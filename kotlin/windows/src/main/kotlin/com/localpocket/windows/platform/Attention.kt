package com.localpocket.windows.platform

import com.sun.jna.Native
import com.sun.jna.platform.win32.User32
import com.sun.jna.platform.win32.WinDef
import com.sun.jna.platform.win32.WinUser

/**
 * Asks for the user's attention when an invitation or a join request arrives (they last two
 * minutes). The Mac bounces the Dock icon (NSApp.requestUserAttention); Windows often blocks a
 * background app from taking the focus, so the taskbar button flashes instead ([TaskbarFlash]).
 */
interface AttentionRequester {
    /** The main window, once it exists. */
    fun attach(target: FlashTarget) {}
    fun request()
}

/** The window to flash: whether it has the focus now, and the flash itself. */
interface FlashTarget {
    val isFocused: Boolean
    fun flash()
}

/** Dev runs on the Mac, tests and the smoke test: nothing to flash. */
class NoAttention : AttentionRequester {
    override fun request() {}
}

/** Tests: counts the requests. */
class RecordingAttention : AttentionRequester {
    @Volatile var requests = 0; private set
    override fun request() { requests++ }
}

/**
 * Flashes the main window's taskbar button until the window comes to the front
 * (FLASHW_ALL | FLASHW_TIMERNOFG). A no-op off Windows, before the window exists, and when the
 * window has the focus. [later] runs the check after the window was shown and brought forward
 * (the app asks for that at the same time), so a window that got the focus is not flashed.
 */
class TaskbarFlash(
    private val onWindows: Boolean = Os.isWindows,
    private val later: (() -> Unit) -> Unit = { block -> swingLater(400, block) },
) : AttentionRequester {
    @Volatile private var target: FlashTarget? = null

    override fun attach(target: FlashTarget) { this.target = target }

    override fun request() {
        if (!onWindows) return
        val t = target ?: return
        later { if (!t.isFocused) runCatching { t.flash() } }
    }

    companion object {
        private fun swingLater(ms: Int, block: () -> Unit) {
            javax.swing.Timer(ms) { block() }.apply { isRepeats = false; start() }
        }

        /** The [FlashTarget] for an AWT window (the Compose main window). Calls User32 only on Windows. */
        fun target(window: java.awt.Window): FlashTarget = object : FlashTarget {
            override val isFocused: Boolean get() = window.isFocused
            override fun flash() {
                if (!Os.isWindows || !window.isDisplayable) return
                val info = WinUser.FLASHWINFO()
                info.hWnd = WinDef.HWND(Native.getComponentPointer(window))
                info.dwFlags = WinUser.FLASHW_ALL or WinUser.FLASHW_TIMERNOFG
                info.uCount = 0
                info.dwTimeout = 0
                info.cbSize = info.size()
                User32.INSTANCE.FlashWindowEx(info)
            }
        }
    }
}
