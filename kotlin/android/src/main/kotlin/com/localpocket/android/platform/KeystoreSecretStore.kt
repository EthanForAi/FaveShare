package com.localpocket.android.platform

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import com.localpocket.core.SecretStore
import java.io.File
import java.security.KeyStore
import java.security.MessageDigest
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/** Seals and opens secrets (Android Keystore AES-256-GCM; a fake in JVM tests). */
interface SecretCipher {
    fun seal(plain: ByteArray): ByteArray
    fun open(sealed: ByteArray): ByteArray
}

/**
 * SecretStore for the core (design §4): every secret is sealed by a non-exportable Keystore key
 * and written to `dir` (under noBackupFilesDir; backups are off). One file per key, named by
 * the SHA-256 of the key; writes go through a temp file + rename. Thread-safe.
 */
class KeystoreSecretStore(private val dir: File, private val cipher: SecretCipher = KeystoreCipher()) : SecretStore {
    init { dir.mkdirs() }

    private fun file(key: String): File {
        val h = MessageDigest.getInstance("SHA-256").digest(key.encodeToByteArray()).joinToString("") { "%02x".format(it) }
        return File(dir, "$h.sec")
    }

    @Synchronized
    override fun get(key: String): ByteArray? {
        val f = file(key)
        if (!f.isFile) return null
        return try { cipher.open(f.readBytes()) } catch (e: Exception) { null }
    }

    @Synchronized
    override fun set(key: String, value: ByteArray) {
        val f = file(key)
        val tmp = File(dir, f.name + ".tmp")
        tmp.writeBytes(cipher.seal(value))
        if (!tmp.renameTo(f)) { f.delete(); check(tmp.renameTo(f)) { "secret rename failed" } }
    }

    @Synchronized
    override fun delete(key: String) { file(key).delete() }
}

/** AES-256-GCM with a key in AndroidKeyStore that never leaves it. Output: 12-byte IV ‖ ciphertext+tag. */
class KeystoreCipher(private val alias: String = "com.localpocket.core.secrets") : SecretCipher {
    private fun key(): SecretKey {
        val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (ks.getKey(alias, null) as? SecretKey)?.let { return it }
        val gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        gen.init(
            KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM).setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256).build(),
        )
        return gen.generateKey()
    }

    override fun seal(plain: ByteArray): ByteArray {
        val c = Cipher.getInstance("AES/GCM/NoPadding")
        c.init(Cipher.ENCRYPT_MODE, key())
        return c.iv + c.doFinal(plain)
    }

    override fun open(sealed: ByteArray): ByteArray {
        require(sealed.size > 12)
        val c = Cipher.getInstance("AES/GCM/NoPadding")
        c.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, sealed, 0, 12))
        return c.doFinal(sealed, 12, sealed.size - 12)
    }
}
