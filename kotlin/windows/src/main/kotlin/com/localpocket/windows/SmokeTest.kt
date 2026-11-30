package com.localpocket.windows

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Window
import androidx.compose.ui.window.application
import androidx.compose.ui.window.rememberWindowState
import com.localpocket.core.CoreText
import com.localpocket.core.DeviceKind
import com.localpocket.core.FavoriteQuery
import com.localpocket.core.RustFaveCore
import com.localpocket.shared.theme.Fave
import com.localpocket.shared.theme.FaveTheme
import com.localpocket.shared.xp.MiniJson
import com.localpocket.windows.platform.AppPrefs
import com.localpocket.windows.platform.Os
import com.localpocket.windows.platform.StartAtLogin
import com.localpocket.windows.platform.platformSecretStore
import com.localpocket.windows.ui.MainContent
import kotlinx.coroutines.*
import kotlinx.coroutines.swing.Swing
import java.io.BufferedReader
import java.io.File
import java.io.InputStreamReader
import java.nio.file.Files
import java.util.concurrent.TimeUnit

/**
 * Hidden smoke-test mode for the INSTALLED app (CI, `.github/workflows/windows.yml`):
 * `FaveShare.exe --smoke-test <outDir> --smoke-lp <path to lp.exe> [--smoke-timeout <s>]`.
 *
 * Uses a fresh temp data folder (never the user's), fake services (in-memory clipboard, no hotkey,
 * no Run entry, no tray), the real Rust core with the platform secret store, and shows the real main
 * window. It founds a group, lets an `lp` peer (temp dir) join, adds a text favorite and waits for it
 * on the peer, waits for the peer's favorite on the app, then writes `smoke-result.json` to outDir
 * and exits 0 (pass) or 1 (fail). `lp` has no invitation commands, so the peer joins with the core's
 * internal password + "Add my device" code (the same path as RealCoreIntegrationTest).
 */
object SmokeTest {
    data class Args(val outDir: File, val lp: File, val timeoutSeconds: Long = 150)

    const val PROBE_NAME = "FaveShare-smoke-probe.txt"

    /** Null when the smoke flags are absent (normal start); throws on incomplete flags. */
    fun parse(args: List<String>): Args? {
        val i = args.indexOf("--smoke-test")
        if (i < 0) return null
        fun value(flag: String): String? = args.indexOf(flag).takeIf { it >= 0 }?.let { args.getOrNull(it + 1) }?.takeIf { !it.startsWith("--") }
        val out = value("--smoke-test") ?: throw IllegalArgumentException("--smoke-test needs an output folder")
        val lp = value("--smoke-lp") ?: throw IllegalArgumentException("--smoke-lp needs the path to lp.exe")
        val t = value("--smoke-timeout")?.let { it.toLongOrNull() ?: throw IllegalArgumentException("--smoke-timeout needs seconds") } ?: 150
        return Args(File(out), File(lp), t)
    }

    /** Results file: `{"pass", "steps": [{name, ok, ms, detail}], "error", "versions": {...}}`. */
    class Report {
        val steps = ArrayList<Map<String, Any?>>()
        var error: String? = null
        val versions = linkedMapOf<String, Any?>(
            "app" to Version.APP,
            "java" to System.getProperty("java.version"),
            "os" to System.getProperty("os.name") + " " + System.getProperty("os.version"),
            "arch" to System.getProperty("os.arch"),
            // How this install starts itself (Run entry, Send to, Restart): the install's FaveShare.exe,
            // or the execution alias for a Microsoft Store install. CI checks it per installer kind.
            "executable" to StartAtLogin.currentExecutable(),
            "store" to (System.getProperty("jpackage.app-path")?.let(StartAtLogin::isStoreInstall) ?: false),
        )
        val pass get() = error == null && steps.isNotEmpty() && steps.all { it["ok"] == true }

