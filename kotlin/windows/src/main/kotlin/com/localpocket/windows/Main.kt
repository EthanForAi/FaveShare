package com.localpocket.windows

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.*
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.draganddrop.DragAndDropEvent
import androidx.compose.ui.draganddrop.DragAndDropTarget
import androidx.compose.ui.draganddrop.dragData
import androidx.compose.ui.draganddrop.awtTransferable
import androidx.compose.foundation.draganddrop.dragAndDropTarget
import androidx.compose.ui.graphics.painter.BitmapPainter
import androidx.compose.ui.graphics.toComposeImageBitmap
import androidx.compose.ui.input.key.*
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.*
import com.localpocket.core.ActivityLog
import com.localpocket.core.DeviceKind
import com.localpocket.core.RustFaveCore
import com.localpocket.shared.theme.Fave
import com.localpocket.shared.theme.FaveTheme
import com.localpocket.windows.model.SidebarItem
import com.localpocket.windows.platform.*
import com.localpocket.windows.ui.*
import kotlinx.coroutines.*
import kotlinx.coroutines.swing.Swing
import java.awt.MouseInfo
import java.awt.datatransfer.DataFlavor
import java.io.File
import java.util.Locale
import kotlin.system.exitProcess

/**
 * FaveShare for Windows. One instance per user (a second launch hands its files — "Send to →
 * FaveShare" — to the running one and exits); starts the real core in %LOCALAPPDATA%\LocalPocket
 * (`-Dlp.dataDir` for tests and second instances); lives in the tray; the window and the quick
 * panel come and go. `--background` (the start-at-login entry) starts without the window.
 */
fun main(args: Array<String>) {
    // Hidden CI mode for the installed app (SmokeTest.kt): temp data, fake services, then exit.
    SmokeTest.parse(args.toList())?.let { exitProcess(SmokeTest.run(it)) }
    val request = LaunchRequest.parse(args.toList())
    val dir = Os.dataDir()
    val instance = SingleInstance.acquire(dir)
    if (instance == null) {
        if (SingleInstance.handOff(dir, request)) exitProcess(0)
        System.err.println("FaveShare is already running.")
        exitProcess(1)
    }
    val prefs = AppPrefs(File(dir, "windows-app.properties"))
    prefs.get(AppPrefs.LANGUAGE)?.let { Locale.setDefault(Locale.forLanguageTag(it)) }
    runBlocking { WinText.install() }
    startActivityLog(dir)
    val core = try {
        RustFaveCore.start(dir, Os.computerName(), DeviceKind.WINDOWS, platformSecretStore(dir), options = RustFaveCore.Options(modelName = Os.modelName()))
    } catch (e: Exception) {
        ActivityLog.error("start", "Core didn't start: ${e.message}")
        javax.swing.JOptionPane.showMessageDialog(null, e.message ?: t("Something went wrong. Try again."), "FaveShare", javax.swing.JOptionPane.ERROR_MESSAGE)
        instance.close()
        exitProcess(1)
    }
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Swing)
    val env = AppEnv(core, Services.platform(scope), prefs, scope, dir)
    env.mainWindowVisible = !request.background
    instance.listen { r -> scope.launch { env.handleLaunch(r) } }
    if (request.files.isNotEmpty()) scope.launch { env.library.importFiles(request.files.map(::File)) }
    env.start()
    fun shutdown() {
        env.stop()
        runBlocking { withTimeoutOrNull(3000) { core.shutdown() } }
        instance.close()
    }
    env.onRestart = {
        shutdown()
        StartAtLogin.currentExecutable()?.let { ProcessBuilder(it).start() }
        exitProcess(0)
    }
    application(exitProcessOnExit = false) {
        env.onQuit = { shutdown(); exitApplication() }
        FaveShareApp(env)
    }
    exitProcess(0)
}

