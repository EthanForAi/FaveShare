package com.localpocket.windows

import com.localpocket.core.DeviceKind
import com.localpocket.core.MemorySecretStore
import com.localpocket.core.RustFaveCore
import com.localpocket.shared.xp.XpAgent
import com.localpocket.windows.platform.AppPrefs
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import kotlin.system.exitProcess

/**
 * The Windows app as a cross-platform test device on the Mac JVM (scripts/xp/, `./gradlew :windows:xpAgent`):
 * the real core (darwin dylib, Windows kind, desktop profile) in a scratch folder with in-memory
 * secrets, the app's `AppEnv` (models, sync coordinator) with [Services.fakes] — memory clipboard,
 * no hotkey, no DNS-SD — and no window, so nothing touches the Mac's pasteboard or takes focus.
 * Peers come from the conductor (`addPeer`). Lives in the test source set: never shipped.
 *
 * Args: `<dataDir> <xpDir> <deviceName> <listenPort>`.
 */
fun main(args: Array<String>) {
    require(args.size >= 4) { "usage: XpDesktopAgent <dataDir> <xpDir> <deviceName> <listenPort>" }
    val dataDir = File(args[0])
    val xpDir = File(args[1])
    dataDir.deleteRecursively()
    val core = RustFaveCore.start(dataDir, args[2], DeviceKind.WINDOWS, MemorySecretStore(), RustFaveCore.Profile.DESKTOP,
        RustFaveCore.Options(listenPort = args[3].toInt(), modelName = "QA PC"))
    val dispatcher = Executors.newSingleThreadExecutor { r -> Thread(r, "xp-ui").apply { isDaemon = true } }.asCoroutineDispatcher()
    val scope = CoroutineScope(SupervisorJob() + dispatcher)
    val env = AppEnv(core, Services.fakes(), AppPrefs(null), scope, dataDir)
    env.mainWindowVisible = false
    val quit = CountDownLatch(1)
    runBlocking(dispatcher) { env.start(startSync = true) }
    val agent = XpAgent(xpDir, core, "windows", scope, onChange = { env.refreshAll(); env.library.reload() }, extra = { op, _ ->
        when (op) {
            // How the Windows app shows each member (Devices model rows).
            "kinds" -> { env.refreshAll(); env.devices.group.members.map { mapOf("id" to it.id, "kind" to it.kind.wireName, "line" to it.status) } }
            "clipboard" -> mapOf("fake" to (env.services.clipboardSource is com.localpocket.windows.platform.MemoryClipboard), "watching" to env.services.watchClipboard)
            else -> null
        }
    })
    agent.onQuit = { quit.countDown() }
    agent.start()
    println("xp desktop agent: core ${core.deviceId} on port ${args[3]}, commands in $xpDir")
    quit.await()
    Thread.sleep(300)
    agent.stop()
    env.stop()
    runBlocking { withTimeoutOrNull(3000) { core.shutdown() } }
    exitProcess(0)
}