        suspend fun <T> step(name: String, body: suspend () -> T): T {
            val start = System.currentTimeMillis()
            try {
                val r = body()
                steps.add(linkedMapOf("name" to name, "ok" to true, "ms" to System.currentTimeMillis() - start, "detail" to r?.toString()))
                return r
            } catch (e: Throwable) {
                steps.add(linkedMapOf("name" to name, "ok" to false, "ms" to System.currentTimeMillis() - start, "detail" to (e.message ?: e.toString())))
                throw e
            }
        }

        fun json(): String = MiniJson.write(linkedMapOf("pass" to pass, "steps" to steps, "error" to error, "versions" to versions))

        fun writeTo(dir: File): File {
            dir.mkdirs()
            return File(dir, "smoke-result.json").also { it.writeText(json()) }
        }
    }

    fun run(a: Args): Int {
        val report = Report()
        val data = Files.createTempDirectory("faveshare-smoke-").toFile()
        // A file written straight into %LOCALAPPDATA%: CI checks it is at the real path, which proves
        // the Store package writes to the same folders as the installer (no file-system virtualization).
        if (Os.isWindows) System.getenv("LOCALAPPDATA")?.let { local ->
            runCatching { File(local, PROBE_NAME).writeText(Version.APP) }.onSuccess { report.versions["probe"] = File(local, PROBE_NAME).path }
        }
        val procs = ArrayList<Process>()
        var core: RustFaveCore? = null
        val log = File(a.outDir.apply { mkdirs() }, "smoke-app.log")
        fun note(s: String) = runCatching { log.appendText("${System.currentTimeMillis()} $s\n") }
        try {
            runBlocking {
                withTimeout(a.timeoutSeconds * 1000) { flow(a, report, data, procs, ::note) { core = it } }
            }
        } catch (e: Throwable) {
            report.error = e.message ?: e.toString()
            note("failed: ${e.stackTraceToString()}")
        } finally {
            for (p in procs) { runCatching { p.outputStream.close() }; if (!p.waitFor(5, TimeUnit.SECONDS)) p.destroyForcibly() }
            runBlocking { runCatching { withTimeoutOrNull(5000) { core?.shutdown() } } }
            report.writeTo(a.outDir)
            data.deleteRecursively()
        }
        return if (report.pass) 0 else 1
    }

    private suspend fun flow(a: Args, r: Report, data: File, procs: MutableList<Process>, note: (String) -> Unit, started: (RustFaveCore) -> Unit) {
        check(a.lp.isFile) { "lp not found: ${a.lp}" }
        val appDir = File(data, "app").apply { mkdirs() }
        CoreText.translator = { it }
        WinText.installAdapters("en")
        val core = r.step("start the core") {
            RustFaveCore.start(appDir, "Smoke PC", DeviceKind.WINDOWS, platformSecretStore(appDir),
                options = RustFaveCore.Options(networkAllowed = true, modelName = Os.modelName())).also(started)
        }.also { r.steps.last().let { m -> (m as MutableMap<String, Any?>)["detail"] = "device ${it.deviceId}" } }
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Swing)
        val env = AppEnv(core, Services.fakes(), AppPrefs(null), scope, appDir)
        env.start(startSync = false)

