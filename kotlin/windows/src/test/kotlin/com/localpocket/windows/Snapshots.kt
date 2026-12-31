package com.localpocket.windows

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.ImageComposeScene
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import com.localpocket.core.*
import com.localpocket.shared.fake.FakeCore
import com.localpocket.shared.theme.Fave
import com.localpocket.shared.theme.FaveTheme
import com.localpocket.windows.model.SidebarItem
import com.localpocket.windows.ui.MainContent
import com.localpocket.windows.ui.QuickPanelContent
import com.localpocket.windows.ui.SettingsScreen
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.swing.Swing
import kotlinx.coroutines.withContext
import org.jetbrains.skia.EncodedImageFormat
import java.io.File

/**
 * Renders the main screens against FakeCore into PNGs (the Windows counterpart of the Mac's
 * `-LPSnapshotDir`): `./gradlew :windows:snapshots` → kotlin/windows/screenshots/.
 */
fun main(args: Array<String>) {
    System.setProperty("lp.test", "true")
    val out = File(args.firstOrNull() ?: "screenshots").apply { mkdirs() }
    val w = 1180; val h = 740

    fun app(core: FakeCore = FakeCore("Ann's PC", DeviceKind.WINDOWS)): TestApp = TestApp(core)

    fun shoot(name: String, dark: Boolean, width: Int = w, height: Int = h, setup: (TestApp) -> Unit = {}, appFactory: () -> TestApp = { app() }, content: @Composable (TestApp) -> Unit = { MainContent(it.env) }) {
        val a = appFactory()
        runBlocking { withContext(Dispatchers.Swing) { setup(a) } }
        Thread.sleep(700)
        val scene = ImageComposeScene(width, height, Density(1f)) { FaveTheme(dark = dark) { content(a) } }
        repeat(6) { runBlocking { withContext(Dispatchers.Swing) { scene.render() } }; Thread.sleep(250) }
        val img = runBlocking { withContext(Dispatchers.Swing) { scene.render() } }
        File(out, "$name.png").writeBytes(img.encodeToData(EncodedImageFormat.PNG)!!.bytes)
        scene.close()
        a.env.stop()
        println("wrote ${File(out, "$name.png")}")
    }

    fun linked(): FakeCore {
        val pc = FakeCore("Ann's PC", DeviceKind.WINDOWS)
        val phone = FakeCore("Ann's iPhone", DeviceKind.IPHONE)
        FakeCore.link(pc, phone)
        return pc
    }

    // Favorites with a conflict selected (like apple/Mac/screenshots/favorites-light.png).
    shoot("favorites-light", false, appFactory = { app(linked()) }, setup = { a ->
        runBlocking {
            val id = a.core.createText("Grandma's apple pie", "Bake at 180 °C for 45 minutes, then leave it on a cooling rack for 20 minutes.", FavoriteKind.TEXT, null)
            a.fake.simulateConflict(id, "Ann's iPhone", "Bake at 175 °C for 50 minutes and cover the edges with foil after half an hour.")
            a.core.setTags(id, listOf("baking"))
            a.env.library.reload()
            a.env.library.selectItems(setOf(id))
        }
    })
    shoot("favorites-dark", true, appFactory = { app(linked()) })
    // A long text in the panel, edited there, expanded, and edited expanded; then New favorite.
    for (dark in listOf(false, true)) for (step in listOf("text-long", "text-edit", "text-expanded", "text-edit-expanded", "new-favorite")) {
        shoot("$step-${if (dark) "dark" else "light"}", dark, appFactory = { app(linked()) }, setup = { a ->
            runBlocking {
                val lib = a.env.library
                val long = (1..40).joinToString("\n") { "$it. Preheat the oven, weigh the flour and slice the apples thinly." }
                val id = a.core.createText("Baking day, step by step", long, FavoriteKind.TEXT, null)
                lib.reload()
                lib.selectItems(setOf(id))
                lib.loadDetail()
                if ("edit" in step) lib.beginEditingBody(lib.detail!!)
                if ("expanded" in step) lib.expandText(true)
                if (step == "new-favorite") lib.showNewFavorite = true
            }
        })
    }
    shoot("history-dark", true, setup = { a ->
        runBlocking {
            a.core.recordClip(NewClip(NewClip.Content.Text("Dentist Tuesday 9:00, bring the insurance card"), "Outlook"))
            a.core.recordClip(NewClip(NewClip.Content.Link("https://school.example/lunch-menu"), "Edge"))
            a.core.recordClip(NewClip(NewClip.Content.Code("winget install Git.Git"), "Windows Terminal"))
            a.core.recordClip(NewClip(NewClip.Content.Text("Gate code 4821#"), "Notepad"))
            a.env.library.select(SidebarItem.History)
        }
    })
    shoot("devices-light", false, appFactory = { app(linked()) }, setup = { it.env.library.select(SidebarItem.Devices) })
    shoot("welcome-light", false, appFactory = { app(FakeCore("Ann's PC", DeviceKind.WINDOWS, hasGroup = false)) })
    for (dark in listOf(false, true)) shoot("get-other-${if (dark) "dark" else "light"}", dark, appFactory = { app(FakeCore("Ann's PC", DeviceKind.WINDOWS, hasGroup = false)) }, setup = { a ->
        runBlocking { a.env.devices.createGroup() }
        a.env.library.select(SidebarItem.Devices)
    })
    shoot("trash-light", false, setup = { a ->
        runBlocking {
            val ids = a.core.favorites(FavoriteQuery()).take(2).map { it.id }
            a.core.delete(ids)
            a.env.library.select(SidebarItem.Trash)
        }
    })
    shoot("settings-light", false, width = 640, height = 900, content = { SettingsScreen(it.env, embedded = false) })
    shoot("quickpanel-light", false, width = 600, height = 480, setup = { it.env.showQuickPanel() }, content = {
        Box(Modifier.fillMaxSize().background(Fave.colors.bg).padding(20.dp), contentAlignment = Alignment.TopCenter) { QuickPanelContent(it.env) }
    })
    System.exit(0)
}

private typealias Dispatchers = kotlinx.coroutines.Dispatchers
