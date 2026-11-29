package com.localpocket.android

import androidx.compose.ui.test.assertTextEquals
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import com.localpocket.android.l10n.Tr
import com.localpocket.android.l10n.t
import com.localpocket.core.CoreText
import com.localpocket.core.DeviceKind
import com.localpocket.shared.Strings
import com.localpocket.shared.fake.FakeCore
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.util.Locale

/** Android wording that names the other devices: delete sheet (by kind), share card, Devices address link and sheet. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class PeerTextTest {
    @get:Rule val rule = createComposeRule()

    @After fun english() { Locale.setDefault(Locale.ENGLISH); CoreText.translator = { it } }

    private fun openDelete(other: Pair<String, DeviceKind>?) {
        val phone = FakeCore("Pixel 9", DeviceKind.ANDROID)
        if (other != null) FakeCore.link(phone, FakeCore(other.first, other.second, seed = false))
        val h = rule.launch(phone)
        val id = runBlocking { phone.favorites(com.localpocket.core.FavoriteQuery()).first { it.title == "School pickup" }.id }
        rule.runOnIdle { h.model.favoritesPath.add(id) }
        rule.waitUntil(5000) { rule.onAllNodesWithTagExists("detail.delete") }
        rule.onNodeWithTag("detail.delete").tap()
        rule.waitUntil(5000) { rule.onAllNodesWithTagExists("delete.message") }
    }

    private fun androidx.compose.ui.test.junit4.ComposeContentTestRule.onAllNodesWithTagExists(tag: String) =
        onAllNodes(androidx.compose.ui.test.hasTestTag(tag)).fetchSemanticsNodes().isNotEmpty()

    @Test fun deleteSheetPcOnlyGroup() {
        // Case: this phone linked to one Windows PC; open a favorite and tap Delete.
        // Expected: the sheet says "It leaves this phone and your PC. You can restore it for 30 days."
        openDelete("Desk PC" to DeviceKind.WINDOWS)
        rule.onNodeWithTag("delete.message").assertTextEquals("It leaves this phone and your PC. You can restore it for 30 days.")
    }

    @Test fun deleteSheetMacOnlyGroup() {
        // Case: this phone linked to one Mac.
        // Expected: "It leaves this phone and your Mac. You can restore it for 30 days."
        openDelete("MacBook" to DeviceKind.MAC)
        rule.onNodeWithTag("delete.message").assertTextEquals("It leaves this phone and your Mac. You can restore it for 30 days.")
    }

    @Test fun deleteSheetNoOtherDevice() {
        // Case: no other device in the group yet.
        // Expected: the Mac wording, like the iPhone: "It leaves this phone and your Mac. You can restore it for 30 days."
        openDelete(null)
        rule.onNodeWithTag("delete.message").assertTextEquals("It leaves this phone and your Mac. You can restore it for 30 days.")
    }

    @Test fun androidWordingEveryKindEnglishAndChinese() = runBlocking {
        // Case: the Android overrides for each delete message, the share card line and the Devices address link and sheet title, in English and zh-Hans.
        // Expected: exact Android wording ("this phone", "other devices", "device's address") in both languages.
        Tr.install(Locale.ENGLISH)
        assertEquals("It leaves this phone and your Mac. You can restore it for 30 days.", t("It leaves your iPhone and your Mac. You can restore it for 30 days."))
        assertEquals("It leaves this phone and your Android phone. You can restore it for 30 days.",
            com.localpocket.android.l10n.tf("It leaves your iPhone and your %@. You can restore it for 30 days.", "Android phone"))
        assertEquals("It leaves all your devices. You can restore it for 30 days.", t("It leaves all your devices. You can restore it for 30 days."))
        assertEquals("It syncs to your other devices the next time FaveShare is open on Wi-Fi.", t("It syncs to your other devices the next time FaveShare is open on Wi-Fi."))
        Locale.setDefault(Locale.SIMPLIFIED_CHINESE)
        Strings.installCoreTranslations()
        Tr.install(Locale.SIMPLIFIED_CHINESE)
        assertEquals("它会从这台手机和你的 Mac 上移除。30 天内可以恢复。", t("It leaves your iPhone and your Mac. You can restore it for 30 days."))
        assertEquals("它会从这台手机和你的 PC 上移除。30 天内可以恢复。",
            com.localpocket.android.l10n.tf("It leaves your iPhone and your %@. You can restore it for 30 days.", "PC"))
        assertEquals("下次在 Wi-Fi 下打开 FaveShare 时会同步到你的其他设备。", t("It syncs to your other devices the next time FaveShare is open on Wi-Fi."))
        assertEquals("连不上？输入设备的地址", t("Not connecting? Enter the device's address"))
        assertEquals("输入设备的地址", t("Enter the device's address"))
    }

    @Test fun devicesAddressLinkAndSheet() {
        // Case: this phone linked to a PC; open Devices, then the address link.
        // Expected: link reads "Not connecting? Enter the device's address"; the sheet title reads "Enter the device's address".
        val phone = FakeCore("Pixel 9", DeviceKind.ANDROID)
        FakeCore.link(phone, FakeCore("Desk PC", DeviceKind.WINDOWS, seed = false))
        rule.launch(phone)
        rule.onNodeWithTag("tab.devices").tap()
        rule.waitText("Not connecting? Enter the device's address")
        rule.onNodeWithTag("devices.address").tap()
        rule.waitText("Enter the device's address")
    }
}
