package com.localpocket.windows.platform

import com.sun.jna.Native
import com.sun.jna.platform.win32.User32
import com.sun.jna.platform.win32.WinDef
import com.sun.jna.platform.win32.WinUser
import com.sun.jna.platform.win32.Kernel32
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

/**
 * A global shortcut as Windows `RegisterHotKey` takes it: `MOD_*` flags and a virtual-key code.
 * Saved as text ("Ctrl+Alt+V"); the default is Ctrl+Alt+V (design §4: Ctrl+Shift+V pastes plain
 * text in many Windows apps). Like the Mac, a shortcut needs Ctrl or Alt (or Win): plain keys and
 * Shift-only keys would break typing.
 */
data class HotKeyShortcut(val modifiers: Int, val vk: Int, val key: String) {
    companion object {
        const val MOD_ALT = 0x0001
        const val MOD_CONTROL = 0x0002
        const val MOD_SHIFT = 0x0004
        const val MOD_WIN = 0x0008
        const val MOD_NOREPEAT = 0x4000

        val quickPanelDefault = HotKeyShortcut(MOD_CONTROL or MOD_ALT, 'V'.code, "V")

        private val named = mapOf(
            "SPACE" to (0x20 to "Space"), "ENTER" to (0x0D to "Enter"), "RETURN" to (0x0D to "Enter"), "TAB" to (0x09 to "Tab"),
            "INSERT" to (0x2D to "Insert"), "INS" to (0x2D to "Insert"), "HOME" to (0x24 to "Home"), "END" to (0x23 to "End"),
            "PAGEUP" to (0x21 to "PageUp"), "PAGEDOWN" to (0x22 to "PageDown"), "UP" to (0x26 to "Up"), "DOWN" to (0x28 to "Down"),
            "LEFT" to (0x25 to "Left"), "RIGHT" to (0x27 to "Right"), "`" to (0xC0 to "`"), "," to (0xBC to ","), "." to (0xBE to "."),
            ";" to (0xBA to ";"), "/" to (0xBF to "/"), "\\" to (0xDC to "\\"), "[" to (0xDB to "["), "]" to (0xDD to "]"),
            "-" to (0xBD to "-"), "=" to (0xBB to "="), "'" to (0xDE to "'"),
        )

        /**
         * Parses "Ctrl+Alt+V", "ctrl + shift + space", "Win+Alt+F5". Modifier names: Ctrl/Control,
         * Alt, Shift, Win/Windows/Super. Keys: A–Z, 0–9, F1–F24, the named keys above. Returns null for
         * anything else, for two keys, or without Ctrl, Alt or Win.
         */
        fun parse(text: String): HotKeyShortcut? {
            val parts = text.split('+').map { it.trim() }.filter { it.isNotEmpty() }
            if (parts.isEmpty()) return null
            var mods = 0
            var vk: Int? = null
            var label: String? = null
            for (p in parts) {
                when (p.uppercase()) {
                    "CTRL", "CONTROL" -> mods = mods or MOD_CONTROL
                    "ALT" -> mods = mods or MOD_ALT
                    "SHIFT" -> mods = mods or MOD_SHIFT
                    "WIN", "WINDOWS", "SUPER" -> mods = mods or MOD_WIN
                    else -> {
                        if (vk != null) return null
                        val k = keyFor(p) ?: return null
                        vk = k.first; label = k.second
                    }
                }
            }
            val v = vk ?: return null
            if (mods and (MOD_CONTROL or MOD_ALT or MOD_WIN) == 0) return null
            return HotKeyShortcut(mods, v, label!!)
        }

        /** Virtual-key code and label of one key name, or null. */
        fun keyFor(name: String): Pair<Int, String>? {
            val u = name.uppercase()
            if (u.length == 1 && (u[0] in 'A'..'Z' || u[0] in '0'..'9')) return u[0].code to u
            if (u.startsWith("F") && u.length in 2..3) {
                val n = u.drop(1).toIntOrNull()
                if (n != null && n in 1..24) return (0x70 + n - 1) to "F$n"
            }
            return named[u]
        }

        /**
         * From a Compose/AWT key press (AWT key code + modifiers), as the Settings recorder sees it.
         * Returns null for a bare modifier, an unsupported key, or no Ctrl/Alt/Win.
         */
        fun fromKeyPress(awtKeyCode: Int, ctrl: Boolean, alt: Boolean, shift: Boolean, meta: Boolean): HotKeyShortcut? {
            val name = awtKeyName(awtKeyCode) ?: return null
            val mods = (if (ctrl) MOD_CONTROL else 0) or (if (alt) MOD_ALT else 0) or (if (shift) MOD_SHIFT else 0) or (if (meta) MOD_WIN else 0)
            if (mods and (MOD_CONTROL or MOD_ALT or MOD_WIN) == 0) return null
            val k = keyFor(name) ?: return null
            return HotKeyShortcut(mods, k.first, k.second)
        }

        private fun awtKeyName(code: Int): String? = when (code) {
            in java.awt.event.KeyEvent.VK_A..java.awt.event.KeyEvent.VK_Z -> ('A' + (code - java.awt.event.KeyEvent.VK_A)).toString()
            in java.awt.event.KeyEvent.VK_0..java.awt.event.KeyEvent.VK_9 -> ('0' + (code - java.awt.event.KeyEvent.VK_0)).toString()
            in java.awt.event.KeyEvent.VK_F1..java.awt.event.KeyEvent.VK_F12 -> "F${code - java.awt.event.KeyEvent.VK_F1 + 1}"
            java.awt.event.KeyEvent.VK_SPACE -> "Space"
            java.awt.event.KeyEvent.VK_INSERT -> "Insert"
            java.awt.event.KeyEvent.VK_HOME -> "Home"
            java.awt.event.KeyEvent.VK_END -> "End"
            java.awt.event.KeyEvent.VK_PAGE_UP -> "PageUp"
            java.awt.event.KeyEvent.VK_PAGE_DOWN -> "PageDown"
            java.awt.event.KeyEvent.VK_BACK_QUOTE -> "`"
            java.awt.event.KeyEvent.VK_PERIOD -> "."
            java.awt.event.KeyEvent.VK_COMMA -> ","
            java.awt.event.KeyEvent.VK_SLASH -> "/"
            java.awt.event.KeyEvent.VK_SEMICOLON -> ";"
            else -> null
        }
    }

