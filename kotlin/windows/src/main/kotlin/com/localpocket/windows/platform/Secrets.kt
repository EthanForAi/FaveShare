package com.localpocket.windows.platform

import com.localpocket.core.SecretStore
import com.sun.jna.platform.win32.Crypt32Util
import com.sun.jna.platform.win32.WinCrypt
import java.io.File
import java.nio.file.AtomicMoveNotSupportedException
import java.nio.file.Files
import java.nio.file.StandardCopyOption

/** Wraps and unwraps secret bytes for the current Windows user (DPAPI). Behind an interface so tests use a fake. */
interface Dpapi {
    fun protect(plain: ByteArray): ByteArray
    /** Throws when the blob is not ours (another user, corrupted). */
    fun unprotect(blob: ByteArray): ByteArray
}

/** `CryptProtectData` / `CryptUnprotectData` with the current user's key, no UI, an app-specific entropy. */
class WindowsDpapi : Dpapi {
    private val entropy = "FaveShare.LocalPocket.secrets.v1".toByteArray()
    override fun protect(plain: ByteArray): ByteArray =
        Crypt32Util.cryptProtectData(plain, entropy, WinCrypt.CRYPTPROTECT_UI_FORBIDDEN, "FaveShare", null)
    override fun unprotect(blob: ByteArray): ByteArray =
        Crypt32Util.cryptUnprotectData(blob, entropy, WinCrypt.CRYPTPROTECT_UI_FORBIDDEN, null)
}

/**
 * Device-only secret store (design §4): every value wrapped with DPAPI, one file per key in
 * `%LOCALAPPDATA%\LocalPocket\secrets`. Never synced, never backed up by the app. Files are written
 * to a temp name and moved into place, so a crash never leaves half a secret. A file that no
 * longer unwraps (copied from another user or PC) reads as missing, like a Keychain item that
 * is not there, so the core starts fresh instead of crashing.
 */
class DpapiSecretStore(private val dir: File, private val dpapi: Dpapi) : SecretStore {
    init { dir.mkdirs() }

    companion object {
        /** File name for a key: letters, digits, `-_.` kept, every other character as `%XX` of its UTF-8 bytes. */
        fun fileName(key: String): String = buildString {
            for (b in key.toByteArray(Charsets.UTF_8)) {
                val c = b.toInt() and 0xff
                val ch = c.toChar()
                if (c < 0x80 && (ch.isLetterOrDigit() || ch in "-_.")) append(ch) else append('%').append("%02X".format(c))
            }
            if (isEmpty()) append("%")
            append(".dpapi")
        }
    }

    private fun file(key: String) = File(dir, fileName(key))

    @Synchronized override fun get(key: String): ByteArray? {
        val f = file(key)
        if (!f.isFile) return null
        return runCatching { dpapi.unprotect(f.readBytes()) }.getOrNull()
    }

    @Synchronized override fun set(key: String, value: ByteArray) {
        val target = file(key)
        val tmp = File(dir, ".${target.name}.tmp")
        tmp.writeBytes(dpapi.protect(value))
        try {
            Files.move(tmp.toPath(), target.toPath(), StandardCopyOption.REPLACE_EXISTING, StandardCopyOption.ATOMIC_MOVE)
        } catch (_: AtomicMoveNotSupportedException) {
            Files.move(tmp.toPath(), target.toPath(), StandardCopyOption.REPLACE_EXISTING)
        }
    }

    @Synchronized override fun delete(key: String) { file(key).delete() }
}

/** The secret store for this run: DPAPI on Windows; on the Mac dev build a plain file store under the scratch data dir. */
fun platformSecretStore(dataDir: File): SecretStore =
    if (Os.isWindows) DpapiSecretStore(File(dataDir, "secrets"), WindowsDpapi())
    else com.localpocket.core.FileSecretStore(File(dataDir, "secrets-dev"))
