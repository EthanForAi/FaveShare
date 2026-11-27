package com.localpocket.windows.platform

import java.io.File
import java.io.RandomAccessFile
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import java.nio.channels.FileChannel
import java.nio.channels.FileLock
import java.security.SecureRandom
import kotlin.concurrent.thread

/** What a launch asks for: show the window (unless `--background`) and save these files ("Send to → FaveShare"). */
data class LaunchRequest(val files: List<String>, val background: Boolean) {
    companion object {
        /** Command-line arguments → request. Flags start with `--`; everything else is a file path. */
        fun parse(args: List<String>): LaunchRequest {
            val files = args.filter { !it.startsWith("--") && it.isNotBlank() }
            return LaunchRequest(files, background = StartAtLogin.BACKGROUND_ARG in args)
        }

        /** Wire format between instances: one line per item, `B` (background) or `F <path>`. */
        fun encode(r: LaunchRequest): String = buildString {
            if (r.background) append("B\n")
            for (f in r.files) append("F ").append(f.replace("\n", " ")).append('\n')
        }

        fun decode(text: String): LaunchRequest {
            val lines = text.split('\n')
            return LaunchRequest(lines.filter { it.startsWith("F ") }.map { it.drop(2) }, lines.any { it == "B" })
        }
    }
}

/**
 * One FaveShare per Windows user (a second start would open the same data folder twice). The first
 * instance holds a lock on `<data>/instance.lock` and listens on a loopback port written, with a
 * random token, to `<data>/instance.port`. A later launch finds the lock taken, sends its request
 * (files from "Send to", or just "show the window") to that port and exits. Loopback only, and the
 * token proves the sender can read this user's data folder.
 */
class SingleInstance private constructor(private val dir: File, private val lock: FileLock?, private val channel: FileChannel?) {
    private var server: ServerSocket? = null

    companion object {
        /** Tries to become the primary instance; null when another instance already holds the lock. */
        fun acquire(dataDir: File): SingleInstance? {
            dataDir.mkdirs()
            val ch = RandomAccessFile(File(dataDir, "instance.lock"), "rw").channel
            val l = try { ch.tryLock() } catch (_: Exception) { null }
            if (l == null) { ch.close(); return null }
            return SingleInstance(dataDir, l, ch)
        }

        /** Sends [request] to the running instance. True when it acknowledged. */
        fun handOff(dataDir: File, request: LaunchRequest, timeoutMs: Int = 3000): Boolean {
            val info = runCatching { File(dataDir, "instance.port").readText().trim().split(' ') }.getOrNull() ?: return false
            val port = info.getOrNull(0)?.toIntOrNull() ?: return false
            val token = info.getOrNull(1) ?: return false
            return runCatching {
                Socket().use { s ->
                    s.connect(InetSocketAddress(InetAddress.getLoopbackAddress(), port), timeoutMs)
                    s.soTimeout = timeoutMs
                    s.getOutputStream().write("$token\n${LaunchRequest.encode(request)}\u0000".toByteArray(Charsets.UTF_8))
                    s.getOutputStream().flush()
                    s.getInputStream().read() == 'K'.code
                }
            }.getOrDefault(false)
        }
    }

    /** Starts listening; [onRequest] runs on a background thread for every valid hand-off. */
    fun listen(onRequest: (LaunchRequest) -> Unit) {
        val token = ByteArray(16).also { SecureRandom().nextBytes(it) }.joinToString("") { "%02x".format(it) }
        val ss = ServerSocket(0, 8, InetAddress.getLoopbackAddress())
        server = ss
        File(dir, "instance.port").writeText("${ss.localPort} $token")
        thread(isDaemon = true, name = "FaveShare-instance") {
            while (!ss.isClosed) {
                val s = try { ss.accept() } catch (_: Exception) { break }
                runCatching {
                    s.use {
                        it.soTimeout = 3000
                        val bytes = java.io.ByteArrayOutputStream()
                        val input = it.getInputStream()
                        while (bytes.size() < 1_000_000) {
                            val b = input.read()
                            if (b <= 0) break
                            bytes.write(b)
                        }
                        val text = bytes.toString(Charsets.UTF_8)
                        if (text.substringBefore('\n') == token) {
                            it.getOutputStream().write('K'.code)
                            onRequest(LaunchRequest.decode(text.substringAfter('\n', "")))
                        }
                    }
                }
            }
        }
    }

    fun close() {
        runCatching { server?.close() }
        runCatching { File(dir, "instance.port").delete() }
        runCatching { lock?.release(); channel?.close() }
    }
}
