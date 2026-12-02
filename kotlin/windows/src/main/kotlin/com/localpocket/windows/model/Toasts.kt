package com.localpocket.windows.model

import com.localpocket.core.ActivityLog
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.localpocket.core.CoreError
import com.localpocket.windows.t
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** One message at a time at the bottom of the window, optionally with Undo (the Mac's ToastCenter). */
class Toasts(private val scope: CoroutineScope) {
    enum class Style { INFO, SUCCESS, WARNING, ERROR }

    data class Toast(val id: Long, val message: String, val style: Style, val hasUndo: Boolean)

    var current by mutableStateOf<Toast?>(null); private set
    /** Every message shown (tests read it; never contains clipboard content beyond titles). */
    val log = ArrayList<String>()
    var durationMs = 3600L
    var undoDurationMs = 6000L
    private var undo: (suspend () -> Unit)? = null
    private var dismissJob: Job? = null
    private var next = 0L

    fun show(message: String, style: Style = Style.INFO, undo: (suspend () -> Unit)? = null) {
        if (style == Style.WARNING || style == Style.ERROR) ActivityLog.shown(message)
        val toast = Toast(++next, message, style, undo != null)
        current = toast
        log.add(message)
        this.undo = undo
        dismissJob?.cancel()
        dismissJob = scope.launch {
            delay(if (undo == null) durationMs else undoDurationMs)
            dismiss(toast.id)
        }
    }

    fun show(error: Throwable) {
        val text = (error as? CoreError)?.message?.takeIf { it.isNotBlank() } ?: t("Something went wrong. Try again.")
        show(text, Style.ERROR)
    }

    fun dismiss(id: Long? = null) {
        if (id != null && current?.id != id) return
        current = null
        undo = null
        dismissJob?.cancel()
    }

    suspend fun performUndo() {
        val a = undo ?: return
        ActivityLog.ui("Undo")
        dismiss()
        a()
    }
}
