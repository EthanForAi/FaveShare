package com.localpocket.windows

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** DevicesModel.renameThisDevice / thisDeviceName rules against FakeCore (behaves like the core). */
class DeviceNameWindowsTest {

    @Test fun blankNameIsRefused() {
        // Case: rename to "" and to "   ".
        // Expected: "Give this device a name." both times; name stays "Ann's PC"; no toast.
        val app = TestApp()
        for (n in listOf("", "   ")) assertEquals("Give this device a name.", core { app.env.devices.renameThisDevice(n) })
        assertEquals("Ann's PC", app.core.deviceName)
        assertTrue(app.env.toasts.log.none { it.startsWith("This PC is now") })
    }

    @Test fun controlCharactersOnlyAreRefusedByTheCore() {
        // Case: rename to "\u0007\u0001" (passes the trim check, the core keeps nothing visible).
        // Expected: the core's message "Give this device a name."; name stays "Ann's PC".
        val app = TestApp()
        assertEquals("Give this device a name.", core { app.env.devices.renameThisDevice("\u0007\u0001") })
        assertEquals("Ann's PC", app.core.deviceName)
    }

    @Test fun renameSucceedsWithToast() {
        // Case: rename to "  Study PC  ".
        // Expected: null (no error); core and thisDeviceName are "Study PC"; toast "This PC is now “Study PC”".
        val app = TestApp()
        assertNull(core { app.env.devices.renameThisDevice("  Study PC  ") })
        assertEquals("Study PC", app.core.deviceName)
        assertEquals("Study PC", app.env.devices.thisDeviceName)
        assertTrue(app.env.toasts.log.contains("This PC is now “Study PC”"))
    }

    @Test fun longNameIsCutTo64() {
        // Case: rename to 200 × "a".
        // Expected: the kept name is 64 × "a"; the toast names the kept (64-char) name.
        val app = TestApp()
        assertNull(core { app.env.devices.renameThisDevice("a".repeat(200)) })
        assertEquals("a".repeat(64), app.core.deviceName)
        assertEquals("a".repeat(64), app.env.devices.thisDeviceName)
        assertTrue(app.env.toasts.log.contains("This PC is now “${"a".repeat(64)}”"))
    }

    @Test fun teamNameChangeLeavesDeviceNameAlone() {
        // Case: rename to "Study PC", then set the team name to "Wen", then "WenXu Mac".
        // Expected: the device name stays "Study PC"; the team name is "WenXu Mac".
        val app = TestApp()
        core { app.env.devices.renameThisDevice("Study PC") }
        for (team in listOf("Wen", "WenXu Mac")) {
            assertNull(core { app.env.devices.setPersonName(team) })
            assertEquals("Study PC", app.env.devices.thisDeviceName)
        }
        assertEquals("Study PC", app.core.deviceName)
        assertEquals("WenXu Mac", app.env.devices.group.myPersonName)
    }

    @Test fun thisDeviceNameFallsBackToTheCore() {
        // Case: a PC with no group (no members).
        // Expected: thisDeviceName is the core's name "New PC".
        val app = TestApp(com.localpocket.shared.fake.FakeCore("New PC", com.localpocket.core.DeviceKind.WINDOWS, hasGroup = false))
        assertEquals("New PC", app.env.devices.thisDeviceName)
    }
}
