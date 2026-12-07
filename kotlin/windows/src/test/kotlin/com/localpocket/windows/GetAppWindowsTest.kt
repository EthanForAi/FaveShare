package com.localpocket.windows

import androidx.compose.ui.graphics.toAwtImage
import androidx.compose.ui.test.*
import com.google.zxing.BinaryBitmap
import com.google.zxing.RGBLuminanceSource
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import com.localpocket.core.DeviceKind
import com.localpocket.shared.GetApp
import com.localpocket.shared.fake.FakeCore
import com.localpocket.windows.model.SidebarItem
import com.localpocket.windows.platform.ClipWrite
import kotlinx.coroutines.runBlocking
import java.io.File
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

/** The step after "Create group" and the help under "Add my device": get FaveShare on the other device. */
@OptIn(ExperimentalTestApi::class)
class GetAppWindowsTest {
    private fun newPc(nearby: Boolean = true) = FakeCore("New PC", DeviceKind.WINDOWS, seed = false, hasGroup = false).also { if (!nearby) it.demoNearby = emptyList() }

    private fun decode(img: java.awt.image.BufferedImage): String {
        val px = img.getRGB(0, 0, img.width, img.height, null, 0, img.width)
        return QRCodeReader().decode(BinaryBitmap(HybridBinarizer(RGBLuminanceSource(img.width, img.height, px)))).text
    }

    private fun ComposeUiTest.gone(tag: String) = assertTrue(onAllNodesWithTag(tag).fetchSemanticsNodes().isEmpty(), tag)

    @Test fun qrCodeOnScreenReadsBackAsTheLink() {
        // Case: the QR code as the step draws it, light and dark.
        // Expected: a QR reader gets exactly https://faveshare.wiseengage.ai/get in both.
        for (dark in listOf(false, true)) runComposeUiTest {
            val app = TestApp(newPc()); show(app, dark = dark)
            waitForTag("welcome")
            onNodeWithTag("welcome.firstDevice").performClick()
            onNodeWithTag("create.submit").performClick()
            waitForTag("getApp.qr")
            assertEquals("https://faveshare.wiseengage.ai/get", decode(onNodeWithTag("getApp.qr").captureToImage().toAwtImage()))
        }
    }

    @Test fun stepCopiesTheLinkAndCloses() = runComposeUiTest {
        // Case: a new PC creates its group → Copy link → Done.
        // Expected: the step shows the address and Skip; Copy link puts the link on the clipboard, says so and turns Skip into Done; Done shows My devices.
        val app = TestApp(newPc()); show(app)
        waitForTag("welcome")
        onNodeWithTag("welcome.firstDevice").performClick()
        onNodeWithTag("create.submit").performClick()
        waitForTag("getOther")
        onNodeWithText("Get FaveShare on your other device").assertExists()
        onNodeWithTag("getApp.address").assertTextEquals(GetApp.ADDRESS)
        onNodeWithText("Skip").assertExists()
        onNodeWithTag("getApp.copy").performClick()
        assertEquals(listOf<ClipWrite>(ClipWrite.Text("https://faveshare.wiseengage.ai/get")), app.clipboard.written.last())
        waitForText("Copied. Paste it anywhere.")
        waitForText("Done")
        onNodeWithTag("getApp.close").performClick()
        waitForText("My devices")
        gone("getOther")
    }

    @Test fun linkingADeviceEndsTheStepForGood() = runBlocking {
        // Case: the step is open when the phone is linked; later the phone is removed again.
        // Expected: linked → the step is gone by itself; after the removal it doesn't come back.
        val pc = newPc()
        val dev = TestApp(pc).env.devices
        dev.createGroup()
        assertTrue(dev.showsGetOther)
        FakeCore.link(pc, FakeCore("Ann's iPhone", DeviceKind.IPHONE))
        dev.refresh()
        assertTrue(dev.others.isNotEmpty())
        assertFalse(dev.showsGetOther)
        pc.removeMember(dev.others.first().id)
        dev.refresh()
        assertTrue(dev.others.isEmpty())
        assertFalse(dev.showsGetOther)
    }

    @Test fun addMyDeviceHelpsWhenNothingIsNearby() = runComposeUiTest {
        // Case: a new PC → Add my device with nothing nearby → "Don't have FaveShare there yet? Get it"; then the iPhone appears. Also Invite to shared group.
        // Expected: the help opens in place with the QR code; the iPhone's Add button then replaces it; the shared-group list has no help.
        val core = newPc(nearby = false)
        val app = TestApp(core); show(app)
        waitForTag("welcome")
        onNodeWithTag("welcome.invite").performClick()
        waitForTag("nearby.empty")
        gone("getApp.help")
        onNodeWithTag("welcome.back").performClick()
        onNodeWithTag("welcome.addMine").performClick()
        waitForTag("getApp.help")
        gone("getApp.qr")
        onNodeWithTag("getApp.help").performClick()
        waitForTag("getApp.qr")
        core.demoNearby = FakeCore("x", DeviceKind.WINDOWS).demoNearby
        runOnIdle { runBlocking { app.env.devices.reloadNearby() } }
        waitForTag("nearby.add.demo-iphone")
        gone("getApp.qr")
    }

    @Test fun oneAddressEverywhereAndCurrentDownloads() {
        // Case: the address in the Kotlin apps, the Apple apps and the website's /get page with its downloads.
        // Expected: the same address; the page exists and offers the same Android and Windows files as the Download page.
        val root = File(System.getProperty("lp.repoRoot"))
        assertEquals(GetApp.URL, "https://" + GetApp.ADDRESS)
        assertTrue(File(root, "apple/Packages/LocalPocketKit/Sources/LocalPocketKit/GetApp.swift").readText().contains("\"${GetApp.URL}\""))
        val get = File(root, "website/get/index.html").readText()
        val download = File(root, "website/download.html").readText()
        for (ext in listOf("apk", "msi")) {
            val link = Regex("/downloads/FaveShare-[^\"]+\\.$ext\\?v=\\d+")
            assertEquals(setOf(link.find(download)!!.value), link.findAll(get).map { it.value }.toSet(), ext)
        }
        for (store in listOf("https://apps.apple.com/app/id6839469756\"", "https://apps.apple.com/app/id6839469756?platform=mac\"")) assertTrue(store in get && store in download, store)
    }
}
