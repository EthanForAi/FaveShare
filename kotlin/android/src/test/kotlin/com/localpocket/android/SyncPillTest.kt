package com.localpocket.android

import androidx.compose.ui.test.assertContentDescriptionEquals
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import com.localpocket.core.DeviceKind
import com.localpocket.shared.fake.FakeCore
import kotlinx.coroutines.runBlocking
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** The Favorites sync pill names the away devices by kind, like the iPhone (PeerWording.awayLabel). */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class SyncPillTest {
    @get:Rule val rule = createComposeRule()

    /** This phone linked to one other device of [kind], which is [online] or off its network. */
    private fun launchWithPeer(kind: DeviceKind, name: String, online: Boolean) {
        val phone = FakeCore("Pixel 9", DeviceKind.ANDROID, seed = false)
        val other = FakeCore(name, kind, seed = false)
        FakeCore.link(phone, other)
        if (!online) runBlocking { other.setNetworkAllowed(false) }
        rule.launch(phone)
    }

    private fun pill(expected: String) {
        rule.waitUntil(5000) { runCatching { rule.onNodeWithTag("sync.pill").assertContentDescriptionEquals("Sync status: $expected") }.isSuccess }
        rule.waitText(expected)
    }

    @Test fun androidOnlyGroupAway() {
        // Case: the only other device is an Android phone, and it is away.
        // Expected: the pill reads "Android phone away" (not "Mac away").
        launchWithPeer(DeviceKind.ANDROID, "Pixel 8", online = false)
        pill("Android phone away")
    }

    @Test fun pcAway() {
        // Case: the only other device is a Windows PC, and it is away.
        // Expected: "PC away".
        launchWithPeer(DeviceKind.WINDOWS, "Desk PC", online = false)
        pill("PC away")
    }

    @Test fun macAway() {
        // Case: the only other device is a Mac, and it is away.
        // Expected: "Mac away" (unchanged).
        launchWithPeer(DeviceKind.MAC, "MacBook", online = false)
        pill("Mac away")
    }

    @Test fun androidPeerOnline() {
        // Case: the other Android phone is online.
        // Expected: "Synced" (no away wording).
        launchWithPeer(DeviceKind.ANDROID, "Pixel 8", online = true)
        pill("Synced")
    }
}
