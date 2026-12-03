package com.localpocket.android

import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createComposeRule
import com.localpocket.android.l10n.Tr
import com.localpocket.android.model.AppModel
import com.localpocket.android.platform.*
import com.localpocket.android.ui.HistoryRetention
import com.localpocket.android.ui.LocalPlatform
import com.localpocket.android.ui.SettingsScreen
import com.localpocket.core.*
import com.localpocket.shared.Strings
import com.localpocket.shared.fake.FakeCore
import com.localpocket.shared.state.SubscriptionState
import com.localpocket.shared.theme.FaveTheme
import androidx.compose.runtime.CompositionLocalProvider
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.util.Locale

/**
 * Settings › History › "Keep History for" on Android: the iPhone's choices and words, saved to this
 * phone's own settings (per device, like the iPhone and the Mac).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class HistoryRetentionTest {
    @get:Rule val rule = createComposeRule()

    @Before fun setUp() {
        Locale.setDefault(Locale.ENGLISH)
        runBlocking { Strings.installCoreTranslations() }
        Tr.install(Locale.ENGLISH)
    }

    @After fun tearDown() {
        Locale.setDefault(Locale.ENGLISH)
        runBlocking { Strings.installCoreTranslations() }
        Tr.install(Locale.ENGLISH)
    }

    private fun show(core: FakeCore): AppModel {
        val model = AppModel(core, CoroutineScope(SupervisorJob() + Dispatchers.Unconfined), FakeSync(true), SubscriptionState(true), toastMs = 60_000)
        runBlocking { model.reloadAll() } // what start() does: read this phone's stored settings
        rule.setContent { FaveTheme { CompositionLocalProvider(LocalPlatform provides FakePlatform()) { SettingsScreen(model) } } }
        return model
    }

    @Test fun choicesAreTheIphonesAndKeepAnUnusualStoredValue() {
        // Case: the row's choices when the stored value is each standard one, 14 and 365.
        // Expected: [1, 7, 30, 90, 0] for a standard value; 14 and 365 are added in order, Forever (0) stays last.
        for (d in listOf(1, 7, 30, 90, 0)) assertEquals("$d", listOf(1, 7, 30, 90, 0), HistoryRetention.choices(d))
        assertEquals(listOf(1, 7, 14, 30, 90, 0), HistoryRetention.choices(14))
        assertEquals(listOf(1, 7, 30, 90, 365, 0), HistoryRetention.choices(365))
    }

    @Test fun labelsInEnglishAndChinese() {
        // Case: each choice's label in English, then in Simplified Chinese.
        // Expected: "1 day", "7 days", "30 days", "90 days", "Forever", "14 days"; zh-Hans "1 天", "7 天", "30 天", "90 天",
        // "永久", and the row title 历史记录保留 (the iPhone's and the Mac's words).
        assertEquals(listOf("1 day", "7 days", "30 days", "90 days", "Forever", "14 days"), listOf(1, 7, 30, 90, 0, 14).map(HistoryRetention::label))
        Locale.setDefault(Locale.SIMPLIFIED_CHINESE)
        runBlocking { Strings.installCoreTranslations() }
        Tr.install(Locale.SIMPLIFIED_CHINESE)
        assertEquals(listOf("1 天", "7 天", "30 天", "90 天", "永久"), listOf(1, 7, 30, 90, 0).map(HistoryRetention::label))
        assertEquals("历史记录保留", com.localpocket.android.l10n.t("Keep History for"))
    }

    @Test fun everyLanguageTranslatesTheRetentionWords() {
        // Case: the four strings in all 20 translated languages, as Android loads them (shared resources).
        // Expected: each language translates "Keep History for" and "Forever" (not the English), and the day labels keep
        // their number ("7 days" in that language contains "7").
        for (tag in listOf("ar", "de", "es", "fr", "hi", "id", "it", "ja", "ko", "ms", "nl", "pl", "pt-BR", "ru", "th", "tr", "uk",
            "vi", "zh-Hans", "zh-Hant")) {
            val locale = Locale.forLanguageTag(tag)
            Locale.setDefault(locale)
            runBlocking { Strings.installCoreTranslations() }
            Tr.install(locale)
            assertNotEquals(tag, "Keep History for", com.localpocket.android.l10n.t("Keep History for"))
            assertNotEquals(tag, "Forever", HistoryRetention.label(0))
            assertTrue("$tag: ${HistoryRetention.label(7)}", HistoryRetention.label(7).contains("7") || HistoryRetention.label(7).contains("٧"))
            assertTrue("$tag: ${HistoryRetention.label(1)}", HistoryRetention.label(1).isNotBlank())
        }
    }

    @Test fun pickingAChoiceSavesItAndNothingElse() {
        // Case: Settings on a fresh phone; the History section's "Keep History for" row; open it and pick "7 days".
        // Expected: the row shows "1 day" at first; the menu lists 1 day, 7 days, 30 days, 90 days, Forever; after the pick
        // the core's historyRetentionDays is 7, the row shows "7 days", and every other setting is unchanged.
        val core = FakeCore("Pixel", DeviceKind.ANDROID, seed = false)
        val before = runBlocking { core.settings() }
        assertEquals(1, before.historyRetentionDays)
        show(core)
        rule.onNodeWithTag("settings.retention").performScrollTo().assertIsDisplayed()
        rule.onNode(hasTestTag("settings.retention") and hasAnyDescendant(hasText("Keep History for")), useUnmergedTree = true).assertExists()
        rule.onNode(hasTestTag("settings.retention") and hasAnyDescendant(hasText("1 day")), useUnmergedTree = true).assertExists()
        rule.onNodeWithTag("settings.retention").performClick()
        for (c in listOf("7 days", "30 days", "90 days", "Forever")) rule.onNodeWithText(c).assertExists()
        rule.onNodeWithText("7 days").performClick()
        rule.waitUntil(5000) { runBlocking { core.settings() }.historyRetentionDays == 7 }
        rule.onNode(hasTestTag("settings.retention") and hasAnyDescendant(hasText("7 days")), useUnmergedTree = true).assertExists()
        assertEquals(before.copy(historyRetentionDays = 7), runBlocking { core.settings() })
    }

    @Test fun aStoredThirtyDaysShowsAndCanBeLowered() {
        // Case: a phone that saved 30 days before this change (an older install); open Settings; pick "1 day".
        // Expected: the row shows "30 days"; after the pick the core's value is 1.
        val core = FakeCore("Pixel", DeviceKind.ANDROID, seed = false)
        runBlocking { core.updateSettings(core.settings().copy(historyRetentionDays = 30)) }
        show(core)
        rule.onNodeWithTag("settings.retention").performScrollTo()
        rule.onNode(hasTestTag("settings.retention") and hasAnyDescendant(hasText("30 days")), useUnmergedTree = true).assertExists()
        rule.onNodeWithTag("settings.retention").performClick()
        rule.onNodeWithText("1 day").performClick()
        rule.waitUntil(5000) { runBlocking { core.settings() }.historyRetentionDays == 1 }
    }
}
