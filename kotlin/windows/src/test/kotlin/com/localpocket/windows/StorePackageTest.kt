package com.localpocket.windows

import com.localpocket.windows.platform.AppPrefs
import com.localpocket.windows.platform.MemoryRunKey
import com.localpocket.windows.platform.SendToShortcut
import com.localpocket.windows.platform.StartAtLogin
import java.io.File
import java.nio.file.Files
import javax.xml.parsers.DocumentBuilderFactory
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue
import org.w3c.dom.Element

/**
 * The Microsoft Store (MSIX) build: how a Store install starts itself, the Send to shortcut when the
 * install kind changes, and the package manifest (packaging/msix) against the app. Installing the
 * package is covered by CI (windows.yml "Installed-app smoke test (Store MSIX)").
 */
class StorePackageTest {
    private val storeExe = "C:\\Program Files\\WindowsApps\\FaveShare.Test_1.2.0.0_x64__abc123\\FaveShare.exe"
    private val env = mapOf("LOCALAPPDATA" to "C:\\Users\\Ann\\AppData\\Local")
    private val alias = "C:\\Users\\Ann\\AppData\\Local\\Microsoft\\WindowsApps\\FaveShare.exe"

    // MARK: How the app starts itself

    @Test fun storeInstallStartsThroughTheAlias() {
        // Case: jpackage reports the launcher inside a Store package folder (any case, either slash).
        // Expected: the Run entry / Send to / Restart use the execution alias in %LOCALAPPDATA%, not the versioned folder.
        assertEquals(alias, StartAtLogin.currentExecutable(storeExe, env))
        assertEquals(alias, StartAtLogin.currentExecutable(storeExe.lowercase(), env))
        assertEquals(alias, StartAtLogin.currentExecutable(storeExe.replace('\\', '/'), env))
        assertTrue(StartAtLogin.isStoreInstall(storeExe))
    }

    @Test fun installerBuildsStartThemselves() {
        // Case: the MSI / setup EXE install (per user) and a machine-wide install path.
        // Expected: their own FaveShare.exe, unchanged; not a Store install.
        val msi = "C:\\Users\\Ann\\AppData\\Local\\FaveShare\\FaveShare.exe"
        assertEquals(msi, StartAtLogin.currentExecutable(msi, env))
        assertFalse(StartAtLogin.isStoreInstall(msi))
        assertEquals("C:\\Program Files\\FaveShare\\FaveShare.exe", StartAtLogin.currentExecutable("C:\\Program Files\\FaveShare\\FaveShare.exe", env))
    }

    @Test fun devRunsAndMissingLocalAppData() {
        // Case: Gradle/test runs (no jpackage.app-path, or blank), and a Store install without LOCALAPPDATA.
        // Expected: null for dev runs (nothing is ever written); the package path as a last resort.
        assertNull(StartAtLogin.currentExecutable(null, env))
        assertNull(StartAtLogin.currentExecutable("  ", env))
        assertEquals(storeExe, StartAtLogin.currentExecutable(storeExe, emptyMap()))
    }

    @Test fun switchingFromTheInstallerToTheStoreRepairsTheRunEntry() {
        // Case: the MSI app turned start-at-login on; the family then installs the Store app (same data folder, same prefs).
        // Expected: the Store app's first start points the Run entry at the alias; the user's earlier "off" stays off.
        val dir = Files.createTempDirectory("fs-store").toFile().apply { deleteOnExit() }
        val prefs = AppPrefs(File(dir, "windows-app.properties"))
        val key = MemoryRunKey()
        val msi = "C:\\Users\\Ann\\AppData\\Local\\FaveShare\\FaveShare.exe"
        StartAtLogin(key, prefs, msi).applyDefault()
        assertEquals("\"$msi\" --background", key.values[StartAtLogin.VALUE_NAME])
        assertTrue(StartAtLogin(key, prefs, StartAtLogin.currentExecutable(storeExe, env)).applyDefault())
        assertEquals("\"$alias\" --background", key.values[StartAtLogin.VALUE_NAME])

        StartAtLogin(key, prefs, alias).set(false)
        assertFalse(StartAtLogin(key, prefs, alias).applyDefault())
        assertNull(key.values[StartAtLogin.VALUE_NAME])
    }