        // The real main window (Compose on AWT/Skia on this PC) in its own thread; the flow goes on meanwhile.
        val shown = CompletableDeferred<String>()
        val ui = Thread {
            runCatching {
                application(exitProcessOnExit = false) {
                    Window(onCloseRequest = {}, title = "FaveShare", state = rememberWindowState(size = DpSize(1180.dp, 760.dp))) {
                        LaunchedEffect(Unit) { delay(500); shown.complete("${window.isShowing} ${window.width}x${window.height}") }
                        FaveTheme { Box(Modifier.fillMaxSize().background(Fave.colors.surface)) { MainContent(env) } }
                    }
                    LaunchedEffect(Unit) { while (!uiDone) delay(100); exitApplication() }
                }
            }.onFailure { shown.completeExceptionally(it) }
        }.apply { isDaemon = true; start() }
        try {
            r.step("show the main window") {
                val s = withTimeout(30_000) { shown.await() }
                check(s.startsWith("true")) { "window not showing: $s" }
                s
            }
            r.step("create a group") { env.devices.createGroup("Smoke")?.let { error(it) }; check(core.groupState().hasGroup); "ok" }
            val pw = core.revealPassword()!!
            val port = core.discoveryInfo()!!.port
            val code = core.newDeviceCode()
            val peer = File(data, "peer").apply { mkdirs() }
            fun lp(vararg args: String): String {
                val p = ProcessBuilder(listOf(a.lp.path, "--dir", peer.path, "--json") + args).start()
                val err = StringBuilder()
                val t = Thread { err.append(p.errorStream.bufferedReader().readText()) }.apply { start() }
                val out = p.inputStream.bufferedReader().readText()
                check(p.waitFor(60, TimeUnit.SECONDS)) { "lp ${args.toList()} hung" }
                t.join(2000)
                check(p.exitValue() == 0) { "lp ${args.toList()} failed: $err" }
                return out.trim()
            }
            r.step("peer joins (password + Add my device code)") {
                lp("init", "--name", "Smoke peer")
                val j = lp("join", "127.0.0.1:$port", "--password", pw, "--code", code)
                check(j.contains("\"joined\":true")) { "join: $j" }
                "joined"
            }
            val peerPort = r.step("peer serves") {
                val p = ProcessBuilder(a.lp.path, "--dir", peer.path, "--json", "serve", "--peer", "127.0.0.1:$port", "--until-stdin-closes").start()
                procs.add(p)
                val reader = BufferedReader(InputStreamReader(p.inputStream))
                val first = reader.readLine() ?: error("lp serve exited")
                Thread { runCatching { while (true) note("lp serve: " + (reader.readLine() ?: break)) } }.apply { isDaemon = true; start() }
                Thread { runCatching { p.errorStream.bufferedReader().readText().let { note("lp serve stderr: $it") } } }.apply { isDaemon = true; start() }
                Regex("\"listening\":(\\d+)").find(first)?.groupValues?.get(1)?.toInt() ?: error("not the listening line: $first")
            }
            core.addPeer("127.0.0.1", peerPort)
            r.step("peer online") { waitUntil { core.syncStatus().onlinePeers >= 1 }; "${core.groupState().members.size} devices" }
            val mine = r.step("add a text favorite") { env.library.createText("Smoke", "Hello from the installed app", null) ?: error("not created") }
            r.step("favorite arrives on the peer") { waitUntil { lp("list").contains("\"id\":\"$mine\"") }; mine }
            val theirs = r.step("peer adds a favorite") {
                Regex("\"id\":\"([0-9a-f]+)\"").find(lp("add-text", "Hello from the peer", "--title", "Peer"))?.groupValues?.get(1) ?: error("no id")
            }
            r.step("peer's favorite arrives in the app") {
                waitUntil { core.favorites(FavoriteQuery()).any { it.id == theirs } }
                check(core.favorite(theirs).body == "Hello from the peer")
                env.library.reload()
                theirs
            }
            r.step("the window is still up") { delay(1000); check(ui.isAlive) { "UI thread ended" }; "ok" }
        } finally {
            uiDone = true
            env.stop()
            scope.cancel()
            ui.join(5000)
        }
    }

    @Volatile private var uiDone = false

    private suspend fun waitUntil(seconds: Long = 60, check: suspend () -> Boolean) {
        val deadline = System.currentTimeMillis() + seconds * 1000
        while (!runCatching { check() }.getOrDefault(false)) {
            if (System.currentTimeMillis() > deadline) throw IllegalStateException("timed out after $seconds s")
            delay(200)
        }
    }
}
