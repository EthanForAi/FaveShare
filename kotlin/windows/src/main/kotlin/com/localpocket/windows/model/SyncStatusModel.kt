package com.localpocket.windows.model

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.localpocket.core.DeviceInfo
import com.localpocket.core.DeviceKind
import com.localpocket.core.FaveCore
import com.localpocket.core.GroupState
import com.localpocket.core.SyncPhase
import com.localpocket.core.SyncStatus
import com.localpocket.windows.f
import com.localpocket.windows.t

/** Sync status words for the toolbar pill, tray menu and toasts (the Mac's SyncStatusModel). */
class SyncStatusModel(private val core: FaveCore) {
    var status by mutableStateOf(SyncStatus(SyncPhase.NO_GROUP, 0, 0, 0)); private set
    var group by mutableStateOf(GroupState(false, emptyList(), false, false)); private set
    var settingsPaused by mutableStateOf(false); private set

    suspend fun refresh() {
        val s = runCatching { core.syncStatus() }.getOrNull()
        val g = runCatching { core.groupState() }.getOrNull()
        val settings = runCatching { core.settings() }.getOrNull()
        if (s != null) status = s
        if (g != null) group = g
        if (settings != null) settingsPaused = settings.syncPaused
    }

    val otherDevices: List<DeviceInfo> get() = group.members.filter { !it.isThisDevice }
    val isPaused: Boolean get() = status.phase == SyncPhase.PAUSED || settingsPaused

    val peerKindName: String?
        get() {
            val others = otherDevices
            if (others.isEmpty()) return null
            if (others.size > 1) return t("other devices")
            return kindName(others[0].kind)
        }

    val peerReachable: Boolean
        get() {
            if (!group.hasGroup || isPaused) return false
            return when (status.phase) {
                SyncPhase.IDLE, SyncPhase.SYNCING -> status.onlinePeers > 0 || otherDevices.any { it.online }
                else -> false
            }
        }

    enum class Tone { GOOD, BUSY, WARN, QUIET }

    val pill: Pair<String, Tone>
        get() {
            if (group.removedFromGroup) return t("Removed from group") to Tone.WARN
            if (!group.hasGroup) return t("Sync not set up") to Tone.QUIET
            if (isPaused) return t("Sync paused") to Tone.QUIET
            when (status.phase) {
                SyncPhase.OFFLINE -> return t("Offline") to Tone.WARN
                SyncPhase.WAITING_FOR_WIFI -> return t("Waiting for Wi-Fi") to Tone.WARN
                SyncPhase.NO_GROUP -> return t("Sync not set up") to Tone.QUIET
                else -> {}
            }
            val others = otherDevices
            val first = others.firstOrNull() ?: return t("No other devices yet") to Tone.QUIET
            val online = others.filter { it.online }
            if (peerReachable) {
                val here = online.ifEmpty { others }
                val name = if (here.size == 1) here[0].name else f("%lld devices", here.size)
                if (status.phase == SyncPhase.SYNCING) return f("Syncing with %@", name) to Tone.BUSY
                return f("%@ nearby", name) to Tone.GOOD
            }
            val name = if (others.size == 1) first.name else f("%lld devices", others.size)
            return f("%@ away", name) to Tone.WARN
        }

    val menuTitle: String
        get() {
            if (group.removedFromGroup) return t("This Mac was removed from its sync group")
            if (!group.hasGroup) return t("Sync is not set up")
            if (isPaused) return t("Sync is paused")
            if (status.phase == SyncPhase.OFFLINE || status.phase == SyncPhase.WAITING_FOR_WIFI) return t("Waiting for Wi-Fi or Ethernet")
            val kind = peerKindName ?: return t("No other devices yet")
            if (!peerReachable) {
                return if (status.pendingChanges > 0) f("%lld changes waiting for your %@", status.pendingChanges, kind) else f("Your %@ is away", kind)
            }
            if (status.phase == SyncPhase.SYNCING) return f("Syncing with your %@…", kind)
            return f("Up to date with your %@", kind)
        }

    val savedMessage: String
        get() {
            val kind = peerKindName
            if (!group.hasGroup || kind == null) return t("Saved to Favorites")
            return if (peerReachable) f("Saved. On its way to your %@.", kind) else f("Saved. It will reach your %@ on Wi-Fi.", kind)
        }

    private val hasPeers get() = group.hasGroup && peerKindName != null

    val deleteExplanation: String
        get() = if (hasPeers) f("It leaves your Mac and your %@. You can restore it from Recently deleted for 30 days.", peerKindName!!)
        else t("It moves to Recently deleted. You can restore it for 30 days.")

    val deletedToast: String get() = if (hasPeers) t("Deleted on all your devices") else t("Moved to Recently deleted")
    val restoredToast: String get() = if (hasPeers) t("Restored on all your devices") else t("Restored")
    val deleteButtonTitle: String get() = if (hasPeers) t("Delete on all devices") else t("Delete")

    companion object {
        fun kindName(kind: DeviceKind): String = when (kind) {
            DeviceKind.MAC -> t("Mac")
            DeviceKind.IPHONE -> t("iPhone")
            DeviceKind.IPAD -> t("iPad")
            DeviceKind.WINDOWS -> t("PC")
            DeviceKind.ANDROID -> t("Android phone")
            DeviceKind.OTHER -> t("device")
        }
    }
}