/** The activity log folder (docs/activity-log.md): `<data dir>\logs`. */
fun logDir(dataDir: File): File = File(dataDir, "logs")

/** Header lines for the activity log: app, OS, device, locale, time zone. */
fun logHeader(): List<String> = ActivityLog.header(ActivityLog.HeaderInfo(
    appVersion = Version.APP, build = Version.APP, edition = if (Os.isWindows) "Windows" else "desktop dev",
    osName = System.getProperty("os.name") ?: "?", osVersion = "${System.getProperty("os.version") ?: "?"} ${System.getProperty("os.arch") ?: ""}".trim(),
    deviceModel = Os.modelName(), deviceName = Os.computerName()))

/** Starts the activity log before the core (process "app"). */
fun startActivityLog(dataDir: File): Boolean =
    ActivityLog.start(logDir(dataDir), logHeader()).also { if (it) ActivityLog.info("start", "FaveShare started (process app)") }

/** Tray menu and shortcut actions, logged as taps. */
private inline fun tapped(what: String, action: () -> Unit) { ActivityLog.ui(what); action() }

/** App icon: the pocket mark drawn with Java2D (tray, window, taskbar). */
fun appIcon(size: Int = 64, dark: Boolean = false): java.awt.image.BufferedImage {
    val img = java.awt.image.BufferedImage(size, size, java.awt.image.BufferedImage.TYPE_INT_ARGB)
    val g = img.createGraphics()
    g.setRenderingHint(java.awt.RenderingHints.KEY_ANTIALIASING, java.awt.RenderingHints.VALUE_ANTIALIAS_ON)
    g.color = java.awt.Color(if (dark) 0x8C9BFF else 0x3347D1)
    val r = (size * 0.26f * 2).toInt()
    g.fillRoundRect(0, 0, size, size, r, r)
    g.color = if (dark) java.awt.Color(0x0B0E1A) else java.awt.Color.WHITE
    g.stroke = java.awt.BasicStroke(size / 13f, java.awt.BasicStroke.CAP_ROUND, java.awt.BasicStroke.JOIN_ROUND)
    val pad = size * 0.2f
    val u = (size - 2 * pad) / 24f
    fun x(v: Float) = pad + v * u
    val p = java.awt.geom.Path2D.Float()
    p.moveTo(x(5f), x(5f)); p.lineTo(x(19f), x(5f)); p.lineTo(x(19f), x(12f))
    p.append(java.awt.geom.Arc2D.Float(x(5f), x(5f), 14 * u, 14 * u, 0f, -180f, java.awt.geom.Arc2D.OPEN), true)
    p.closePath()
    p.moveTo(x(9f), x(10f)); p.lineTo(x(12f), x(13f)); p.lineTo(x(15f), x(10f))
    g.draw(p)
    g.dispose()
    return img
}

