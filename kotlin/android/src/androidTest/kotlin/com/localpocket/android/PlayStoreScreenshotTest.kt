package com.localpocket.android

import android.graphics.Bitmap
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import com.localpocket.android.model.AppTab
import com.localpocket.core.DeviceKind
import com.localpocket.core.FavoriteKind
import com.localpocket.core.FavoriteQuery
import com.localpocket.shared.fake.FakeCore
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File

/**
 * Google Play phone screenshots (release/google-play/images/phone): the sample family library on a
 * team with one teammate. Sample names only (no real device names or addresses).
 *   adb pull /sdcard/Android/data/com.localpocket.android/files/play-screenshots
 */
@RunWith(AndroidJUnit4::class)
class PlayStoreScreenshotTest {
    @get:Rule val rule = createComposeRule()
    private val out = File(InstrumentationRegistry.getInstrumentation().targetContext.getExternalFilesDir(null), "play-screenshots").apply { mkdirs() }

    private fun shot(name: String) {
        rule.waitForIdle()
        Thread.sleep(800)
        val f = File(out, "$name.png")
        InstrumentationRegistry.getInstrumentation().uiAutomation.takeScreenshot().let { bmp -> f.outputStream().use { bmp.compress(Bitmap.CompressFormat.PNG, 100, it) } }
        assertTrue(f.length() > 0)
    }

    @Test fun storeScreens() {
        // Case: family sample library, this phone plus a Mac, and a teammate (Mei) with two devices.
        // Expected: Favorites, Devices (with the team), a favorite's detail and a Team collection are saved as PNGs.
        val mac = FakeCore("Wei's MacBook", DeviceKind.MAC, seed = false)
        val core = FakeCore("Wei's Pixel", DeviceKind.ANDROID)
        FakeCore.link(core, mac)
        core.addTeammate("Mei", "Mei's iPhone" to DeviceKind.IPHONE, "Mei's PC" to DeviceKind.WINDOWS)
        runBlocking {
            core.setPersonName("Wei")
            // Family sample items instead of the ones showing a password or an address on the network.
            val all = core.favorites(FavoriteQuery())
            core.delete(all.filter { it.title.startsWith("Wi-Fi") || it.title.startsWith("Router") }.map { it.id })
            val recipes = core.collections().first { it.name == "Recipes" }.id
            core.createText("Grandma's apple pie", "Grandma's apple pie\n3 apples, 200 g flour, 100 g butter, cinnamon", FavoriteKind.TEXT, recipes)
            core.createText("Sunday pancakes", "Sunday pancakes\n2 eggs, 1 cup milk, 1 cup flour", FavoriteKind.TEXT, recipes)
            core.createText("Lily's allergy note", "Lily is allergic to peanuts. Call Mom: see contacts.", FavoriteKind.TEXT, null)
        }
        val h = rule.launch(core)
        shot("1-favorites")
        rule.runOnIdle { h.model.tab = AppTab.DEVICES }; shot("2-devices-team")
        val id = runBlocking { core.favorites(FavoriteQuery()).first { it.title == "Lemon cake recipe" }.id }
        rule.runOnIdle { h.model.tab = AppTab.FAVORITES; h.model.favoritesPath.add(id) }; shot("3-detail")
        rule.runOnIdle { h.model.favoritesPath.clear() }
        rule.onAllNodesWithText("Recipes", substring = true).onFirst().performClick(); shot("4-team-collection")
    }
}