    @Test fun sendToShortcutFollowsTheInstall() {
        // Case: the shortcut is missing; exists for this exe; exists for the MSI exe while the Store app runs;
        //       exists from an older build that never recorded its target.
        // Expected: write, keep, rewrite, rewrite (once; the target is then recorded). Case of the path does not matter.
        assertTrue(SendToShortcut.needsWrite(exists = false, writtenFor = alias, exe = alias))
        assertFalse(SendToShortcut.needsWrite(exists = true, writtenFor = alias, exe = alias))
        assertFalse(SendToShortcut.needsWrite(exists = true, writtenFor = alias.uppercase(), exe = alias))
        assertTrue(SendToShortcut.needsWrite(exists = true, writtenFor = "C:\\Users\\Ann\\AppData\\Local\\FaveShare\\FaveShare.exe", exe = alias))
        assertTrue(SendToShortcut.needsWrite(exists = true, writtenFor = null, exe = alias))
    }

    // MARK: The package manifest

    private val msixDir = File("packaging/msix")
    private val manifest: Element by lazy {
        DocumentBuilderFactory.newInstance().apply { isNamespaceAware = true }.newDocumentBuilder().parse(File(msixDir, "AppxManifest.xml")).documentElement
    }
    private fun all(local: String): List<Element> {
        val nodes = manifest.getElementsByTagNameNS("*", local)
        return (0 until nodes.length).map { nodes.item(it) as Element }
    }
    private fun one(local: String): Element = all(local).single()

    @Test fun manifestStartsTheJpackageLauncherWithTheAliasTheAppExpects() {
        // Case: the Application, its execution alias and the firewall rules.
        // Expected: full-trust FaveShare.exe (the jpackage launcher at the package root); alias == StartAtLogin.STORE_ALIAS;
        //           inbound TCP and UDP for FaveShare.exe on every network profile.
        val app = one("Application")
        assertEquals("FaveShare.exe", app.getAttribute("Executable"))
        assertEquals("Windows.FullTrustApplication", app.getAttribute("EntryPoint"))
        assertEquals(StartAtLogin.STORE_ALIAS, one("ExecutionAlias").getAttribute("Alias"))
        val fw = one("FirewallRules")
        assertEquals("FaveShare.exe", fw.getAttribute("Executable"))
        // makeappx: windows.firewallRules must be a Package extension, not an Application one.
        assertEquals("Package", ((fw.parentNode as Element).parentNode as Element).parentNode.localName)
        assertEquals(setOf("in TCP all", "in UDP all"), all("Rule").map { "${it.getAttribute("Direction")} ${it.getAttribute("IPProtocol")} ${it.getAttribute("Profile")}" }.toSet())
    }

    @Test fun manifestTurnsVirtualizationOffSoDataStaysWhereTheInstallerPutsIt() {
        // Case: the Store app must use %LOCALAPPDATA%\LocalPocket, the real HKCU Run key and the real SendTo folder.
        // Expected: file-system and registry write virtualization disabled, with the unvirtualizedResources and runFullTrust capabilities.
        assertEquals("disabled", one("FileSystemWriteVirtualization").textContent.trim())
        assertEquals("disabled", one("RegistryWriteVirtualization").textContent.trim())
        val caps = all("Capability").map { it.getAttribute("Name") }.toSet()
        assertTrue(caps.containsAll(setOf("runFullTrust", "unvirtualizedResources", "internetClientServer", "privateNetworkClientServer")), "capabilities: $caps")
        assertTrue(one("TargetDeviceFamily").getAttribute("MinVersion") >= "10.0.18362.0")
    }