@OptIn(ExperimentalComposeUiApi::class)
@Composable
fun ApplicationScope.FaveShareApp(env: AppEnv) {
    val icon = remember { BitmapPainter(appIcon(64).toComposeImageBitmap()) }
    val scope = rememberCoroutineScope()
    val trayState = rememberTrayState()
    var toldAboutTray by remember { mutableStateOf(env.prefs.getBool("tray.told", false)) }

    Tray(icon = icon, state = trayState, tooltip = "FaveShare, " + env.status.pill.first, onAction = { env.openMainWindow() }, menu = {
        Item(env.status.menuTitle, enabled = false, onClick = {})
        if (env.status.status.pendingChanges > 0 && env.status.peerReachable) Item(f("%lld changes sending", env.status.status.pendingChanges), enabled = false, onClick = {})
        Separator()
        Item(if (env.status.isPaused) t("Resume Sync") else t("Pause Sync"), enabled = env.status.group.hasGroup, onClick = { tapped("Tray: Pause/Resume Sync") { scope.launch { env.toggleSyncPaused() } } })
        Item(t("Sync Now"), enabled = env.status.group.hasGroup && !env.status.isPaused, onClick = { tapped("Tray: Sync Now") { scope.launch { env.core.syncNow() } } })
        Separator()
        Item(f("Open Quick Panel  %@", env.settings.hotKey.display), onClick = { tapped("Tray: Open Quick Panel") { env.showQuickPanel() } })
        Item(t("Open FaveShare"), onClick = { tapped("Tray: Open FaveShare") { env.openMainWindow() } })
        Item(t("History"), onClick = { tapped("Tray: History") { env.show(SidebarItem.History) } })
        Item(t("Settings…"), onClick = { tapped("Tray: Settings") { env.openSettings() } })
        Separator()
        Item(t("Quit FaveShare"), onClick = { env.quit() })
    })

    // Main window: closing hides it; FaveShare keeps running in the tray (like the Mac menu bar app).
    val mainState = rememberWindowState(size = DpSize(1180.dp, 760.dp), position = WindowPosition(Alignment.Center))
    Window(
        onCloseRequest = {
            env.mainWindowVisible = false
            if (!toldAboutTray) {
                toldAboutTray = true
                env.prefs.setBool("tray.told", true)
                trayState.sendNotification(Notification("FaveShare", t("FaveShare keeps running in the notification area, so History and sync keep going."), Notification.Type.Info))
            }
        },
        visible = env.mainWindowVisible,
        state = mainState,
        title = "FaveShare",
        icon = icon,
        onKeyEvent = { e -> shortcuts(env, e) },
    ) {
        window.minimumSize = java.awt.Dimension(820, 520)
        LaunchedEffect(window) {
            env.services.attention.attach(TaskbarFlash.target(window))
            window.addWindowFocusListener(object : java.awt.event.WindowAdapter() {
                override fun windowGainedFocus(e: java.awt.event.WindowEvent?) { ActivityLog.info("life", "foreground (main window focused)") }
                override fun windowLostFocus(e: java.awt.event.WindowEvent?) { ActivityLog.info("life", "background (main window lost focus)") }
            })
        }
        LaunchedEffect(env.focusRequests) { if (env.focusRequests > 0) { window.isVisible = true; window.toFront(); window.requestFocus() } }
        FaveTheme {
            var dropTargeted by remember { mutableStateOf(false) }
            val target = remember {
                object : DragAndDropTarget {
                    override fun onEntered(event: DragAndDropEvent) { dropTargeted = true }
                    override fun onExited(event: DragAndDropEvent) { dropTargeted = false }
                    override fun onEnded(event: DragAndDropEvent) { dropTargeted = false }
                    override fun onDrop(event: DragAndDropEvent): Boolean {
                        dropTargeted = false
                        val files = droppedFiles(event)
                        if (files.isEmpty()) return false
                        scope.launch { env.library.importFiles(files) }
                        return true
                    }
                }
            }
            Box(Modifier.fillMaxSize().background(Fave.colors.surface).dragAndDropTarget(shouldStartDragAndDrop = { droppedFilesAvailable(it) }, target = target)) {
                MainContent(env, dropTargeted)
            }
        }
    }

    if (env.settingsWindowVisible) {
        Window(onCloseRequest = { env.settingsWindowVisible = false }, title = t("Settings"), icon = icon,
            state = rememberWindowState(size = DpSize(640.dp, 720.dp), position = WindowPosition(Alignment.Center))) {
            FaveTheme { SettingsScreen(env, embedded = false) }
        }
    }

    if (env.quickPanelVisible) {
        val origin = remember(env.quick.presentation) {
            val pt = runCatching { MouseInfo.getPointerInfo().location }.getOrNull() ?: java.awt.Point(400, 300)
            val gc = runCatching { MouseInfo.getPointerInfo().device.defaultConfiguration }.getOrNull()
            val b = gc?.bounds ?: java.awt.Rectangle(0, 0, 1440, 900)
            val ins = gc?.let { java.awt.Toolkit.getDefaultToolkit().getScreenInsets(it) } ?: java.awt.Insets(0, 0, 0, 0)
            quickPanelOrigin(pt.x, pt.y, b.x + ins.left, b.y + ins.top, b.width - ins.left - ins.right, b.height - ins.top - ins.bottom)
        }
        Window(
            onCloseRequest = { env.hideQuickPanel() },
            state = rememberWindowState(size = DpSize(560.dp, 440.dp), position = WindowPosition(origin.first.dp, origin.second.dp)),
            undecorated = true, transparent = true, alwaysOnTop = true, resizable = false, focusable = true,
            title = t("Quick panel"), icon = icon,
        ) {
            LaunchedEffect(Unit) {
                window.toFront(); window.requestFocus()
                window.addWindowFocusListener(object : java.awt.event.WindowAdapter() {
                    override fun windowLostFocus(e: java.awt.event.WindowEvent?) { env.hideQuickPanel() }
                })
            }
            FaveTheme { Box(Modifier.fillMaxSize()) { QuickPanelContent(env) } }
        }
    }
}

