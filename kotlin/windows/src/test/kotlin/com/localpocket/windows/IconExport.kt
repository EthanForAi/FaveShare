package com.localpocket.windows

import java.io.ByteArrayOutputStream
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import javax.imageio.ImageIO

/** Writes packaging/FaveShare.ico (16–256 px PNG entries) from the app's pocket mark. Run once when the mark changes. */
object IconExport {
    fun ico(sizes: List<Int> = listOf(16, 24, 32, 48, 64, 128, 256)): ByteArray {
        val pngs = sizes.map { s -> ByteArrayOutputStream().also { ImageIO.write(appIcon(s), "png", it) }.toByteArray() }
        val header = 6 + 16 * sizes.size
        val buf = ByteBuffer.allocate(header + pngs.sumOf { it.size }).order(ByteOrder.LITTLE_ENDIAN)
        buf.putShort(0).putShort(1).putShort(sizes.size.toShort())
        var offset = header
        sizes.forEachIndexed { i, s ->
            buf.put((if (s >= 256) 0 else s).toByte()).put((if (s >= 256) 0 else s).toByte()).put(0).put(0)
            buf.putShort(1).putShort(32).putInt(pngs[i].size).putInt(offset)
            offset += pngs[i].size
        }
        pngs.forEach { buf.put(it) }
        return buf.array()
    }

    @JvmStatic fun main(args: Array<String>) {
        val out = File(args.firstOrNull() ?: "packaging/FaveShare.ico")
        out.parentFile.mkdirs()
        out.writeBytes(ico())
        ImageIO.write(appIcon(512), "png", File(out.parentFile, "FaveShare.png"))
        println("wrote $out")
    }
}