    @Test fun manifestPlaceholdersAndIdentity() {
        // Case: the template's identity/version placeholders and identity.properties.
        // Expected: exactly the four placeholders package-msix.ps1 fills; all three identity values present.
        val text = File(msixDir, "AppxManifest.xml").readText()
        val body = text.substringAfter("-->")
        assertEquals(setOf("\$IDENTITY_NAME\$", "\$PUBLISHER\$", "\$VERSION\$", "\$PUBLISHER_DISPLAY_NAME\$"), Regex("\\$[A-Z_]+\\$").findAll(body).map { it.value }.toSet())
        val props = File(msixDir, "identity.properties").readLines().filter { '=' in it && !it.startsWith("#") }.associate { it.substringBefore('=').trim() to it.substringAfter('=').trim() }
        for (k in listOf("identity.name", "publisher", "publisher.displayName")) assertTrue(!props[k].isNullOrBlank(), "identity.properties: $k")
        assertTrue(props.getValue("publisher").startsWith("CN="), "Publisher is a certificate subject")
    }

    @Test fun manifestLanguagesMatchTheApp() {
        // Case: Store listings can only be made for languages the package declares.
        // Expected: one Resource per app language (composeResources values-* folders, zh variants folded to zh-Hans/zh-Hant), 21 in all.
        val declared = all("Resource").map { it.getAttribute("Language").lowercase() }.toSet()
        val folders = File("../shared/src/commonMain/composeResources").listFiles()!!.map { it.name }.filter { it.startsWith("values") }
        val app = folders.map { f ->
            when (f) {
                "values" -> "en-us"; "values-zh", "values-zh-rCN" -> "zh-hans"; "values-zh-rTW", "values-zh-rHK" -> "zh-hant"
                else -> f.removePrefix("values-").replace("-r", "-").lowercase()
            }
        }.toSet()
        assertEquals(app, declared)
        assertEquals(21, declared.size)
    }

    @Test fun logosExistAtEveryReferencedScale() {
        // Case: the logos the manifest names, as resources.pri resolves them (scale-100…400, taskbar target sizes).
        // Expected: every scale file exists with the right pixel size; the unqualified names are not shipped.
        fun size(f: File): Pair<Int, Int> = javax.imageio.ImageIO.read(f).let { it.width to it.height }
        val assets = File(msixDir, "Assets")
        val logos = mapOf("Square44x44Logo" to 44, "Square150x150Logo" to 150, "StoreLogo" to 50)
        val referenced = (all("VisualElements").flatMap { listOf(it.getAttribute("Square44x44Logo"), it.getAttribute("Square150x150Logo")) } + one("Logo").textContent.trim())
            .map { it.substringAfter("Assets\\").removeSuffix(".png") }.toSet()
        assertEquals(logos.keys, referenced)
        for ((name, base) in logos) for ((scale, factor) in listOf(100 to 1.0, 125 to 1.25, 150 to 1.5, 200 to 2.0, 400 to 4.0)) {
            val f = File(assets, "$name.scale-$scale.png")
            assertTrue(f.isFile, "missing ${f.name}")
            val px = Math.round(base * factor).toInt()
            assertEquals(px to px, size(f), f.name)
        }
        for (t in listOf(16, 24, 32, 48, 256)) for (suffix in listOf("", "_altform-unplated")) {
            val f = File(assets, "Square44x44Logo.targetsize-$t$suffix.png")
            assertEquals(t to t, size(f), f.name)
        }
        for (name in logos.keys) assertFalse(File(assets, "$name.png").exists())
    }

    @Test fun versionsAgree() {
        // Case: the version in Settings, the MSI and the MSIX (package-msix.ps1 reads packageVersion).
        // Expected: Version.APP == packageVersion, x.y.z (the script appends .0 for the Store).
        val gradle = File("build.gradle.kts").readText()
        val pv = Regex("packageVersion = \"([^\"]+)\"").find(gradle)!!.groupValues[1]
        assertEquals(Version.APP, pv)
        assertTrue(Regex("^\\d+\\.\\d+\\.\\d+$").matches(pv))
    }
}
