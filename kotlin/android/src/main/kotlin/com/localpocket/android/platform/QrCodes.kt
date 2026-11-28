package com.localpocket.android.platform

import android.graphics.Bitmap
import android.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.EncodeHintType
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import com.google.zxing.qrcode.QRCodeWriter

/** QR codes for invites (ZXing, offline). */
object QrCodes {
    /** The module matrix as rows of booleans (tests). */
    fun matrix(text: String, size: Int): Array<BooleanArray> {
        val m = QRCodeWriter().encode(text, BarcodeFormat.QR_CODE, size, size, mapOf(EncodeHintType.MARGIN to 1))
        return Array(m.height) { y -> BooleanArray(m.width) { x -> m[x, y] } }
    }

    fun bitmap(text: String, size: Int): ImageBitmap {
        val m = matrix(text, size)
        val b = Bitmap.createBitmap(m[0].size, m.size, Bitmap.Config.ARGB_8888)
        for (y in m.indices) for (x in m[y].indices) b.setPixel(x, y, if (m[y][x]) Color.BLACK else Color.WHITE)
        return b.asImageBitmap()
    }

    /** Decodes a QR code from a camera frame's luminance plane, or null. */
    fun decode(y: ByteArray, width: Int, height: Int, rowStride: Int): String? = runCatching {
        val src = PlanarYUVLuminanceSource(y, rowStride, height, 0, 0, width, height, false)
        QRCodeReader().decode(BinaryBitmap(HybridBinarizer(src)), mapOf(DecodeHintType.TRY_HARDER to true)).text
    }.getOrNull()
}
