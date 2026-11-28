package com.localpocket.android

import android.graphics.Bitmap
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import com.localpocket.android.model.AppTab
import com.localpocket.core.DeviceKind
import com.localpocket.core.FavoriteQuery
import com.localpocket.shared.fake.FakeCore
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File

/** Main screens with the sample library (the iPhone screenshot set), saved for kotlin/android/screenshots/. */
@RunWith(AndroidJUnit4::class)
class ScreenshotTest {
    @get:Rule val rule = createComposeRule()
    private val out = File(InstrumentationRegistry.getInstrumentation().targetContext.getExternalFilesDir(null), "screenshots").apply { mkdirs() }

    private fun shot(name: String) {
        rule.waitForIdle()
        val f = File(out, "$name.png")
        Thread.sleep(600)
        val bmp = InstrumentationRegistry.getInstrumentation().uiAutomation.takeScreenshot()
        f.outputStream().use { bmp.compress(Bitmap.CompressFormat.PNG, 100, it) }
        assertTrue(f.length() > 0)
    }

    @Test fun mainScreens() {
        // Case: the sample library on the main screens (Favorites, detail, Add sheet, History, Devices, Settings).
        // Expected: each screen renders and is saved as a PNG.
        val mac = FakeCore("MacBook Air", DeviceKind.MAC, seed = false)
        val core = FakeCore("Pixel 9", DeviceKind.ANDROID)
        FakeCore.link(core, mac)
        val h = rule.launch(core)
        runBlocking { core.recordClip(com.localpocket.core.NewClip(com.localpocket.core.NewClip.Content.Text("Gate code 4821#"), null)); core.recordClip(com.localpocket.core.NewClip(com.localpocket.core.NewClip.Content.Link("https://example.com/school-calendar"), null)) }
        shot("1-favorites")
        val id = runBlocking { core.favorites(FavoriteQuery()).first { it.title == "Lemon cake recipe" }.id }
        rule.runOnIdle { h.model.favoritesPath.add(id) }; shot("2-detail")
        rule.runOnIdle { h.model.favoritesPath.clear(); h.model.showAddSheet = true }; Thread.sleep(800); shot("3-add-sheet")
        rule.runOnIdle { h.model.showAddSheet = false; h.model.tab = AppTab.HISTORY }; shot("4-history")
        rule.runOnIdle { h.model.tab = AppTab.DEVICES }; shot("5-devices")
        rule.runOnIdle { h.model.tab = AppTab.SETTINGS }; shot("7-settings")
        rule.runOnIdle { h.model.onboarding = com.localpocket.android.model.OnboardingEntry.WELCOME }; shot("6-onboarding")
    }
}
