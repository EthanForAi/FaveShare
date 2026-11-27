package com.localpocket.android

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import com.localpocket.core.*
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.net.Socket

/**
 * Emulator ↔ Mac with two REAL cores. The Mac side is `:androidpeer` (temp data, test mode),
 * reached through adb: `adb reverse tcp:47611 tcp:47611` (its core), `adb reverse tcp:47612
 * tcp:47612` (its control socket) and `adb forward tcp:47620 tcp:47620` (this core, as a static
 * peer — multicast does not cross the emulator NAT). Run by scripts/android-cross-device.sh.
 */
@RunWith(AndroidJUnit4::class)
class CrossDeviceTest {
    private val args = InstrumentationRegistry.getArguments()
    private val password = "harbor-maple-71"

    private class Peer(port: Int) : AutoCloseable {
        private val s = Socket("127.0.0.1", port).apply { soTimeout = 30_000 }
        private val r = s.getInputStream().bufferedReader(); private val w = s.getOutputStream().bufferedWriter()
        fun ask(line: String): String { w.write(line); w.newLine(); w.flush(); val a = r.readLine(); check(a.startsWith("OK")) { "$line → $a" }; return a.removePrefix("OK").trim() }
        override fun close() = s.close()
    }

    private suspend fun waitUntil(what: String, seconds: Int = 40, check: suspend () -> Boolean) {
        repeat(seconds * 4) { if (runCatching { check() }.getOrDefault(false)) return; delay(250) }
        fail("timed out: $what")
    }

    private fun start(name: String): RustFaveCore {
        val ctx = InstrumentationRegistry.getInstrumentation().targetContext
        val d = File(ctx.cacheDir, "xd-$name-${System.nanoTime()}")
        return RustFaveCore.start(d, "Test Pixel", DeviceKind.ANDROID, MemorySecretStore(), RustFaveCore.Profile.PHONE,
            RustFaveCore.Options(networkAllowed = true, listenPort = 47620, testMode = true, modelName = "Pixel 9"))
    }

    @Test fun myDeviceSyncsNotesFilesAndDeletes() = runBlocking {
        // Case: the Mac creates a group; the phone joins as another of my devices (password + "Add my device" code) over adb;
        // notes and files go both ways; the Mac deletes a note and restores it.
        // Expected: each item reaches the other side with the same body / bytes (the phone downloads the Mac's file on request);
        // the deleted note leaves the phone and comes back after restore.
        val control = (args.getString("lpPeerPort") ?: "").toIntOrNull()
        assumeTrue("needs the Mac peer (scripts/android-cross-device.sh)", control != null)
        Peer(control!!).use { mac ->
            mac.ask("GROUP $password")
            val code = mac.ask("DEVICECODE")
            val phone = start("mine")
            try {
                mac.ask("PEER 127.0.0.1 47620")
                phone.join(PeerEndpoint("127.0.0.1", 47611, "Test Mac", DeviceKind.MAC, null, null), password, JoinAs.MyDevice(code))
                phone.addPeer("127.0.0.1", 47611)
                waitUntil("online") { phone.syncStatus().onlinePeers == 1 }
                // note Mac → phone
                mac.ask("NOTE From the Mac\tBring the umbrella")
                waitUntil("mac note on phone") { phone.favorites(FavoriteQuery()).any { it.title == "From the Mac" } }
                assertEquals("Bring the umbrella", phone.favorite(phone.favorites(FavoriteQuery("umbrella")).single().id).body)
                // note phone → Mac
                phone.createText("From the phone", "Milk and eggs", FavoriteKind.TEXT, null)
                waitUntil("phone note on mac") { mac.ask("TITLES").split('\t').contains("From the phone") }
                assertEquals("Milk and eggs", mac.ask("BODY From the phone"))
                // file phone → Mac (full copy on the desktop profile)
                val f = File(InstrumentationRegistry.getInstrumentation().targetContext.cacheDir, "xd/tickets.pdf").apply { parentFile!!.mkdirs(); writeBytes(ByteArray(300_000) { (it % 13).toByte() }) }
                phone.importFile(f.path, null, null)
                waitUntil("file on mac", 60) { mac.ask("LOCAL tickets.pdf") == "LOCAL\t300000" }
                // file Mac → phone (on demand, like the iPhone)
                mac.ask("FILE holiday.mov\t25000000")
                waitUntil("file listed on phone") { phone.favorites(FavoriteQuery()).any { it.title.startsWith("holiday") } }
                val vid = phone.favorites(FavoriteQuery()).first { it.title.startsWith("holiday") }
                phone.ensureLocal(vid.id)
                waitUntil("file downloaded", 90) { phone.favorite(vid.id).summary.localState == AssetLocalState.LOCAL }
                assertEquals(25_000_000L, File(phone.filePath(vid.id)!!).length())
                // delete / restore on the Mac
                mac.ask("DELETE From the Mac")
                waitUntil("delete reaches phone") { phone.favorites(FavoriteQuery()).none { it.title == "From the Mac" } }
                assertTrue(phone.trash().any { it.title == "From the Mac" })
                mac.ask("RESTORE From the Mac")
                waitUntil("restore reaches phone") { phone.favorites(FavoriteQuery()).any { it.title == "From the Mac" } }
                // delete on the phone reaches the Mac
                phone.delete(listOf(phone.favorites(FavoriteQuery("Milk")).single().id))
                waitUntil("phone delete on mac") { mac.ask("TRASH").split('\t').contains("From the phone") }
            } finally { phone.shutdown() }
        }
    }

    @Test fun teammateSeesOnlyTeamCollections() = runBlocking {
        // Case: the Mac (Wen) has a Team collection note and an Only me note; the phone joins with the password as a new person "Ann".
        // Expected: two people; Ann's phone gets the Team note and never the Only me one; Ann's note in the Team collection reaches the Mac.
        val control = (args.getString("lpPeerPort") ?: "").toIntOrNull()
        assumeTrue("needs the Mac peer (scripts/android-cross-device.sh)", control != null)
        Peer(control!!).use { mac ->
            mac.ask("GROUP $password")   // ERR if already in a group is fine only on a fresh peer; the script starts one per test class
            mac.ask("TEAMNOTE Recipes\tLemon cake\tZest two lemons")
            mac.ask("ONLYME Private\tBank PIN hint\tsecret")
            val phone = start("team")
            try {
                mac.ask("PEER 127.0.0.1 47620")
                phone.join(PeerEndpoint("127.0.0.1", 47611, "Test Mac", DeviceKind.MAC, null, null), password, JoinAs.NewPerson("Ann"))
                phone.addPeer("127.0.0.1", 47611)
                waitUntil("two people") { mac.ask("PEOPLE") == "2" && phone.groupState().people.size == 2 }
                waitUntil("team note on phone") { phone.favorites(FavoriteQuery()).any { it.title == "Lemon cake" } }
                delay(3000)
                assertTrue(phone.favorites(FavoriteQuery()).none { it.title == "Bank PIN hint" })
                val recipes = phone.collections().single { it.name == "Recipes" }
                assertTrue(recipes.team)
                phone.createText("Ann's soup", "Leeks", FavoriteKind.TEXT, recipes.id)
                waitUntil("Ann's team note on mac") { mac.ask("TITLES").split('\t').contains("Ann's soup") }
            } finally { phone.shutdown() }
        }
    }
}
