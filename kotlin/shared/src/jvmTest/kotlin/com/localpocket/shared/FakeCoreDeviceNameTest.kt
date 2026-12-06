package com.localpocket.shared

import com.localpocket.core.*
import com.localpocket.shared.fake.FakeCore
import kotlinx.coroutines.runBlocking
import kotlin.test.BeforeTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith

/** FakeCore keeps device names and the team name apart, like the core: each device names itself. */
class FakeCoreDeviceNameTest {
    private lateinit var mac: FakeCore
    private lateinit var phone: FakeCore

    @BeforeTest fun setUp() {
        CoreText.translator = { it }
        mac = FakeCore("MacBook Air", DeviceKind.MAC, seed = false)
        phone = FakeCore("Pixel 9", DeviceKind.ANDROID, seed = false)
        FakeCore.link(mac, phone)
    }

    private fun names(c: FakeCore) = runBlocking { c.groupState() }.members.associate { it.id to it.name }

    @Test fun renameChangesOnlyThisDevice() = runBlocking {
        // Case: the Mac renames itself "Study Mac".
        // Expected: the Mac's own member is "Study Mac"; the phone keeps "Pixel 9" (in both cores' views); the team name is unchanged (null).
        mac.renameThisDevice("Study Mac")
        assertEquals("Study Mac", mac.deviceName)
        assertEquals("Pixel 9", phone.deviceName)
        assertEquals(mapOf(mac.deviceId to "Study Mac", phone.deviceId to "Pixel 9"), names(mac))
        assertEquals(mapOf(phone.deviceId to "Pixel 9", mac.deviceId to "Study Mac"), names(phone))
        assertEquals(null, mac.groupState().myPersonName)
    }

    @Test fun personNameNeverRenamesADevice() = runBlocking {
        // Case: the team name is set to "WenXu Mac" on the Mac, then on the phone.
        // Expected: myPersonName is "WenXu Mac"; every device name stays "MacBook Air" / "Pixel 9" (never "WenXu Mac's …").
        mac.setPersonName("WenXu Mac")
        phone.setPersonName("WenXu Mac")
        assertEquals("WenXu Mac", mac.groupState().myPersonName)
        assertEquals(mapOf(mac.deviceId to "MacBook Air", phone.deviceId to "Pixel 9"), names(mac))
        assertEquals(mapOf(phone.deviceId to "Pixel 9", mac.deviceId to "MacBook Air"), names(phone))
    }

    @Test fun renameRules() = runBlocking {
        // Case: rename to blank, to control characters only, to 200 × "a".
        // Expected: the first two fail with Invalid("Give this device a name.") and keep "Pixel 9"; the long one is cut to 64 × "a".
        for (bad in listOf("   ", "\u0007\u0001")) {
            val e = assertFailsWith<CoreError.Invalid> { phone.renameThisDevice(bad) }
            assertEquals("Give this device a name.", e.message)
            assertEquals("Pixel 9", phone.deviceName)
        }
        phone.renameThisDevice("a".repeat(200))
        assertEquals("a".repeat(64), phone.deviceName)
    }
}
