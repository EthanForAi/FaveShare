package com.localpocket.android

import android.app.Activity
import android.content.ContextWrapper
import android.view.View
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.core.view.WindowInsetsControllerCompat
import androidx.test.ext.junit.runners.AndroidJUnit4
import com.localpocket.android.ui.SystemBarIcons
import android.content.res.Configuration
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.platform.LocalConfiguration
import com.localpocket.android.l10n.Tr
import com.localpocket.android.model.AppModel
import com.localpocket.android.ui.FaveRoot
import com.localpocket.core.DeviceKind
import com.localpocket.shared.fake.FakeCore
import com.localpocket.shared.state.SubscriptionState
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.runBlocking
import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/** Regression: status-bar icons were white on the light background (edge to edge, default bar appearance). */
@RunWith(AndroidJUnit4::class)
class SystemBarsTest {
    @get:Rule val rule = createComposeRule()

    private fun controller(view: View): WindowInsetsControllerCompat {
        var c = view.context
        while (c !is Activity) c = (c as ContextWrapper).baseContext
        return WindowInsetsControllerCompat(c.window, view)
    }

    @Test fun barIconsFollowTheTheme() {
        // Case: SystemBarIcons with the light theme, then switched to dark, then back to light.
        // Expected: dark icons (light-appearance bars) on light; light icons on dark; dark again on light.
        var dark by mutableStateOf(false)
        lateinit var view: View
        rule.setContent { view = LocalView.current; SystemBarIcons(dark) }
        rule.waitForIdle()
        assertTrue(controller(view).isAppearanceLightStatusBars)
        assertTrue(controller(view).isAppearanceLightNavigationBars)
        dark = true; rule.waitForIdle()
        assertFalse(controller(view).isAppearanceLightStatusBars)
        assertFalse(controller(view).isAppearanceLightNavigationBars)
        dark = false; rule.waitForIdle()
        assertTrue(controller(view).isAppearanceLightStatusBars)
    }

    @Test fun appRootFollowsLightAndDarkMode() {
        // Case: the whole app (FaveRoot with the sample library) with the system in light mode,
        // then switched to dark mode, then back (uiMode of the configuration the app reads).
        // Expected: light → dark icons (light-appearance status and navigation bars) and the light
        // palette; dark → light icons and the dark palette; back to light → dark icons again.
        Tr.install(Locale.ENGLISH)
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
        val core = FakeCore("Pixel 9", DeviceKind.ANDROID)
        val model = AppModel(core, scope, FakeSync(true), SubscriptionState(true), toastMs = 60_000)
        runBlocking(Dispatchers.Main) { model.start() }
        var night by mutableStateOf(false)
        var paletteDark: Boolean? = null
        lateinit var view: View
        rule.setContent {
            view = LocalView.current
            val base = LocalConfiguration.current
            val cfg = Configuration(base).apply {
                uiMode = (base.uiMode and Configuration.UI_MODE_NIGHT_MASK.inv()) or
                    (if (night) Configuration.UI_MODE_NIGHT_YES else Configuration.UI_MODE_NIGHT_NO)
            }
            CompositionLocalProvider(LocalConfiguration provides cfg) {
                FaveRoot(model, FakePlatform())
                paletteDark = isSystemInDarkTheme()
            }
        }
        rule.waitForIdle()
        assertEquals(false, paletteDark)
        assertTrue(controller(view).isAppearanceLightStatusBars)
        assertTrue(controller(view).isAppearanceLightNavigationBars)
        night = true; rule.waitForIdle()
        assertEquals(true, paletteDark)
        assertFalse(controller(view).isAppearanceLightStatusBars)
        assertFalse(controller(view).isAppearanceLightNavigationBars)
        night = false; rule.waitForIdle()
        assertTrue(controller(view).isAppearanceLightStatusBars)
    }
}