private val Alignment = androidx.compose.ui.Alignment

/** Window-wide keyboard shortcuts (the Mac's ⌘ shortcuts with Ctrl). */
fun shortcuts(env: AppEnv, e: KeyEvent): Boolean {
    if (e.type != KeyEventType.KeyDown || !e.isCtrlPressed) return false
    val lib = env.library
    val handled = shortcutAction(env, lib, e)
    if (handled) ActivityLog.ui("Shortcut Ctrl+${if (e.isShiftPressed) "Shift+" else ""}${e.key.toString().removePrefix("Key: ")}")
    return handled
}

private fun shortcutAction(env: AppEnv, lib: com.localpocket.windows.model.LibraryModel, e: KeyEvent): Boolean {
    return when {
        e.key == Key.N && e.isShiftPressed -> { lib.select(SidebarItem.All); lib.beginCreateCollection(); true }
        e.key == Key.N -> { if (!lib.sidebar.showsFavorites) lib.select(SidebarItem.All); lib.showNewFavorite = true; true }
        e.key == Key.O -> { env.scope.launch { lib.importWithPicker() }; true }
        e.key == Key.Comma -> { env.openSettings(); true }
        // Go menu, as on the Mac: 1 All Favorites, 2 History, 3 Recently deleted, 4 Devices.
        e.key == Key.One -> { lib.select(SidebarItem.All); true }
        e.key == Key.Two -> { lib.select(SidebarItem.History); true }
        e.key == Key.Three -> { lib.select(SidebarItem.Trash); true }
        e.key == Key.Four -> { lib.select(SidebarItem.Devices); true }
        e.key == Key.Q -> { env.quit(); true }
        // "Save Clipboard to Favorites" (the Mac's ⇧⌘S), from any screen.
        e.key == Key.S && e.isShiftPressed -> { env.scope.launch { lib.saveClipboard(env.services.clipboardSource.snapshot()) }; true }
        e.key == Key.V && !e.isShiftPressed && lib.sidebar.showsFavorites -> {
            env.scope.launch { lib.saveClipboard(env.services.clipboardSource.snapshot()) }; true
        }
        else -> false
    }
}

@OptIn(ExperimentalComposeUiApi::class)
private fun droppedFilesAvailable(e: DragAndDropEvent): Boolean = runCatching {
    e.awtTransferable.isDataFlavorSupported(DataFlavor.javaFileListFlavor)
}.getOrDefault(false)

@OptIn(ExperimentalComposeUiApi::class)
private fun droppedFiles(e: DragAndDropEvent): List<File> = runCatching {
    @Suppress("UNCHECKED_CAST")
    (e.awtTransferable.getTransferData(DataFlavor.javaFileListFlavor) as List<File>)
}.getOrDefault(emptyList())
