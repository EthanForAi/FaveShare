package com.localpocket.shared.components

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.localpocket.core.AssetLocalState
import com.localpocket.core.CoreText
import com.localpocket.core.DeliveryState
import com.localpocket.core.FavoriteKind
import com.localpocket.shared.theme.Fave
import com.localpocket.shared.theme.FaveShape

// A few shared components (LocalPocketUI: KindTile, DeliveryBadge, StatusPill). Icons are
// left to the platforms (Material Symbols on Android, Fluent on Windows); the tile shows a
// short glyph until they add theirs.

/** Glyph shown in a [KindTile] when the platform passes no icon. */
fun FavoriteKind.glyph(): String = when (this) {
    FavoriteKind.TEXT -> "¶"
    FavoriteKind.LINK -> "↗"
    FavoriteKind.IMAGE -> "▣"
    FavoriteKind.VIDEO -> "▶"
    FavoriteKind.FILE -> "▤"
    FavoriteKind.CODE -> "</>"
}

/** Rounded square tile in the type's tint (10 % wash, 16 % hairline), with an icon or glyph. */
@Composable
fun KindTile(kind: FavoriteKind, size: Dp = 40.dp, icon: (@Composable () -> Unit)? = null) {
    val tint = Fave.colors.tint(kind)
    val shape = RoundedCornerShape(size * 0.24f)
    Box(
        Modifier.size(size).background(tint.copy(alpha = 0.10f), shape).border(FaveShape.hairline, tint.copy(alpha = 0.16f), shape)
            .semantics { contentDescription = CoreText.kindWord(kind) },
        contentAlignment = Alignment.Center,
    ) {
        if (icon != null) icon() else BasicText(kind.glyph(), style = TextStyle(color = tint, fontSize = (size.value * 0.38f).sp, fontWeight = FontWeight.Medium))
    }
}

/** Text of the small status label in rows ("Synced", "Sending…", "Waiting", "Pick a version", or a size). */
fun deliveryBadgeText(state: DeliveryState, localState: AssetLocalState, byteSize: Long?): String {
    if (localState == AssetLocalState.REMOTE && state == DeliveryState.SYNCED && byteSize != null) return CoreText.bytes(byteSize)
    return when (state) {
        DeliveryState.ONLY_HERE -> CoreText.l("Only here")
        DeliveryState.SYNCED -> CoreText.l("Synced")
        DeliveryState.SENDING -> CoreText.l("Sending…")
        DeliveryState.WAITING -> CoreText.l("Waiting")
        DeliveryState.CONFLICT -> CoreText.l("Pick a version")
    }
}

@Composable
fun DeliveryBadge(state: DeliveryState, localState: AssetLocalState = AssetLocalState.NONE, byteSize: Long? = null) {
    BasicText(
        deliveryBadgeText(state, localState, byteSize),
        style = Fave.type.small.copy(color = Fave.colors.delivery(state, localState)),
    )
}

/** Pill with a coloured dot ("Nearby", "Off Wi-Fi"). */
@Composable
fun StatusPill(text: String, tint: Color = Fave.colors.mint) {
    val c = Fave.colors
    Row(
        Modifier.background(c.surface2, CircleShape).border(FaveShape.hairline, c.line, CircleShape).padding(horizontal = 9.dp, vertical = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(6.dp).background(tint, CircleShape))
        BasicText(text, style = Fave.type.small.copy(color = c.ink))
    }
}
