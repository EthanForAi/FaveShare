package com.localpocket.shared.state

import com.localpocket.core.CoreError
import com.localpocket.core.CoreEvent
import com.localpocket.core.FaveCore
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

/**
 * Base of the state holders both apps use (the Kotlin side of the Apple apps' view models).
 * Pure Kotlin + coroutines: UI-agnostic, observed as [StateFlow] from Compose
 * (`collectAsState()`), driven by method calls, refreshed from core events.
 *
 * Every holder lives in a [scope] the app owns (a ViewModel scope on Android, the window's
 * scope on Windows, the test scope in tests). Errors from user actions land in [error] as the
 * worded [CoreError] message; the UI shows and then [clearError]s it.
 */
abstract class StateHolder(protected val core: FaveCore, protected val scope: CoroutineScope) {
    private val _error = MutableStateFlow<String?>(null)
    /** The last action's error message (already worded), or null. */
    val error: StateFlow<String?> = _error.asStateFlow()

    fun clearError() { _error.value = null }

    protected fun fail(message: String?) { _error.value = message ?: "" }

    /** Runs a user action; a [CoreError] becomes [error] instead of crashing the UI. */
    protected fun action(block: suspend () -> Unit): Job = scope.launch {
        try { block() } catch (e: CoreError) { _error.value = e.message }
    }

    /** Runs a user action and returns its result, or null after setting [error]. */
    protected suspend fun <T> attempt(block: suspend () -> T): T? =
        try { block() } catch (e: CoreError) { _error.value = e.message; null }

    /**
     * Calls [reload] now and again after every event [matching] (bursts are coalesced into one
     * reload). Subscribes before returning, so no event is missed.
     */
    protected fun reloadOn(matching: (CoreEvent) -> Boolean, reload: suspend () -> Unit) {
        val trigger = Channel<Unit>(Channel.CONFLATED)
        trigger.trySend(Unit)
        scope.launch(start = CoroutineStart.UNDISPATCHED) {
            core.events().collect { if (matching(it)) trigger.trySend(Unit) }
        }
        scope.launch {
            for (t in trigger) {
                try { reload() } catch (e: CoreError) { _error.value = e.message }
            }
        }
    }
}
