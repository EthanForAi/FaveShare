package com.localpocket.android.platform

import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import androidx.core.content.FileProvider
import java.io.File
import java.util.UUID

/** File names for streamed-in content. */
object InboxNames {
    fun displayName(context: Context, uri: Uri): String? = runCatching {
        context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
            if (c.moveToFirst()) c.getString(0) else null
        }
    }.getOrNull() ?: uri.lastPathSegment?.substringAfterLast('/')

    fun extensionFor(mime: String?): String =
        mime?.let { MimeTypeMap.getSingleton().getExtensionFromMimeType(it) }?.let { ".$it" } ?: ""

    /** A safe single path component ("a/b" → "a-b"), never empty. */
    fun safe(name: String?, fallback: String): String {
        val n = name?.replace('/', '-')?.replace('\u0000', '-')?.trim().orEmpty()
        return if (n.isEmpty() || n == "." || n == "..") fallback else n.take(200)
    }
}

/**
 * Share out (design §4): an ACTION_SEND chooser with FileProvider URIs. The file is hard-linked
 * (or copied) into cache/share/<uuid>/<original name>, so the receiving app sees the real name.
 */
object ShareOut {
    const val AUTHORITY_SUFFIX = ".files"

    fun namedCopy(context: Context, path: String, filename: String?, link: (String, String) -> Boolean = ::linkOrCopy): File {
        val src = File(path)
        val name = shareName(filename, src.name)
        val dir = File(context.cacheDir, "share/${UUID.randomUUID()}").apply { mkdirs() }
        val dst = File(dir, name)
        link(src.path, dst.path)
        return dst
    }

    /**
     * The name the receiving app sees: [filename], or the source file's own name when it is blank
     * (a picture copied on another phone has no name; the core names its file "Image.png"), and
     * the source's extension when the name has none, so the clipboard and other apps see an image
     * type instead of an unknown file.
     */
    fun shareName(filename: String?, srcName: String): String {
        val name = exportName(filename?.takeIf { it.isNotBlank() } ?: srcName)
        val ext = srcName.substringAfterLast('.', "")
        val hasExt = name.lastIndexOf('.') > 0 && name.substringAfterLast('.').isNotEmpty()
        val usableExt = ext.length in 1..8 && ext.all { it.isLetterOrDigit() } && srcName.lastIndexOf('.') > 0
        return if (!hasExt && usableExt) "$name.$ext" else name
    }

    fun exportName(name: String): String = runCatching { com.localpocket.core.ffi.exportFileName(name, "File") }.getOrElse { InboxNames.safe(name, "File") }

    fun linkOrCopy(src: String, dst: String): Boolean =
        runCatching { com.localpocket.core.ffi.linkOrCopyFile(src, dst) }.getOrElse { File(src).copyTo(File(dst), true); false }

    fun uri(context: Context, file: File): Uri = FileProvider.getUriForFile(context, context.packageName + AUTHORITY_SUFFIX, file)

    fun shareText(context: Context, text: String) {
        val send = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text)
        context.startActivity(Intent.createChooser(send, null).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }

    fun shareFile(context: Context, file: File, mime: String?) {
        val u = uri(context, file)
        val send = Intent(Intent.ACTION_SEND).setType(mime ?: "application/octet-stream").putExtra(Intent.EXTRA_STREAM, u)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        send.clipData = ClipData.newRawUri(file.name, u)
        context.startActivity(Intent.createChooser(send, null).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_GRANT_READ_URI_PERMISSION))
    }

    /**
     * The ACTION_SEND / ACTION_SEND_MULTIPLE intent for [text] (null = none) and file [uris]
     * with their [mimes] (same order), before the chooser: no files → text/plain; one file →
     * ACTION_SEND with the stream (and the text); several → ACTION_SEND_MULTIPLE with every
     * stream, typed by what they share (the same type, else its family, else any). Streams also
     * go in clipData so the read grant reaches the chosen app.
     */
    fun sendIntent(text: String?, uris: List<Uri>, mimes: List<String?>): Intent {
        if (uris.isEmpty()) return Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text.orEmpty())
        val i = if (uris.size == 1) Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_STREAM, uris[0])
            else Intent(Intent.ACTION_SEND_MULTIPLE).putParcelableArrayListExtra(Intent.EXTRA_STREAM, ArrayList(uris))
        i.type = commonMime(mimes)
        if (text != null) i.putExtra(Intent.EXTRA_TEXT, text)
        val clip = ClipData.newRawUri(null, uris[0])
        for (u in uris.drop(1)) clip.addItem(ClipData.Item(u))
        i.clipData = clip
        return i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    }

    /** One type for several files: the same type, else the same family (image/ any), else any type. */
    fun commonMime(mimes: List<String?>): String {
        val m = mimes.map { it?.lowercase()?.takeIf { s -> '/' in s } ?: "application/octet-stream" }
        if (m.isEmpty()) return "*/*"
        if (m.all { it == m[0] }) return m[0]
        val family = m[0].substringBefore('/')
        return if (m.all { it.substringBefore('/') == family }) "$family/*" else "*/*"
    }

    /** Shares [text] and [files] (named copies are made here) in one chooser. */
    fun shareMany(context: Context, text: String?, files: List<com.localpocket.android.ui.SharedFile>) {
        val named = files.map { namedCopy(context, it.path, it.filename) }
        val send = sendIntent(text, named.map { uri(context, it) }, files.map { it.mime })
        context.startActivity(Intent.createChooser(send, null).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_GRANT_READ_URI_PERMISSION))
    }

    /** View a file in another app (PDF, documents, video). */
    fun view(context: Context, file: File, mime: String?): Boolean = runCatching {
        val u = uri(context, file)
        context.startActivity(Intent(Intent.ACTION_VIEW).setDataAndType(u, mime ?: "*/*")
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK))
        true
    }.getOrDefault(false)
}
