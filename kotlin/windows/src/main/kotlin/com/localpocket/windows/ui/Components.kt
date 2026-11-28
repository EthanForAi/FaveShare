package com.localpocket.windows.ui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.hoverable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsHoveredAsState
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.Icon
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.toComposeImageBitmap
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.localpocket.core.DeviceKind
import com.localpocket.core.FavoriteKind
import com.localpocket.shared.components.KindTile
import com.localpocket.shared.theme.Fave
import com.localpocket.shared.theme.FaveShape
import com.localpocket.windows.model.Toasts
import com.localpocket.windows.t
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.File
import javax.imageio.ImageIO

// The Mac app's custom components (Components.swift) in Compose: pills, chips, cards, banners,
// header, search, empty states, star, toast, brand mark. Same sizes and tokens as LocalPocketUI.

val Mono = FontFamily.Monospace

/** A test tag on a node that also carries its children's text (for tests and screen readers). */
fun Modifier.tagged(tag: String): Modifier = this.testTag(tag).semantics(mergeDescendants = true) {}

@Composable
fun Txt(
    text: String,
    size: Float = 13f,
    weight: FontWeight = FontWeight.Normal,
    color: Color = Fave.colors.ink,
    modifier: Modifier = Modifier,
    maxLines: Int = Int.MAX_VALUE,
    family: FontFamily? = null,
    letterSpacing: Float = 0f,
) {
    BasicText(
        text, modifier,
        style = TextStyle(fontSize = size.sp, fontWeight = weight, color = color, fontFamily = family, letterSpacing = letterSpacing.sp),
        maxLines = maxLines, overflow = TextOverflow.Ellipsis,
    )
}

/** Text with **bold** runs, like the Mac's markdown Text in banners. */
@Composable
fun MdTxt(text: String, size: Float = 13f, color: Color = Fave.colors.ink, modifier: Modifier = Modifier) {
    BasicText(markdownBold(text), modifier, style = TextStyle(fontSize = size.sp, color = color))
}

fun markdownBold(s: String): AnnotatedString = buildAnnotatedString {
    val parts = s.split("**")
    parts.forEachIndexed { i, p -> if (i % 2 == 1) withStyle(SpanStyle(fontWeight = FontWeight.SemiBold)) { append(p) } else append(p) }
}

@Composable
fun Ic(icon: ImageVector, tint: Color = Fave.colors.ink, size: Dp = 15.dp, description: String? = null) {
    Icon(icon, description, tint = tint, modifier = Modifier.size(size))
}

enum class PillKind { PRIMARY, GHOST, DANGER, TEXT }