    /** "Ctrl+Alt+V" (Windows order: Ctrl, Alt, Shift, Win). Also what is saved. */
    val display: String
        get() = buildString {
            if (modifiers and MOD_CONTROL != 0) append("Ctrl+")
            if (modifiers and MOD_ALT != 0) append("Alt+")
            if (modifiers and MOD_SHIFT != 0) append("Shift+")
            if (modifiers and MOD_WIN != 0) append("Win+")
            append(key)
        }
}

/** Registers one global hotkey. False = the system refused it (another app has it). */
interface HotKeyService {
    fun register(shortcut: HotKeyShortcut, action: () -> Unit): Boolean
    fun unregister()
    fun close() = unregister()
}

/** Mac dev runs and tests: never registers a real global hotkey (remembers what it was asked). */
class NoHotKeyService : HotKeyService {
    var registered: HotKeyShortcut? = null; private set
    /** Shortcuts this fake pretends another app owns (tests). */
    val taken = mutableSetOf<HotKeyShortcut>()
    var action: (() -> Unit)? = null; private set
    override fun register(shortcut: HotKeyShortcut, action: () -> Unit): Boolean {
        if (shortcut in taken) return false
        registered = shortcut; this.action = action; return true
    }
    override fun unregister() { registered = null; action = null }
}

/**
 * `RegisterHotKey` on a dedicated thread with its own message loop (hotkeys belong to the thread
 * that registers them; WM_HOTKEY arrives in that thread's queue). Re-registration and shutdown
 * are posted to the thread as WM_APP messages.
 */
class WindowsHotKeyService : HotKeyService {
    private val u = User32.INSTANCE
    @Volatile private var threadId = 0
    @Volatile private var action: (() -> Unit)? = null
    @Volatile private var pending: HotKeyShortcut? = null
    @Volatile private var result = false
    @Volatile private var done = CountDownLatch(1)
    private val started = CountDownLatch(1)
    private val running = AtomicBoolean(true)
    private val id = 0x4C50

    private val thread = Thread({ loop() }, "FaveShare-hotkey").apply { isDaemon = true; start() }

    private fun loop() {
        threadId = Kernel32.INSTANCE.GetCurrentThreadId()
        val msg = WinUser.MSG()
        // Create the queue before anyone posts to it.
        u.PeekMessage(msg, null, 0, 0, 0)
        started.countDown()
        while (running.get() && u.GetMessage(msg, null, 0, 0) > 0) {
            when (msg.message) {
                WinUser.WM_HOTKEY -> if (msg.wParam.toInt() == id) action?.invoke()
                WM_REGISTER -> {
                    u.UnregisterHotKey(null, id)
                    val s = pending
                    result = s != null && u.RegisterHotKey(null, id, s.modifiers or HotKeyShortcut.MOD_NOREPEAT, s.vk)
                    done.countDown()
                }
                WM_UNREGISTER -> { u.UnregisterHotKey(null, id); done.countDown() }
                WM_QUIT_LOOP -> { u.UnregisterHotKey(null, id); running.set(false) }
            }
        }
    }

    private fun post(message: Int, s: HotKeyShortcut?): Boolean {
        started.await(2, TimeUnit.SECONDS)
        pending = s
        done = CountDownLatch(1)
        u.PostThreadMessage(threadId, message, WinDef.WPARAM(0), WinDef.LPARAM(0))
        done.await(2, TimeUnit.SECONDS)
        return result
    }

    @Synchronized override fun register(shortcut: HotKeyShortcut, action: () -> Unit): Boolean {
        this.action = action
        return post(WM_REGISTER, shortcut)
    }

    @Synchronized override fun unregister() { post(WM_UNREGISTER, null); action = null }

    override fun close() {
        started.await(2, TimeUnit.SECONDS)
        u.PostThreadMessage(threadId, WM_QUIT_LOOP, WinDef.WPARAM(0), WinDef.LPARAM(0))
    }

    private companion object {
        const val WM_REGISTER = 0x8001
        const val WM_UNREGISTER = 0x8002
        const val WM_QUIT_LOOP = 0x8003
    }
}

@Suppress("unused") private val keepNative = Native::class
