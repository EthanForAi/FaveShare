package com.localpocket.android

import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Bundle
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.key
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.lifecycle.lifecycleScope
import com.localpocket.android.l10n.Tr
import com.localpocket.android.platform.*
import com.localpocket.android.ui.FaveRoot
import com.localpocket.android.ui.Platform
import com.localpocket.android.ui.StartupErrorView
import com.localpocket.shared.Strings
import kotlinx.coroutines.launch
import java.io.File
import java.net.Inet4Address
import java.net.NetworkInterface
import java.util.UUID

/** The one window: onboarding or the tabs. The core lives in [FaveApp]. */
class MainActivity : ComponentActivity() {
    private var onPhotos: ((List<String>) -> Unit)? = null
    private var onFiles: ((List<String>) -> Unit)? = null
    private var generation by mutableIntStateOf(0)

    private val photoPicker = registerForActivityResult(ActivityResultContracts.PickMultipleVisualMedia(20)) { uris -> deliver(uris, onPhotos) }
    private val filePicker = registerForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris -> deliver(uris, onFiles) }

    private fun deliver(uris: List<Uri>, to: ((List<String>) -> Unit)?) {
        lifecycleScope.launch {
            val paths = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) { uris.mapNotNull { Inbox.copyIn(this@MainActivity, it, null) } }
            to?.invoke(paths)
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        val app = application as FaveApp
        intent?.let { applyTestExtras(app, it) }
        Inbox.cleanOld(this)
        render(app)
        handleLink(intent)
    }

    private fun render(app: FaveApp) {
        setContent {
            key(generation) {
                val h = app.ensureStarted()
                if (h == null) StartupErrorView(app.startError ?: "") { generation++ }
                else {
                    androidx.compose.runtime.LaunchedEffect(h) { h.model.start(app.options.forceOnboarding); h.coordinator.enterForeground(); h.model.didBecomeActive() }
                    FaveRoot(h.model, AndroidPlatform(h))
                }
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleLink(intent)
    }

    private fun handleLink(intent: Intent?) {
        val data = intent?.data ?: return
        if (data.scheme == "faveshare") (application as FaveApp).holder?.model?.openInviteLink(data.toString())
    }

    /** Instrumentation / screenshot launches: `--ez lp.fresh true`, `--es lp.subscription inactive`, ... */
    private fun applyTestExtras(app: FaveApp, i: Intent) {
        if (!BuildConfig.DEBUG || app.holder != null) return
        if (!i.hasExtra("lp.fresh") && !i.hasExtra("lp.subscription") && !i.hasExtra("lp.onboarding") && !i.hasExtra("lp.xp")) return
        app.options = app.options.copy(
            freshData = i.getBooleanExtra("lp.fresh", app.options.freshData),
            forceOnboarding = i.getBooleanExtra("lp.onboarding", false),
            noClipboardCheck = i.getBooleanExtra("lp.noClipboard", false),
            subscription = i.getStringExtra("lp.subscription"),
            // Cross-platform test (scripts/xp/): `--ez lp.xp true --ei lp.port 47712 --es lp.name "QA Android"`.
            xpAgent = i.getBooleanExtra("lp.xp", false),
            listenPort = i.getIntExtra("lp.port", 0).takeIf { it > 0 } ?: app.options.listenPort,
            deviceName = i.getStringExtra("lp.name") ?: app.options.deviceName,
        )
    }

    inner class AndroidPlatform(private val h: AppHolder) : Platform {
        private val ctx get() = this@MainActivity
        override fun copyText(text: String) = h.clipboard.copyText(text)
        override fun copyFile(path: String, filename: String?, mime: String?) {
            val f = ShareOut.namedCopy(ctx, path, filename)
            h.clipboard.copyUri(ShareOut.uri(ctx, f), f.name)
        }
        override fun shareText(text: String) = ShareOut.shareText(ctx, text)
        override fun shareFile(path: String, filename: String?, mime: String?) = ShareOut.shareFile(ctx, ShareOut.namedCopy(ctx, path, filename), mime)
        override fun viewFile(path: String, filename: String?, mime: String?): Boolean = ShareOut.view(ctx, ShareOut.namedCopy(ctx, path, filename), mime)
        override fun openUrl(url: String) { runCatching { startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url))) } }
        override fun pickPhotos(onPicked: (List<String>) -> Unit) {
            onPhotos = onPicked
            photoPicker.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo))
        }
        override fun pickFiles(onPicked: (List<String>) -> Unit) { onFiles = onPicked; filePicker.launch(arrayOf("*/*")) }
        override fun readClipboard(): PastedContent? = h.clipboard.read(h.model.settings.skipConcealed)
        override fun openAppSettings() {
            startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:$packageName")))
        }
        override suspend fun buy(): Boolean = h.billing?.buy(ctx) ?: false
        override fun manageSubscription() = openUrl("https://play.google.com/store/account/subscriptions?sku=${com.localpocket.shared.state.SubscriptionState.MONTHLY_ID}&package=$packageName")
        override val priceText: String? get() = h.billing?.priceText
        override fun setLanguage(tag: String) {
            LanguagePrefs.set(ctx, tag)
            lifecycleScope.launch {
                runCatching { Strings.installCoreTranslations(false) }
                Tr.install(LanguagePrefs.effectiveLocale(ctx))
                generation++
                recreate()
            }
        }
        override val languageTag: String get() = LanguagePrefs.current(ctx)
        override val lanAddress: String? get() = lanIPv4()
        override val versionName: String get() = BuildConfig.VERSION_NAME
        override val cameraSupported: Boolean get() = packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY)
    }
}

/** This phone's address on the Wi-Fi (for the QR invite link), or null. */
fun lanIPv4(): String? = runCatching {
    NetworkInterface.getNetworkInterfaces().toList().filter { it.isUp && !it.isLoopback }
        .sortedBy { if (it.name.startsWith("wlan")) 0 else if (it.name.startsWith("eth")) 1 else 2 }
        .flatMap { it.inetAddresses.toList() }.firstOrNull { it is Inet4Address && !it.isLoopbackAddress }?.hostAddress
}.getOrNull()

/** Streams shared / picked content into the app's cache (never whole in memory), keeping the original name. */
object Inbox {
    fun copyIn(context: android.content.Context, uri: Uri, mime: String?): String? = runCatching {
        val dir = File(context.cacheDir, "import-${UUID.randomUUID()}").apply { mkdirs() }
        val type = mime ?: context.contentResolver.getType(uri)
        val name = InboxNames.safe(InboxNames.displayName(context, uri), "Shared file" + InboxNames.extensionFor(type))
        val out = File(dir, name)
        context.contentResolver.openInputStream(uri)!!.use { i -> out.outputStream().use { i.copyTo(it, 1 shl 16) } }
        out.path
    }.getOrNull()

    /** Removes import copies older than an hour (the core has its own copy once imported). */
    fun cleanOld(context: android.content.Context, maxAgeMs: Long = 3_600_000) {
        val now = System.currentTimeMillis()
        context.cacheDir.listFiles()?.filter { (it.name.startsWith("import-") || it.name.startsWith("paste-")) && now - it.lastModified() > maxAgeMs }?.forEach { it.deleteRecursively() }
        File(context.cacheDir, "share").listFiles()?.filter { now - it.lastModified() > maxAgeMs }?.forEach { it.deleteRecursively() }
    }
}
