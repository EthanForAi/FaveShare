package com.localpocket.android.platform

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.net.Uri
import android.os.Build
import android.os.PersistableBundle
import com.localpocket.android.model.TextClassifier
import com.localpocket.core.NewClip
import java.io.File
import java.security.MessageDigest
import java.util.UUID

/** What a clipboard item is, before it becomes a History clip or a favorite (port of PastedContent). */
sealed interface PastedContent {
    data class Text(val text: String) : PastedContent
    data class Link(val url: String) : PastedContent
    /** A file copied into our cache (image or document). */
    data class FileCopy(val path: String, val mime: String?) : PastedContent

    /** Kind and size only, for the activity log (never the content). */
    fun logDescription(): String = when (this) {
        is Text -> "text ${text.length} chars"
        is Link -> "link ${url.length} chars"
        is FileCopy -> "file ${mime ?: "?"} ${File(path).length()} bytes"
    }

    fun asClip(readBytes: (String) -> ByteArray = { File(it).readBytes() }): NewClip = when (this) {
        is Text -> NewClip(if (TextClassifier.looksLikeCode(text)) NewClip.Content.Code(text) else NewClip.Content.Text(text), null)
        is Link -> NewClip(NewClip.Content.Link(url), null)
        is FileCopy ->
            if (mime?.startsWith("image/") == true) NewClip(NewClip.Content.ImageData(readBytes(path), mime), null)
            else NewClip(NewClip.Content.File(path, false), null)
    }

    /** A fingerprint to tell "the same clipboard as last time" (Android has no change count before API 33's listeners). */
    fun fingerprint(): String {
        val s = when (this) { is Text -> "t:$text"; is Link -> "l:$url"; is FileCopy -> "f:${File(path).name}:${File(path).length()}" }
        return MessageDigest.getInstance("SHA-256").digest(s.encodeToByteArray()).joinToString("") { "%02x".format(it) }.take(32)
    }

    companion object {
        fun fromString(s: String): PastedContent? {
            val t = s.trim()
            if (t.isEmpty()) return null
            TextClassifier.link(t)?.let { return Link(it) }
            return Text(s)
        }

        /** The sensitive flag password managers set (EXTRA_IS_SENSITIVE, or the pre-33 extra name). */
        fun isSensitive(extras: PersistableBundle?): Boolean =
            extras?.getBoolean("android.content.extra.IS_SENSITIVE", false) == true
    }
}

/** Reads the system clipboard (only works while FaveShare is visible) and writes our copies to it. */
class ClipboardAccess(private val context: Context) {
    private val cm get() = context.getSystemService(ClipboardManager::class.java)
    private val prefs get() = context.getSharedPreferences("clipboard", Context.MODE_PRIVATE)

    /** The current item, or null. Sensitive clips are skipped when [skipSensitive]. */
    fun read(skipSensitive: Boolean = true): PastedContent? {
        val clip = cm.primaryClip ?: return null
        val desc = clip.description
        if (skipSensitive && PastedContent.isSensitive(desc.extras)) return null
        if (clip.itemCount == 0) return null
        val item = clip.getItemAt(0)
        item.uri?.let { uri -> copyFromUri(uri, desc.getMimeType(0))?.let { return it } }
        val text = item.text?.toString() ?: item.coerceToText(context)?.toString() ?: return null
        return PastedContent.fromString(text)
    }

    /** On app open: the clip only when it changed since the last read (or our own write). */
    fun readIfChanged(skipSensitive: Boolean): PastedContent? {
        val c = read(skipSensitive) ?: return null
        val fp = c.fingerprint()
        if (prefs.getString("last", null) == fp) return null
        prefs.edit().putString("last", fp).apply()
        return c
    }

    fun markOwnWrite() { read(false)?.let { prefs.edit().putString("last", it.fingerprint()).apply() } }

    fun copyText(text: String, label: String = "FaveShare") {
        cm.setPrimaryClip(ClipData.newPlainText(label, text))
        markOwnWrite()
    }

    fun copyUri(uri: Uri, label: String) {
        cm.setPrimaryClip(ClipData.newUri(context.contentResolver, label, uri))
        markOwnWrite()
    }

    /** Several files (content URIs) as one clip, e.g. items sent from another device. */
    fun copyUris(uris: List<Pair<Uri, String>>, label: String = "FaveShare") {
        if (uris.isEmpty()) return
        val clip = ClipData.newUri(context.contentResolver, label, uris[0].first)
        for ((u, _) in uris.drop(1)) clip.addItem(context.contentResolver, ClipData.Item(u))
        cm.setPrimaryClip(clip)
        markOwnWrite()
    }

    private fun copyFromUri(uri: Uri, mime: String?): PastedContent? = runCatching {
        val dir = File(context.cacheDir, "paste-${UUID.randomUUID()}").apply { mkdirs() }
        val name = InboxNames.displayName(context, uri) ?: ("Pasted" + InboxNames.extensionFor(mime))
        val out = File(dir, name)
        context.contentResolver.openInputStream(uri)!!.use { i -> out.outputStream().use { i.copyTo(it) } }
        PastedContent.FileCopy(out.path, mime ?: context.contentResolver.getType(uri))
    }.getOrNull()

    companion object {
        val sdk = Build.VERSION.SDK_INT
        @Suppress("unused") val mimeText = ClipDescription.MIMETYPE_TEXT_PLAIN
    }
}
