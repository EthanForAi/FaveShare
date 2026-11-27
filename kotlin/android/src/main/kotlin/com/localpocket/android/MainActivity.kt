package com.localpocket.android

import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.lifecycle.lifecycleScope
import com.localpocket.core.DeviceKind
import com.localpocket.core.FileSecretStore
import com.localpocket.core.RustFaveCore
import com.localpocket.shared.state.FavoritesState
import com.localpocket.shared.theme.Fave
import com.localpocket.shared.theme.FaveSpace
import com.localpocket.shared.theme.FaveTheme
import com.localpocket.shared.theme.FaveType
import java.io.File

/**
 * Skeleton: starts the real core and shows the favorites count.
 *
 * TODO(android agent), design §4–§5:
 * - Own the core in an Application-scoped holder (not the activity); FaveAppState for the screens.
 * - KeystoreSecretStore (Android Keystore AES-256-GCM, ciphertext in noBackupFilesDir) instead of
 *   the development FileSecretStore below.
 * - NsdManager register/discover/resolve + multicast lock → core.peersChanged / discoveryInfo.
 * - ConnectivityManager callback → setNetworkAllowed (Wi-Fi / Ethernet); lifecycle → setForeground.
 * - Device name from Settings.Global.DEVICE_NAME; Play Billing behind SubscriptionState.Billing.
 * - Screens mirroring the iPhone app (tabs Favorites · History · Devices), share target, thumbnails.
 */
class MainActivity : ComponentActivity() {
    private var core: RustFaveCore? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val dataDir = File(noBackupFilesDir, "LocalPocket")
        val c = RustFaveCore.start(
            dataDir, Build.MODEL ?: "Android", DeviceKind.ANDROID,
            FileSecretStore(File(noBackupFilesDir, "secrets-dev")),
        )
        core = c
        val favorites = FavoritesState(c, lifecycleScope)
        setContent {
            FaveTheme(type = FaveType(scale = 1.3f)) {
                val ui by favorites.ui.collectAsState()
                Column(
                    Modifier.fillMaxSize().background(Fave.colors.bg).padding(FaveSpace.xxl),
                    verticalArrangement = Arrangement.spacedBy(FaveSpace.m),
                ) {
                    BasicText("FaveShare", style = Fave.type.display(28).copy(color = Fave.colors.ink))
                    BasicText("${ui.counts?.all ?: 0} favorites", style = Fave.type.headline.copy(color = Fave.colors.ink))
                    BasicText("${c.deviceName} · core ${RustFaveCore.coreVersion()}", style = Fave.type.small.copy(color = Fave.colors.muted))
                }
            }
        }
    }

    override fun onDestroy() {
        super.onDestroy()
        // TODO(android agent): the Application-scoped holder shuts the core down, not the activity.
        val c = core ?: return
        if (isFinishing) kotlinx.coroutines.runBlocking { c.shutdown() }
    }
}