/** PillButtonStyle: primary (indigo), ghost (secondary, hairline), danger, text. */
@Composable
fun Pill(
    title: String,
    kind: PillKind = PillKind.GHOST,
    icon: ImageVector? = null,
    enabled: Boolean = true,
    big: Boolean = false,
    tint: Color? = null,
    modifier: Modifier = Modifier,
    tag: String? = null,
    onClick: () -> Unit,
) {
    val c = Fave.colors
    val h = if (big) 40.dp else 30.dp
    val shape = RoundedCornerShape(if (big) FaveShape.radiusM else 7.dp)
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    val hovered by interaction.collectIsHoveredAsState()
    val fg = tint ?: when (kind) { PillKind.PRIMARY -> c.onPrimary; PillKind.GHOST -> c.ink; PillKind.DANGER -> Color.White; PillKind.TEXT -> c.primary }
    val bg = when (kind) { PillKind.PRIMARY -> c.primary; PillKind.GHOST -> if (hovered) c.surface2 else c.surface; PillKind.DANGER -> c.danger; PillKind.TEXT -> Color.Transparent }
    Row(
        modifier
            .then(if (tag != null) Modifier.testTag(tag) else Modifier)
            .heightIn(min = h)
            .clip(shape)
            .background(bg, shape)
            .then(if (kind == PillKind.GHOST) Modifier.border(FaveShape.hairline, c.line, shape) else Modifier)
            .background(if (pressed) Color.Black.copy(alpha = 0.08f) else Color.Transparent, shape)
            .clickable(interaction, null, enabled = enabled, role = Role.Button, onClick = onClick)
            .semantics { contentDescription = title }
            .alpha(if (enabled) 1f else 0.45f)
            .padding(horizontal = if (kind == PillKind.TEXT) 6.dp else 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (icon != null) Ic(icon, fg, 14.dp)
        Txt(title, if (big) 14f else 13f, if (kind == PillKind.GHOST) FontWeight.Medium else FontWeight.SemiBold, fg, maxLines = 1)
    }
}

/** Square ghost button with an icon (IconButton). */
@Composable
fun IconPill(icon: ImageVector, label: String, tint: Color = Fave.colors.ink, enabled: Boolean = true, tag: String? = null, onClick: () -> Unit) {
    val c = Fave.colors
    val shape = RoundedCornerShape(7.dp)
    val interaction = remember { MutableInteractionSource() }
    val hovered by interaction.collectIsHoveredAsState()
    Tooltip(label) {
        Box(
            Modifier.then(if (tag != null) Modifier.testTag(tag) else Modifier).size(30.dp).clip(shape)
                .background(if (hovered) c.surface2 else c.surface, shape).border(FaveShape.hairline, c.line, shape)
                .clickable(interaction, null, enabled = enabled, role = Role.Button, onClick = onClick)
                .semantics { contentDescription = label }
                .alpha(if (enabled) 1f else 0.45f),
            contentAlignment = Alignment.Center,
        ) { Ic(icon, tint, 15.dp) }
    }
}

@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
fun Tooltip(text: String, content: @Composable () -> Unit) {
    val c = Fave.colors
    androidx.compose.foundation.TooltipArea(
        tooltip = {
            Box(Modifier.background(c.ink, RoundedCornerShape(6.dp)).padding(horizontal = 8.dp, vertical = 4.dp)) { Txt(text, 12f, color = c.bg) }
        },
        delayMillis = 600,
    ) { content() }
}

@Composable
fun Chip(title: String, on: Boolean, tag: String? = null, onClick: () -> Unit) {
    val c = Fave.colors
    val shape = RoundedCornerShape(7.dp)
    Box(
        Modifier.then(if (tag != null) Modifier.testTag(tag) else Modifier).heightIn(min = 26.dp).clip(shape)
            .background(if (on) c.primarySoft else c.surface, shape)
            .border(FaveShape.hairline, if (on) c.primary.copy(alpha = 0.45f) else c.line, shape)
            .clickable(role = Role.Tab, onClick = onClick).padding(horizontal = 11.dp),
        contentAlignment = Alignment.Center,
    ) { Txt(title, 12.5f, if (on) FontWeight.SemiBold else FontWeight.Medium, if (on) c.primary else c.ink) }
}

@Composable
fun Card(title: String? = null, padding: Dp = 12.dp, modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    val c = Fave.colors
    val shape = RoundedCornerShape(FaveShape.radiusL)
    Column(
        modifier.fillMaxWidth().background(c.surface, shape).border(FaveShape.hairline, c.line, shape).padding(padding),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (title != null) Txt(title, 13f, FontWeight.SemiBold)
        content()
    }
}

@Composable
fun NoteBanner(icon: ImageVector, tint: Color, text: String, modifier: Modifier = Modifier, trailing: @Composable RowScope.() -> Unit = {}) {
    val c = Fave.colors
    val shape = RoundedCornerShape(FaveShape.radiusM)
    Row(
        modifier.fillMaxWidth().clip(shape).background(c.surface2, shape).border(FaveShape.hairline, c.line, shape)
            .drawLeftBar(tint).padding(horizontal = 12.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Ic(icon, tint, 16.dp)
        MdTxt(text, 13f, modifier = Modifier.weight(1f))
        trailing()
    }
}

private fun Modifier.drawLeftBar(color: Color) = this.then(Modifier.drawBehindBar(color))

private fun Modifier.drawBehindBar(color: Color): Modifier = this.drawBehind {
    drawRect(color, size = androidx.compose.ui.geometry.Size(3.dp.toPx(), size.height))
}

@Composable
fun CollectionDot(color: Color, size: Dp = 10.dp) {
    Box(Modifier.size(size), contentAlignment = Alignment.Center) { Box(Modifier.size(size * 0.85f).background(color, CircleShape)) }
}

/** Title, count, accessory, search and trailing buttons (ScreenHeader). */
@Composable
fun ScreenHeader(
    title: String,
    count: String? = null,
    accessory: @Composable RowScope.() -> Unit = {},
    search: (@Composable () -> Unit)? = null,
    trailing: @Composable RowScope.() -> Unit = {},
) {
    BoxWithConstraints(Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, top = 16.dp, bottom = 10.dp)) {
        val narrow = maxWidth < 560.dp
        val wide = maxWidth > 700.dp
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(Modifier.heightIn(min = 30.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Txt(title, 22f, FontWeight.Bold, maxLines = 1, letterSpacing = -0.3f, modifier = Modifier.semantics { heading() })
                if (count != null) Txt(count, 13f, color = Fave.colors.muted, maxLines = 1)
                accessory()
                Spacer(Modifier.weight(1f).widthIn(min = 8.dp))
                if (search != null && !narrow) Box(Modifier.width(if (wide) 230.dp else 170.dp)) { search() }
                trailing()
            }
            if (search != null && narrow) search()
        }
    }
}

/** Search field with a magnifier, clear button and focus ring (Ctrl+F focuses it). */
@Composable
fun SearchField(prompt: String, text: String, onChange: (String) -> Unit, focus: FocusRequester = remember { FocusRequester() }, tag: String = "search") {
    val c = Fave.colors
    var focused by remember { mutableStateOf(false) }
    val shape = RoundedCornerShape(8.dp)
    Row(
        Modifier.fillMaxWidth().heightIn(min = 30.dp).background(c.surface2, shape)
            .border(if (focused) 1.5.dp else FaveShape.hairline, if (focused) c.primary else c.line, shape).padding(horizontal = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Ic(Icons.Outlined.Search, c.muted, 15.dp)
        Box(Modifier.weight(1f)) {
            if (text.isEmpty()) Txt(prompt, 13f, color = c.muted, maxLines = 1)
            BasicTextField(
                text, onChange, singleLine = true,
                textStyle = TextStyle(fontSize = 13.sp, color = c.ink),
                cursorBrush = SolidColor(c.primary),
                modifier = Modifier.fillMaxWidth().focusRequester(focus).onFocusChanged { focused = it.isFocused }.testTag(tag)
                    .semantics { contentDescription = prompt },
            )
        }
        if (text.isNotEmpty()) {
            Box(Modifier.clickable { onChange("") }.semantics { contentDescription = t("Clear search") }) { Ic(Icons.Filled.Cancel, c.muted, 14.dp) }
        }
    }
}

/** A plain text field in the app's style (TextField .roundedBorder / the sheets' fields). */
@Composable
fun Field(
    value: String,
    onChange: (String) -> Unit,
    placeholder: String,
    modifier: Modifier = Modifier,
    password: Boolean = false,
    mono: Boolean = false,
    singleLine: Boolean = true,
    minHeight: Dp = 30.dp,
    tag: String? = null,
    focus: FocusRequester? = null,
    onSubmit: (() -> Unit)? = null,
    size: Float = 13f,
) {
    val c = Fave.colors
    var focused by remember { mutableStateOf(false) }
    val shape = RoundedCornerShape(8.dp)
    Box(
        modifier.heightIn(min = minHeight).background(c.surface2, shape)
            .border(if (focused) 1.5.dp else FaveShape.hairline, if (focused) c.primary else c.line, shape)
            .padding(horizontal = 10.dp, vertical = 6.dp),
        contentAlignment = if (singleLine) Alignment.CenterStart else Alignment.TopStart,
    ) {
        if (value.isEmpty()) Txt(placeholder, size, color = c.muted, maxLines = 1, family = if (mono) Mono else null)
        BasicTextField(
            value, onChange, singleLine = singleLine,
            textStyle = TextStyle(fontSize = size.sp, color = c.ink, fontFamily = if (mono) Mono else null),
            cursorBrush = SolidColor(c.primary),
            visualTransformation = if (password) PasswordVisualTransformation() else VisualTransformation.None,
            keyboardActions = KeyboardActions(onDone = { onSubmit?.invoke() }, onGo = { onSubmit?.invoke() }),
            keyboardOptions = KeyboardOptions.Default,
            modifier = Modifier.fillMaxWidth()
                .then(if (focus != null) Modifier.focusRequester(focus) else Modifier)
                .onFocusChanged { focused = it.isFocused }
                .then(if (tag != null) Modifier.testTag(tag) else Modifier)
                .semantics { contentDescription = placeholder }
                .onEnter(singleLine) { onSubmit?.invoke() },
        )
    }
}

/** Enter submits a single-line field. */
fun Modifier.onEnter(enabled: Boolean, action: () -> Unit): Modifier = if (!enabled) this else this.onPreviewKeyEvent { e ->
    if (e.type == KeyEventType.KeyDown && (e.key == Key.Enter || e.key == Key.NumPadEnter)) { action(); true } else false
}

@Composable
fun EmptyState(title: String, message: String, icon: ImageVector = Icons.Outlined.AutoAwesome, modifier: Modifier = Modifier) {
    val c = Fave.colors
    Column(modifier.fillMaxWidth().padding(vertical = 40.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Column(Modifier.widthIn(max = 280.dp), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Box(Modifier.padding(bottom = 6.dp).size(52.dp).background(c.surface2, RoundedCornerShape(FaveShape.radiusL)).border(FaveShape.hairline, c.line, RoundedCornerShape(FaveShape.radiusL)), contentAlignment = Alignment.Center) {
                Ic(icon, c.muted, 22.dp)
            }
            Txt(title, 15f, FontWeight.SemiBold)
            BasicText(message, style = TextStyle(fontSize = 13.sp, color = c.muted, textAlign = androidx.compose.ui.text.style.TextAlign.Center))
        }
    }
}

@Composable
fun StarButton(on: Boolean, dimmed: Boolean, burst: Boolean, tag: String? = null, onClick: () -> Unit) {
    val c = Fave.colors
    val interaction = remember { MutableInteractionSource() }
    val hovered by interaction.collectIsHoveredAsState()
    val label = if (on) t("In Favorites") else t("Save to Favorites")
    Box(
        Modifier.then(if (tag != null) Modifier.testTag(tag) else Modifier).size(32.dp).clip(RoundedCornerShape(8.dp))
            .background(if (hovered) c.surface2 else Color.Transparent).hoverable(interaction)
            .clickable(interaction, null, role = Role.Button, onClick = onClick).semantics { contentDescription = label }.alpha(if (dimmed) 0.4f else 1f),
        contentAlignment = Alignment.Center,
    ) { Ic(if (on) Icons.Filled.Star else Icons.Outlined.StarOutline, if (on) c.sun else c.muted, if (burst) 20.dp else 17.dp) }
}

@Composable
fun TrustFootnote() {
    val c = Fave.colors
    Row(horizontalArrangement = Arrangement.spacedBy(5.dp), verticalAlignment = Alignment.CenterVertically) {
        Ic(Icons.Outlined.Shield, c.muted, 12.dp)
        Txt(t("End-to-end encrypted · No server"), 10.5f, FontWeight.Medium, c.muted, maxLines = 1)
    }
}

/** The pocket glyph on an indigo tile (the brand mark). */
@Composable
fun PocketMark(size: Dp = 34.dp) {
    val c = Fave.colors
    Canvas(Modifier.size(size)) {
        val r = size.toPx() * 0.26f
        drawRoundRect(Brush.verticalGradient(listOf(c.primary, c.primary.copy(alpha = 0.86f))), cornerRadius = androidx.compose.ui.geometry.CornerRadius(r, r))
        val pad = size.toPx() * 0.2f
        val box = size.toPx() - 2 * pad
        val u = box / 24f
        fun p(x: Float, y: Float) = Offset(pad + x * u, pad + y * u)
        val path = Path().apply {
            moveTo(p(5f, 5f).x, p(5f, 5f).y); lineTo(p(19f, 5f).x, p(19f, 5f).y); lineTo(p(19f, 12f).x, p(19f, 12f).y)
            arcTo(androidx.compose.ui.geometry.Rect(p(5f, 5f), p(19f, 19f)), 0f, 180f, false)
            close()
            moveTo(p(9f, 10f).x, p(9f, 10f).y); lineTo(p(12f, 13f).x, p(12f, 13f).y); lineTo(p(15f, 10f).x, p(15f, 10f).y)
        }
        drawPath(path, c.onPrimary, style = Stroke(width = size.toPx() / 13f, cap = StrokeCap.Round, join = StrokeJoin.Round))
    }
}

/** Toast at the bottom of a window (ToastOverlay). */
@Composable
fun ToastOverlay(toasts: Toasts, onUndo: () -> Unit) {
    val c = Fave.colors
    val toast = toasts.current
    Box(Modifier.fillMaxSize().padding(bottom = 18.dp), contentAlignment = Alignment.BottomCenter) {
        AnimatedVisibility(toast != null, enter = fadeIn() + slideInVertically { it / 2 }, exit = fadeOut() + slideOutVertically { it / 2 }) {
            val tt = toast ?: return@AnimatedVisibility
            Row(
                Modifier.widthIn(max = 520.dp).background(c.ink, RoundedCornerShape(FaveShape.radiusM)).padding(horizontal = 14.dp, vertical = 10.dp).testTag("toast"),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                val icon = when (tt.style) {
                    Toasts.Style.SUCCESS -> Icons.Filled.CheckCircle
                    Toasts.Style.WARNING -> Icons.Filled.Warning
                    Toasts.Style.ERROR -> Icons.Filled.Error
                    Toasts.Style.INFO -> null
                }
                val tint = when (tt.style) {
                    Toasts.Style.SUCCESS -> if (c.isDark) Color(0xFF167A4E) else Color(0xFF4CC98F)
                    Toasts.Style.WARNING -> if (c.isDark) Color(0xFF9E5A00) else Color(0xFFF0A847)
                    Toasts.Style.ERROR -> if (c.isDark) Color(0xFFC2385A) else Color(0xFFFF8BA3)
                    Toasts.Style.INFO -> c.bg
                }
                if (icon != null) Ic(icon, tint, 16.dp)
                Txt(tt.message, 13f, FontWeight.Medium, c.bg, modifier = Modifier.weight(1f, fill = false))
                if (tt.hasUndo) Box(Modifier.clickable(onClick = onUndo).testTag("toast.undo")) { Txt(t("Undo"), 13f, FontWeight.Bold, c.primaryOnInk) }
            }
        }
    }
}

/** Device kind icon (the Mac's SF Symbol per kind). */
fun DeviceKind.icon(): ImageVector = when (this) {
    DeviceKind.MAC -> Icons.Outlined.LaptopMac
    DeviceKind.IPHONE -> Icons.Outlined.PhoneIphone
    DeviceKind.IPAD -> Icons.Outlined.TabletMac
    DeviceKind.WINDOWS -> Icons.Outlined.DesktopWindows
    DeviceKind.ANDROID -> Icons.Outlined.PhoneAndroid
    DeviceKind.OTHER -> Icons.Outlined.Devices
}

/** Type icons inside a KindTile (instead of the shared glyphs). */
fun FavoriteKind.icon(): ImageVector = when (this) {
    FavoriteKind.TEXT -> Icons.Outlined.Notes
    FavoriteKind.LINK -> Icons.Outlined.Link
    FavoriteKind.IMAGE -> Icons.Outlined.Image
    FavoriteKind.VIDEO -> Icons.Filled.PlayArrow
    FavoriteKind.FILE -> Icons.Outlined.Description
    FavoriteKind.CODE -> Icons.Outlined.Code
}

@Composable
fun Tile(kind: FavoriteKind, size: Dp = 40.dp) {
    val tint = Fave.colors.tint(kind)
    KindTile(kind, size) { Ic(kind.icon(), tint, size * 0.45f) }
}

/** Loads a picture off the UI thread (cached by path and size). */
object ImageCache {
    private val cache = object : LinkedHashMap<String, ImageBitmap>(64, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, ImageBitmap>?) = size > 300
    }

    fun cached(path: String, max: Int): ImageBitmap? = synchronized(cache) { cache["$path@$max"] }

    suspend fun load(path: String, max: Int): ImageBitmap? {
        cached(path, max)?.let { return it }
        val img = withContext(Dispatchers.IO) {
            runCatching { ImageIO.read(File(path))?.let { com.localpocket.windows.platform.ImageScale.fit(it, max).toComposeImageBitmap() } }.getOrNull()
        } ?: return null
        synchronized(cache) { cache["$path@$max"] = img }
        return img
    }

    suspend fun fromBytes(key: String, bytes: ByteArray, max: Int): ImageBitmap? {
        synchronized(cache) { cache[key] }?.let { return it }
        val img = withContext(Dispatchers.IO) {
            runCatching { ImageIO.read(java.io.ByteArrayInputStream(bytes))?.let { com.localpocket.windows.platform.ImageScale.fit(it, max).toComposeImageBitmap() } }.getOrNull()
        } ?: return null
        synchronized(cache) { cache[key] = img }
        return img
    }
}

@Composable
fun PathImage(path: String?, max: Int, modifier: Modifier, crop: Boolean = true, fallback: @Composable () -> Unit) {
    var img by remember(path, max) { mutableStateOf(path?.let { ImageCache.cached(it, max) }) }
    LaunchedEffect(path, max) { if (path != null && img == null) img = ImageCache.load(path, max) }
    val b = img
    if (b != null) Image(b, null, modifier, contentScale = if (crop) ContentScale.Crop else ContentScale.Fit) else fallback()
}

/** "Here", "Online", "Away" pill with a dot. */
@Composable
fun StatusDotPill(text: String, tint: Color) = com.localpocket.shared.components.StatusPill(text, tint)

/** Small grey key cap ("Ctrl+Alt+V", "Enter"). */
@Composable
fun KeyCap(text: String) {
    val c = Fave.colors
    Box(Modifier.background(c.surface2, RoundedCornerShape(4.dp)).border(1.dp, c.line, RoundedCornerShape(4.dp)).padding(horizontal = 5.dp, vertical = 1.dp)) {
        Txt(text, 11f, FontWeight.Medium, c.muted, family = Mono, maxLines = 1)
    }
}

@Composable
fun Divider(modifier: Modifier = Modifier) { Box(modifier.fillMaxWidth().height(FaveShape.hairline).background(Fave.colors.line)) }

@Composable
fun VDivider(modifier: Modifier = Modifier) { Box(modifier.fillMaxHeight().width(FaveShape.hairline).background(Fave.colors.line)) }
