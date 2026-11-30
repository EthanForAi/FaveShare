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

    /** View a file in another app (PDF, documents, video). */
    fun view(context: Context, file: File, mime: String?): Boolean = runCatching {
        val u = uri(context, file)
        context.startActivity(Intent(Intent.ACTION_VIEW).setDataAndType(u, mime ?: "*/*")
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK))
        true
    }.getOrDefault(false)
}
