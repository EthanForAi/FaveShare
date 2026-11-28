package com.localpocket.android.platform

import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Context
import android.content.pm.ServiceInfo
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.work.*
import com.localpocket.android.FaveApp
import com.localpocket.android.R
import com.localpocket.android.l10n.t
import com.localpocket.core.SyncPhase
import kotlinx.coroutines.delay
import java.util.concurrent.TimeUnit

/**
 * Background policy (design §4, iPhone D6): sync while visible; when the app goes to the
 * background an expedited job lets the core finish the batch in flight; a periodic job (15 min,
 * Wi-Fi only) is a best-effort bonus like BGAppRefreshTask.
 */
object BackgroundSync {
    const val FINISH = "faveshare-finish"
    const val PERIODIC = "faveshare-refresh"
    const val CHANNEL = "sync"

    fun finishInFlight(context: Context) {
        val req = OneTimeWorkRequestBuilder<FinishSyncWorker>()
            .setExpedited(OutOfQuotaPolicy.RUN_AS_NON_EXPEDITED_WORK_REQUEST).build()
        WorkManager.getInstance(context).enqueueUniqueWork(FINISH, ExistingWorkPolicy.REPLACE, req)
    }

    fun schedulePeriodic(context: Context) {
        val req = PeriodicWorkRequestBuilder<RefreshWorker>(15, TimeUnit.MINUTES)
            .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.UNMETERED).build()).build()
        WorkManager.getInstance(context).enqueueUniquePeriodicWork(PERIODIC, ExistingPeriodicWorkPolicy.KEEP, req)
    }

    fun foregroundInfo(context: Context): ForegroundInfo {
        val nm = context.getSystemService(NotificationManager::class.java)
        if (Build.VERSION.SDK_INT >= 26) nm.createNotificationChannel(NotificationChannel(CHANNEL, t("Sync"), NotificationManager.IMPORTANCE_MIN))
        val n = NotificationCompat.Builder(context, CHANNEL).setSmallIcon(R.drawable.ic_stat_sync).setContentTitle(t("Finishing sync…"))
            .setPriority(NotificationCompat.PRIORITY_MIN).setOngoing(true).build()
        return if (Build.VERSION.SDK_INT >= 29) ForegroundInfo(42, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC) else ForegroundInfo(42, n)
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
    override suspend fun getForegroundInfo(): ForegroundInfo = BackgroundSync.foregroundInfo(applicationContext)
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
