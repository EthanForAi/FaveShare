package com.localpocket.android

import com.localpocket.android.platform.*
import com.localpocket.core.*
import com.localpocket.shared.fake.FakeCore
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class SyncCoordinatorTest {
    class Monitor : NetworkMonitor { var cb: ((Boolean) -> Unit)? = null; var stopped = false
        override fun start(onChange: (Boolean) -> Unit) { cb = onChange }; override fun stop() { stopped = true } }
    class Adv : ServiceAdvertiser { val updates = ArrayList<DiscoveryInfo?>(); override fun update(info: DiscoveryInfo?) { updates.add(info) } }
    class Browser : ServiceBrowser { override var onResults: ((List<Discovered>) -> Unit)? = null; var running = false; var starts = 0
        override fun start(serviceType: String) { running = true; starts++ }; override fun stop() { running = false } }

    /** FakeCore that records what the coordinator tells it. */
    class Spy : FaveCore by FakeCore("Pixel", DeviceKind.ANDROID) {
        val network = ArrayList<Boolean>(); val fg = ArrayList<Boolean>(); val peers = ArrayList<List<PeerEndpoint>>(); var syncs = 0
        override suspend fun setNetworkAllowed(allowed: Boolean) { network.add(allowed) }
        override suspend fun setForeground(foreground: Boolean) { fg.add(foreground) }
        override suspend fun peersChanged(endpoints: List<PeerEndpoint>) { peers.add(endpoints) }
        override suspend fun syncNow() { syncs++ }
        override suspend fun discoveryInfo(): DiscoveryInfo? = DiscoveryInfo("_localpocket._tcp", "me-123", 47600, mapOf("k" to "android"))
    }

    @Test fun discoveryOnlyInForegroundOnWifi() = runTest(UnconfinedTestDispatcher()) {
        // Case: start, Wi-Fi comes up, app comes forward, browse results arrive (incl. our own), app goes to background.
        // Expected: core hears network true; advertise + browse only while foreground on Wi-Fi; own service filtered;
        // peers forwarded; background stops advertising (null) and browsing and tells the core foreground=false.
        val core = Spy(); val m = Monitor(); val a = Adv(); val b = Browser()
        val c = SyncCoordinator(core, backgroundScope, m, a, b)
        c.start()
        m.cb!!(true); advanceUntilIdle()
        assertEquals(true, core.network.last()); assertFalse(b.running); assertNull(c.advertised)
        c.enterForeground(); advanceUntilIdle()
        assertTrue(b.running); assertEquals("me-123", c.advertised?.instanceName); assertEquals(1, core.syncs); assertEquals(listOf(true), core.fg)
        val peer = DiscoveryTxt.endpoint("10.0.0.9", 47600, mapOf("k" to "mac"), "mac-1")
        b.onResults!!(listOf(Discovered("me-123", peer.copy(host = "self")), Discovered("mac-1", peer))); advanceUntilIdle()
        assertEquals(listOf(peer), c.discovered.value); assertEquals(listOf(peer), core.peers.last())
        c.enterBackground(); advanceUntilIdle()
        assertFalse(b.running); assertNull(a.updates.last()); assertEquals(false, core.fg.last()); assertTrue(c.discovered.value.isEmpty())
    }

    @Test fun cellularStopsSyncAndWiFiResumesIt() = runTest(UnconfinedTestDispatcher()) {
        // Case: foreground on Wi-Fi, then the network becomes cellular-only, then Wi-Fi again. Android is free
        // (design D12), so nothing but the network can pause sync.
        // Expected: on cellular the core hears network=false, browsing stops and peers are cleared (empty list);
        // back on Wi-Fi the core hears network=true, browsing runs and networkAllowed is true again.
        val core = Spy(); val m = Monitor(); val b = Browser()
        val c = SyncCoordinator(core, backgroundScope, m, Adv(), b)
        c.start(); m.cb!!(true); c.enterForeground(); advanceUntilIdle(); assertTrue(b.running)
        m.cb!!(false); advanceUntilIdle()
        assertEquals(false, core.network.last()); assertFalse(b.running); assertEquals(emptyList<PeerEndpoint>(), core.peers.last()); assertFalse(c.networkAllowed.value)
        m.cb!!(true); advanceUntilIdle()
        assertEquals(true, core.network.last()); assertTrue(b.running); assertTrue(c.networkAllowed.value)
        c.shutdown(); assertTrue(m.stopped)
    }
}
