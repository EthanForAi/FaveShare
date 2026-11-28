package com.localpocket.android.platform

import android.content.Context
import androidx.work.*
import com.localpocket.android.FaveApp
import com.localpocket.core.SyncPhase
import kotlinx.coroutines.delay
import java.util.concurrent.TimeUnit

/**
 * Background policy (design §4, iPhone D6): sync while visible; when the app goes to the
 * background an ordinary (non-expedited) job lets the core finish the batch in flight; a periodic job (15 min,
 * Wi-Fi only) is a best-effort bonus like BGAppRefreshTask.
 */
object BackgroundSync {
    const val FINISH = "faveshare-finish"
    const val PERIODIC = "faveshare-refresh"

    fun finishInFlight(context: Context) {
        WorkManager.getInstance(context).enqueueUniqueWork(FINISH, ExistingWorkPolicy.REPLACE, finishRequest())
    }

    /** Ordinary (non-expedited) work: no foreground service, so no FOREGROUND_SERVICE_* permission. */
    fun finishRequest(): OneTimeWorkRequest = OneTimeWorkRequestBuilder<FinishSyncWorker>().build()

    fun schedulePeriodic(context: Context) {
        val req = PeriodicWorkRequestBuilder<RefreshWorker>(15, TimeUnit.MINUTES)
            .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.UNMETERED).build()).build()
        WorkManager.getInstance(context).enqueueUniquePeriodicWork(PERIODIC, ExistingPeriodicWorkPolicy.KEEP, req)
    }

    /** One short round: open the gate, sync, wait until settled or [maxMs], close it unless the app came forward. */
    suspend fun oneRound(app: FaveApp, maxMs: Long, keepGateWhileWorking: Boolean) {
        val h = app.holder ?: return
        val core = h.core
        val coord = h.coordinator
        if (!coord.networkAllowed.value) return
        if (!keepGateWhileWorking) core.setForeground(true)
        core.syncNow()
        val deadline = System.currentTimeMillis() + maxMs
        delay(2000)
        while (System.currentTimeMillis() < deadline) {
            val s = core.syncStatus()
            if (s.phase != SyncPhase.SYNCING && s.pendingChanges == 0) break
            delay(500)
        }
        if (!coord.isForeground) core.setForeground(false)
    }
}

class FinishSyncWorker(context: Context, params: WorkerParameters) : CoroutineWorker(context, params) {
    override suspend fun doWork(): Result {
        BackgroundSync.oneRound(applicationContext as FaveApp, 25_000, keepGateWhileWorking = false)
        return Result.success()
    }
}

class RefreshWorker(context: Context, params: WorkerParameters) : CoroutineWorker(context, params) {
    override suspend fun doWork(): Result {
        val app = applicationContext as FaveApp
        app.ensureStarted()
        if (app.holder?.coordinator?.isForeground == false) BackgroundSync.oneRound(app, 20_000, keepGateWhileWorking = false)
        return Result.success()
    }
}
