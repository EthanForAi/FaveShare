package com.localpocket.shared.theme

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.localpocket.core.AssetLocalState
import com.localpocket.core.DeliveryState
import com.localpocket.core.FavoriteKind

// FaveShare design tokens, ported from apple/Packages/LocalPocketUI/Tokens.swift (`LP`):
// quiet neutral surfaces, one indigo accent, status colours that only carry meaning,
// hairlines over shadows. Same hex values light and dark, so the four apps look like one product.

@Immutable
data class FaveColors(
    val bg: Color,
    val surface: Color,
    val surface2: Color,
    val line: Color,
    val ink: Color,
    val muted: Color,
    /** The only brand colour (actions, selection, links). */
    val primary: Color,
    val onPrimary: Color,
    /** Accent wash for selected rows, chips and icon backgrounds. */
    val primarySoft: Color,
    /** Accent for text on an `ink` background (toasts). */
    val primaryOnInk: Color,
    /** Star glyph and its wash only; never a button fill. */
    val sun: Color,
    val onSun: Color,
    /** Success: synced, verified, online. */
    val mint: Color,
    /** Conflict / attention. */
    val coral: Color,
    /** Information. */
    val sky: Color,
    val grape: Color,
    /** Warning: waiting, off Wi-Fi. */
    val tang: Color,
    val danger: Color,
    val isDark: Boolean,
) {
    val success: Color get() = mint
    val warning: Color get() = tang

    /** Collection colours, indexed by `CollectionInfo.colorIndex` (any integer, wraps). */
    val collectionColors: List<Color> get() = listOf(coral, mint, sky, grape, tang, primary)
    fun collectionColor(i: Int): Color = collectionColors[((i % 6) + 6) % 6]

    /** Accent colour of a favorite's type tile. */
    fun tint(kind: FavoriteKind): Color = when (kind) {
        FavoriteKind.TEXT -> sky
        FavoriteKind.LINK -> primary
        FavoriteKind.IMAGE -> coral
        FavoriteKind.VIDEO -> grape
        FavoriteKind.FILE -> tang
        FavoriteKind.CODE -> mint
    }

    /** Colour of the delivery badge in list rows. */
    fun delivery(state: DeliveryState, localState: AssetLocalState = AssetLocalState.NONE): Color {
        if (localState == AssetLocalState.REMOTE && state == DeliveryState.SYNCED) return muted
        return when (state) {
            DeliveryState.ONLY_HERE -> muted
            DeliveryState.SYNCED -> mint
            DeliveryState.SENDING -> primary
            DeliveryState.WAITING -> tang
            DeliveryState.CONFLICT -> coral
        }
    }

    companion object {
        private fun c(hex: Long) = Color(0xFF000000 or hex)

        val Light = FaveColors(
            bg = c(0xF4F5F7), surface = c(0xFFFFFF), surface2 = c(0xF0F2F5), line = c(0xE1E4EA), ink = c(0x0E1525), muted = c(0x5A6475),
            primary = c(0x3347D1), onPrimary = c(0xFFFFFF), primarySoft = c(0xE9ECFB), primaryOnInk = c(0xA5B1FF),
            sun = c(0xB27800), onSun = c(0xFFFFFF), mint = c(0x167A4E), coral = c(0xC2385A), sky = c(0x2361C4), grape = c(0x7446C4),
            tang = c(0x9E5A00), danger = c(0xC4283A), isDark = false,
        )
        val Dark = FaveColors(
            bg = c(0x0C0E13), surface = c(0x161A22), surface2 = c(0x1C212B), line = c(0x2A303C), ink = c(0xECEFF4), muted = c(0x9AA3B2),
            primary = c(0x8C9BFF), onPrimary = c(0x0B0E1A), primarySoft = c(0x22284A), primaryOnInk = c(0x3347D1),
            sun = c(0xF2B640), onSun = c(0x1F1600), mint = c(0x4CC98F), coral = c(0xFF8BA3), sky = c(0x74AAFF), grape = c(0xB797FF),
            tang = c(0xF0A847), danger = c(0xFF7A85), isDark = true,
        )
    }
}

/** Spacing on a 4-pt grid (LP.space). */
object FaveSpace {
    val xs: Dp = 4.dp
    val s: Dp = 8.dp
    val m: Dp = 12.dp
    val l: Dp = 16.dp
    val xl: Dp = 20.dp
    val xxl: Dp = 24.dp
    val xxxl: Dp = 32.dp
}

/** Corner radii and the hairline width (LP.radiusS/M/L, LP.hairline). */
object FaveShape {
    val radiusS: Dp = 6.dp
    val radiusM: Dp = 10.dp
    val radiusL: Dp = 14.dp
    val hairline: Dp = 1.dp
}

/**
 * Type scale. Apple uses San Francisco at 13 pt body / 12 pt small (Mac); the platform font
 * is used here (Roboto on Android, Segoe UI on Windows). Phones scale with [scale] (1.3 ≈ iPhone 17 pt).
 */
@Immutable
data class FaveType(val scale: Float = 1f) {
    private fun s(v: Int): TextUnit = (v * scale).sp
    val body: TextStyle get() = TextStyle(fontSize = s(13))
    val small: TextStyle get() = TextStyle(fontSize = s(12), fontWeight = FontWeight.Medium)
    val headline: TextStyle get() = TextStyle(fontSize = s(15), fontWeight = FontWeight.SemiBold)
    fun display(size: Int, weight: FontWeight = FontWeight.Bold): TextStyle =
        TextStyle(fontSize = s(size), fontWeight = if (weight == FontWeight.ExtraBold || weight == FontWeight.Black) FontWeight.Bold else weight)
}

val LocalFaveColors = staticCompositionLocalOf { FaveColors.Light }
val LocalFaveType = staticCompositionLocalOf { FaveType() }

/** FaveShare's theme: light/dark tokens from the system setting unless [dark] is given. */
@Composable
fun FaveTheme(dark: Boolean = isSystemInDarkTheme(), type: FaveType = FaveType(), content: @Composable () -> Unit) {
    CompositionLocalProvider(
        LocalFaveColors provides if (dark) FaveColors.Dark else FaveColors.Light,
        LocalFaveType provides type,
        content = content,
    )
}

/** `Fave.colors.primary`, `Fave.type.body` inside [FaveTheme]. */
object Fave {
    val colors: FaveColors @Composable get() = LocalFaveColors.current
    val type: FaveType @Composable get() = LocalFaveType.current
}
