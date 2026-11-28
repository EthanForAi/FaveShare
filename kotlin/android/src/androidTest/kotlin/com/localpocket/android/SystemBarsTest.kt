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

    @Test fun appRootSetsDarkIconsInLightMode() {
        // Case: the whole app (FaveRoot with the sample library) in the emulator's light mode.
        // Expected: the status bar has dark icons (the screenshot showed white ones before).
        com.localpocket.android.l10n.Tr.install(java.util.Locale.ENGLISH)
        val scope = kotlinx.coroutines.CoroutineScope(kotlinx.coroutines.SupervisorJob() + kotlinx.coroutines.Dispatchers.Main)
        val core = com.localpocket.shared.fake.FakeCore("Pixel 9", com.localpocket.core.DeviceKind.ANDROID)
        val model = com.localpocket.android.model.AppModel(core, scope, FakeSync(true), com.localpocket.shared.state.SubscriptionState(true), toastMs = 60_000)
        kotlinx.coroutines.runBlocking(kotlinx.coroutines.Dispatchers.Main) { model.start() }
        lateinit var view: View
        rule.setContent { view = LocalView.current; com.localpocket.android.ui.FaveRoot(model, FakePlatform()) }
        rule.waitForIdle()
        val night = (view.resources.configuration.uiMode and android.content.res.Configuration.UI_MODE_NIGHT_MASK) == android.content.res.Configuration.UI_MODE_NIGHT_YES
        assertTrue(controller(view).isAppearanceLightStatusBars == !night)
    }
}
