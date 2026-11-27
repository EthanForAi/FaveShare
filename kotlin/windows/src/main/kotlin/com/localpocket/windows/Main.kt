package com.localpocket.windows

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.window.Window
import androidx.compose.ui.window.application
import com.localpocket.core.DeviceKind
import com.localpocket.core.FileSecretStore
import com.localpocket.core.RustFaveCore
import com.localpocket.shared.state.FavoritesState
import com.localpocket.shared.theme.Fave
import com.localpocket.shared.theme.FaveSpace
import com.localpocket.shared.theme.FaveTheme
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.runBlocking
import java.io.File
import java.net.InetAddress

/**
 * Where the core keeps its data: `-Dlp.dataDir=...` (tests, a second instance), else
 * `%LOCALAPPDATA%\LocalPocket` on Windows, else a scratch folder under the temp dir — never the
 * Mac app's real ~/Library/Application Support/LocalPocket.
 */
fun dataDir(): File {
    System.getProperty("lp.dataDir")?.let { return File(it) }
    val os = System.getProperty("os.name").lowercase()
    val local = System.getenv("LOCALAPPDATA")
    return if (os.startsWith("windows") && local != null) File(local, "LocalPocket")
    else File(System.getProperty("java.io.tmpdir"), "LocalPocket-desktop-dev")
}

fun computerName(): String = System.getenv("COMPUTERNAME") ?: runCatching { InetAddress.getLocalHost().hostName }.getOrNull() ?: "Windows PC"

/**
 * Skeleton: starts the real core and shows the favorites count.
 *
 * TODO(windows agent), design §4–§5: DpapiSecretStore (CryptProtectData; the FileSecretStore
 * below is for development only); DNS-SD (DnsServiceRegister/Browse via JNA, JmDNS fallback);
 * network monitor; clipboard watcher (GetClipboardSequenceNumber, skip password-manager formats);
 * tray icon + menu, quick panel + Ctrl+Alt+V hotkey, start at login, single instance with
 * "Send to"; screens mirroring the Mac app (sidebar · list · detail, History, Devices, Settings).
 */
fun main() {
    val dir = dataDir()
    val core = RustFaveCore.start(dir, computerName(), DeviceKind.WINDOWS, FileSecretStore(File(dir, "secrets-dev")))
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    val favorites = FavoritesState(core, scope)
    application {
        Window(onCloseRequest = { runBlocking { core.shutdown() }; exitApplication() }, title = "FaveShare") {
            FaveTheme {
                val ui by favorites.ui.collectAsState()
                Column(
                    Modifier.fillMaxSize().background(Fave.colors.bg).padding(FaveSpace.xxl),
                    verticalArrangement = Arrangement.spacedBy(FaveSpace.m),
                ) {
                    BasicText("FaveShare", style = Fave.type.display(22).copy(color = Fave.colors.ink))
                    BasicText("${ui.counts?.all ?: 0} favorites", style = Fave.type.headline.copy(color = Fave.colors.ink))
                    BasicText("${core.deviceName} · ${dir.path}", style = Fave.type.small.copy(color = Fave.colors.muted))
                }
            }
        }
    }
}
