package com.localpocket.android.platform

import android.content.Context
import com.localpocket.shared.state.ReviewUnlock

/** Remembers that a Play review code was accepted (the date is re-checked by [ReviewUnlock]). */
class ReviewPrefs(context: Context) : ReviewUnlock.Store {
    private val prefs = context.getSharedPreferences("review", Context.MODE_PRIVATE)
    override var accepted: Boolean
        get() = prefs.getBoolean("accepted", false)
        set(v) { prefs.edit().putBoolean("accepted", v).apply() }
}
