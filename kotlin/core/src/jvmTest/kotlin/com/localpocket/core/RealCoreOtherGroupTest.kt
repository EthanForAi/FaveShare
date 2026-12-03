package com.localpocket.core

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.filterIsInstance
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import java.io.File
import java.nio.file.Files
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull

/**
 * A device entered by hand that is in another group (field case 2026-12-03), through RustFaveCore with two
 * REAL Rust cores on this Mac (JNA, temp folders, testMode). Never touches the user's data.
 */
class RealCoreOtherGroupTest {
    private val dirs = ArrayList<File>()
    private val cores = ArrayList<RustFaveCore>()

    private fun start(name: String, kind: DeviceKind): RustFaveCore {
        val dir = Files.createTempDirectory("lp-other-$name-").toFile().also { dirs.add(it) }
        val profile = if (kind == DeviceKind.ANDROID) RustFaveCore.Profile.PHONE else RustFaveCore.Profile.DESKTOP
        return RustFaveCore.start(dir, name, kind, MemorySecretStore(), profile, RustFaveCore.Options(networkAllowed = true, testMode = true))
            .also { cores.add(it) }
    }

    @AfterTest
    fun tearDown() = runBlocking {
        for (c in cores) runCatching { c.shutdown() }
        dirs.forEach { it.deleteRecursively() }
    }

    @Test
    fun addressOfADeviceInAnotherGroupArrivesAsPeerInOtherGroup() = runBlocking {
        // Case: Ann's PC and Ben's Pixel each founded their own group; the Pixel enters the PC's address by hand.
        // Expected: the Pixel's event flow carries PeerInOtherGroup("127.0.0.1:<PC port>") whose host is
        // "127.0.0.1"; the PC gets no such event within the same time.
        val pc = start("Ann's PC", DeviceKind.WINDOWS)
        val phone = start("Ben's Pixel", DeviceKind.ANDROID)
        pc.createGroup(GroupSecret.random(), "Ann")
        phone.createGroup(GroupSecret.random(), "Ben")
        val port = assertNotNull(pc.discoveryInfo()).port
        val ev = coroutineScope {
            val got = async(Dispatchers.Default) { withTimeout(20_000) { phone.events().filterIsInstance<CoreEvent.PeerInOtherGroup>().first() } }
            val onPc = async(Dispatchers.Default) {
                runCatching { withTimeout(4_000) { pc.events().filterIsInstance<CoreEvent.PeerInOtherGroup>().first() } }.getOrNull()
            }
            delay(200)
            phone.addPeer("127.0.0.1", port)
            got.await() to onPc.await()
        }
        assertEquals("127.0.0.1:$port", ev.first.address)
        assertEquals("127.0.0.1", ev.first.host)
        assertEquals(null, ev.second)
    }

    @Test
    fun hostOfAddress() {
        // Case: addresses as the core reports them, plus odd input.
        // Expected: IPv4 and names lose the port; bracketed IPv6 loses brackets and port; a bare host, a bare IPv6
        // address and "" come back unchanged.
        val rows = listOf(
            "172.168.21.41:52346" to "172.168.21.41", "mac.local:7" to "mac.local", "[fe80::1]:7" to "fe80::1",
            "[::1]:52011" to "::1", "192.168.1.5" to "192.168.1.5", "fe80::1" to "fe80::1", "" to "",
        )
        for ((given, want) in rows) assertEquals(want, CoreEvent.PeerInOtherGroup(given).host, given)
    }
}
