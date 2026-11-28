package com.localpocket.android.ui

import android.graphics.BitmapFactory
import androidx.compose.animation.core.*
import androidx.compose.foundation.*
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.*
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.scale
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.*
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.localpocket.android.l10n.t
import com.localpocket.android.model.PasswordStrength
import com.localpocket.core.DeviceKind
import com.localpocket.core.FavoriteKind
import com.localpocket.shared.components.KindTile
import com.localpocket.shared.theme.Fave
import com.localpocket.shared.theme.FaveColors
import com.localpocket.shared.theme.FaveShape
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.File

// Building blocks ported from the iPhone app's Components.swift (hairline cards, quiet notes with
// a coloured icon, chips, indigo buttons, the logo mark, a calm radar).

/** iOS Dynamic Type sizes at the default setting. */
object Ty {
    val largeTitle = TextStyle(fontSize = 32.sp, fontWeight = FontWeight.Bold, lineHeight = 38.sp)
    val title2 = TextStyle(fontSize = 22.sp, fontWeight = FontWeight.Bold)
    val title3 = TextStyle(fontSize = 20.sp, fontWeight = FontWeight.SemiBold)
    val headline = TextStyle(fontSize = 17.sp, fontWeight = FontWeight.SemiBold)
    val body = TextStyle(fontSize = 17.sp)
    val bodyMedium = TextStyle(fontSize = 17.sp, fontWeight = FontWeight.Medium)
    val sub = TextStyle(fontSize = 15.sp, lineHeight = 20.sp)
    val subSemi = TextStyle(fontSize = 15.sp, fontWeight = FontWeight.SemiBold, lineHeight = 20.sp)
    val foot = TextStyle(fontSize = 13.sp, lineHeight = 18.sp)
    val footSemi = TextStyle(fontSize = 13.sp, fontWeight = FontWeight.SemiBold, lineHeight = 18.sp)
    val caption = TextStyle(fontSize = 12.sp)
    val mono = TextStyle(fontSize = 17.sp, fontFamily = FontFamily.Monospace)
}

val Radius = RoundedCornerShape(FaveShape.radiusM)
val RadiusL = RoundedCornerShape(FaveShape.radiusL)

/** `**bold**` markers in catalog strings → bold spans. */
fun bolded(s: String): AnnotatedString = buildAnnotatedString {
    val parts = s.split("**")
    parts.forEachIndexed { i, p -> if (i % 2 == 1) pushStyle(SpanStyle(fontWeight = FontWeight.SemiBold)).also { append(p); pop() } else append(p) }
}

@Composable
fun Txt(text: String, style: TextStyle, color: Color = Fave.colors.ink, modifier: Modifier = Modifier, maxLines: Int = Int.MAX_VALUE) =
    Text(text, modifier, color = color, style = style, maxLines = maxLines, overflow = TextOverflow.Ellipsis)

/** Large title at the top of each tab. */
@Composable
fun ScreenHeader(title: String, trailing: @Composable RowScope.() -> Unit = {}) {
    Row(Modifier.fillMaxWidth().padding(top = 6.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(title, Modifier.weight(1f).semantics { heading() }, style = Ty.largeTitle, color = Fave.colors.ink, maxLines = 1)
        trailing()
    }
}

@Composable
fun SearchField(text: String, onChange: (String) -> Unit, prompt: String = t("Search"), tag: String = "search.field") {
    val c = Fave.colors
    var focused by remember { mutableStateOf(false) }
    val focus = LocalFocusManager.current
    Row(
        Modifier.fillMaxWidth().heightIn(min = 44.dp).background(c.surface, Radius)
            .border(if (focused) 1.5.dp else 1.dp, if (focused) c.primary else c.line, Radius).padding(horizontal = 12.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(Icons.Outlined.Search, null, tint = if (focused) c.primary else c.muted)
        Box(Modifier.weight(1f)) {
            if (text.isEmpty()) Txt(prompt, Ty.body, c.muted)
            BasicTextField(text, onChange, Modifier.fillMaxWidth().testTag(tag).onFocusChangedCompat { focused = it }, singleLine = true,
                textStyle = Ty.body.copy(color = c.ink), cursorBrush = SolidColor(c.primary),
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search), keyboardActions = KeyboardActions(onSearch = { focus.clearFocus() }))
        }
        if (text.isNotEmpty()) IconButton({ onChange("") }, Modifier.size(32.dp)) { Icon(Icons.Filled.Cancel, t("Clear search"), tint = c.muted) }
    }
}

fun Modifier.onFocusChangedCompat(f: (Boolean) -> Unit): Modifier =
    this.then(Modifier.onFocusChanged { f(it.isFocused) })

/** Surface card with a hairline border. */
@Composable
fun Card(modifier: Modifier = Modifier, padding: Dp = 16.dp, content: @Composable ColumnScope.() -> Unit) {
    val c = Fave.colors
    Column(modifier.fillMaxWidth().background(c.surface, RadiusL).border(FaveShape.hairline, c.line, RadiusL).padding(padding),
        verticalArrangement = Arrangement.spacedBy(10.dp), content = content)
}

@Composable
fun TrustFootnote(modifier: Modifier = Modifier) {
    Row(modifier, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        Icon(Icons.Outlined.Shield, null, Modifier.size(15.dp), tint = Fave.colors.muted)
        Txt(t("End-to-end encrypted · No server"), Ty.foot.copy(fontWeight = FontWeight.Medium), Fave.colors.muted)
    }
}

/** Information strip: neutral surface, coloured icon. */
@Composable
fun NoteBanner(icon: ImageVector, text: String, tint: Color, modifier: Modifier = Modifier, trailing: @Composable RowScope.() -> Unit = {}) {
    val c = Fave.colors
    Row(modifier.fillMaxWidth().background(c.surface, Radius).border(FaveShape.hairline, c.line, Radius).padding(horizontal = 12.dp, vertical = 10.dp)
        .semantics(mergeDescendants = true) {},
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Box(Modifier.size(28.dp).background(tint.copy(alpha = 0.12f), RoundedCornerShape(7.dp)), Alignment.Center) { Icon(icon, null, Modifier.size(17.dp), tint = tint) }
        Text(bolded(text), Modifier.weight(1f), style = Ty.sub, color = c.ink)
        trailing()
    }
}

/** Selectable capsule (collection filters, "Save to"). */
@Composable
fun Chip(title: String, selected: Boolean, color: Color? = null, count: Int? = null, team: Boolean = false, modifier: Modifier = Modifier, onLongClick: (() -> Unit)? = null, onClick: () -> Unit) {
    val c = Fave.colors
    val shape = RoundedCornerShape(9.dp)
    Row(
        modifier.heightIn(min = 44.dp).padding(vertical = 5.dp).clip(shape)
            .background(if (selected) c.primarySoft else c.surface, shape)
            .border(FaveShape.hairline, if (selected) c.primary.copy(alpha = 0.45f) else c.line, shape)
            .combinedClickable(onLongClick = onLongClick, onClick = onClick)
            .semantics { this.selected = selected; role = Role.Button }
            .padding(horizontal = 12.dp).heightIn(min = 34.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (color != null) Box(Modifier.size(8.dp).background(color, CircleShape))
        Txt(title, Ty.sub.copy(fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium), if (selected) c.primary else c.ink, maxLines = 1)
        if (team) Icon(Icons.Filled.People, t("Shared with your team"), Modifier.size(13.dp), tint = if (selected) c.primary.copy(alpha = 0.8f) else c.muted)
        if (count != null) Txt(count.toString(), Ty.footSemi, if (selected) c.primary.copy(alpha = 0.8f) else c.muted)
    }
}

enum class BigKind { PRIMARY, GHOST, DANGER }

/** Full-width button for primary actions. */
@Composable
fun BigButton(text: String, onClick: () -> Unit, modifier: Modifier = Modifier, kind: BigKind = BigKind.PRIMARY, enabled: Boolean = true, icon: ImageVector? = null, busy: Boolean = false, tag: String? = null) {
    val c = Fave.colors
    val shape = RoundedCornerShape(12.dp)
    val bg = when (kind) { BigKind.PRIMARY -> c.primary; BigKind.GHOST -> c.surface; BigKind.DANGER -> c.danger }
    val fg = when (kind) { BigKind.PRIMARY -> c.onPrimary; BigKind.GHOST -> c.ink; BigKind.DANGER -> Color.White }
    val src = remember { MutableInteractionSource() }
    val pressed by src.collectIsPressedAsState()
    Row(
        modifier.fillMaxWidth().heightIn(min = 50.dp).clip(shape).background(bg, shape)
            .then(if (kind == BigKind.GHOST) Modifier.border(FaveShape.hairline, c.line, shape) else Modifier)
            .background(if (pressed) Color.Black.copy(alpha = 0.08f) else Color.Transparent)
            .clickable(src, LocalIndication.current, enabled = enabled, role = Role.Button, onClick = onClick)
            .alpha(if (enabled) 1f else 0.5f).padding(horizontal = 16.dp)
            .then(if (tag != null) Modifier.testTag(tag) else Modifier),
        horizontalArrangement = Arrangement.Center, verticalAlignment = Alignment.CenterVertically,
    ) {
        if (busy) { CircularProgressIndicator(Modifier.size(18.dp), color = fg, strokeWidth = 2.dp); Spacer(Modifier.width(8.dp)) }
        else if (icon != null) { Icon(icon, null, Modifier.size(20.dp), tint = fg); Spacer(Modifier.width(8.dp)) }
        Text(text, style = Ty.body.copy(fontWeight = FontWeight.SemiBold), color = fg)
    }
}

/** Compact button ("Sync now", "Keep this one"). */
@Composable
fun PillButton(text: String, onClick: () -> Unit, modifier: Modifier = Modifier, prominent: Boolean = false, enabled: Boolean = true, icon: ImageVector? = null, danger: Boolean = false, tag: String? = null) {
    val c = Fave.colors
    val fg = if (prominent) c.onPrimary else if (danger) c.danger else c.ink
    Row(
        modifier.heightIn(min = 44.dp).clip(Radius).background(if (prominent) c.primary else c.surface, Radius)
            .then(if (!prominent) Modifier.border(FaveShape.hairline, c.line, Radius) else Modifier)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick).alpha(if (enabled) 1f else 0.5f).padding(horizontal = 14.dp)
            .then(if (tag != null) Modifier.testTag(tag) else Modifier),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (icon != null) Icon(icon, null, Modifier.size(17.dp), tint = fg)
        Text(text, style = Ty.subSemi, color = fg)
    }
}

/** A plain text button (links such as "This is my first device"). */
@Composable
fun LinkButton(text: String, onClick: () -> Unit, modifier: Modifier = Modifier, color: Color = Fave.colors.primary, tag: String? = null, enabled: Boolean = true) {
    Box(modifier.fillMaxWidth().heightIn(min = 44.dp).clip(Radius).clickable(enabled = enabled, role = Role.Button, onClick = onClick)
        .then(if (tag != null) Modifier.testTag(tag) else Modifier), Alignment.Center) {
        Text(text, style = Ty.subSemi, color = color)
    }
}


/** Upright indigo tile with the pocket glyph (the brand mark). */
@Composable
fun LogoMark(size: Dp = 64.dp) {
    val c = Fave.colors
    Canvas(Modifier.size(size)) {
        val w = this.size.width
        drawRoundRect(Brush.verticalGradient(listOf(c.primary, c.primary.copy(alpha = 0.86f))), cornerRadius = androidx.compose.ui.geometry.CornerRadius(w * 0.26f))
        val pad = w * 0.1f
        val r = w - 2 * pad
        fun p(x: Float, y: Float) = Offset(pad + r * x, pad + r * y)
        val path = Path().apply {
            moveTo(p(0.2f, 0.2f).x, p(0.2f, 0.2f).y); lineTo(p(0.8f, 0.2f).x, p(0.8f, 0.2f).y); lineTo(p(0.8f, 0.5f).x, p(0.8f, 0.5f).y)
            arcTo(androidx.compose.ui.geometry.Rect(p(0.2f, 0.2f), p(0.8f, 0.8f)), 0f, 180f, false)
            close()
            moveTo(p(0.38f, 0.42f).x, p(0.38f, 0.42f).y); lineTo(p(0.5f, 0.54f).x, p(0.5f, 0.54f).y); lineTo(p(0.62f, 0.42f).x, p(0.62f, 0.42f).y)
        }
        drawPath(path, c.onPrimary, style = Stroke(width = w * 0.06f, cap = StrokeCap.Round, join = StrokeJoin.Round))
    }
}

/** Pulsing circle used while looking for devices. */
@Composable
fun Radar(icon: ImageVector = Icons.Filled.Wifi, tint: Color = Fave.colors.primary, animating: Boolean = true, size: Dp = 64.dp) {
    val inf = rememberInfiniteTransition(label = "radar")
    val pulse by inf.animateFloat(0f, 1f, infiniteRepeatable(tween(1800, easing = LinearOutSlowInEasing)), label = "p")
    val p = if (animating) pulse else 0f
    Box(Modifier.size(size), Alignment.Center) {
        Box(Modifier.matchParentSize().scale(1f + 0.5f * p).border(1.dp, tint.copy(alpha = 0.35f * (1 - p)), CircleShape))
        Box(Modifier.matchParentSize().background(tint.copy(alpha = 0.10f), CircleShape).border(1.dp, tint.copy(alpha = 0.22f), CircleShape))
        Icon(icon, null, Modifier.size(size * 0.42f), tint = tint)
    }
}

/** Thin rounded progress bar. */
@Composable
fun ProgressBar(value: Float, tint: Color = Fave.colors.primary) {
    val v by animateFloatAsState(value.coerceIn(0f, 1f), label = "pb")
    Box(Modifier.fillMaxWidth().height(6.dp).background(Fave.colors.line, CircleShape).semantics { progressBarRangeInfo = ProgressBarRangeInfo(v, 0f..1f) }) {
        Box(Modifier.fillMaxHeight().fillMaxWidth(maxOf(0.02f, v)).background(tint, CircleShape))
    }
}

fun DeviceKind.icon(): ImageVector = when (this) {
    DeviceKind.MAC -> Icons.Outlined.LaptopMac
    DeviceKind.IPHONE -> Icons.Outlined.PhoneIphone
    DeviceKind.IPAD -> Icons.Outlined.TabletMac
    DeviceKind.WINDOWS -> Icons.Outlined.Computer
    DeviceKind.ANDROID -> Icons.Outlined.PhoneAndroid
    DeviceKind.OTHER -> Icons.Outlined.DesktopWindows
}

@Composable
fun DeviceTile(kind: DeviceKind, tint: Color = Fave.colors.primary) {
    val c = Fave.colors
    Box(Modifier.size(44.dp).background(c.surface2, RoundedCornerShape(10.dp)).border(FaveShape.hairline, c.line, RoundedCornerShape(10.dp)), Alignment.Center) {
        Icon(kind.icon(), null, Modifier.size(24.dp), tint = tint)
    }
}

fun FavoriteKind.icon(): ImageVector = when (this) {
    FavoriteKind.TEXT -> Icons.Outlined.Notes
    FavoriteKind.LINK -> Icons.Outlined.Link
    FavoriteKind.IMAGE -> Icons.Outlined.Image
    FavoriteKind.VIDEO -> Icons.Outlined.Movie
    FavoriteKind.FILE -> Icons.Outlined.Description
    FavoriteKind.CODE -> Icons.Outlined.Code
}

@Composable
fun FaveKindTile(kind: FavoriteKind, size: Dp = 40.dp) =
    KindTile(kind, size) { Icon(kind.icon(), null, Modifier.size(size * 0.5f), tint = Fave.colors.tint(kind)) }

/** Star toggle. */
@Composable
fun StarButton(on: Boolean, disabled: Boolean = false, tag: String = "history.star", onClick: () -> Unit) {
    val s by animateFloatAsState(if (on) 1f else 0.9f, spring(dampingRatio = 0.4f), label = "star")
    IconButton(onClick, Modifier.size(44.dp).alpha(if (disabled) 0.4f else 1f).testTag(tag)) {
        Icon(if (on) Icons.Filled.Star else Icons.Outlined.StarBorder, if (on) t("In Favorites") else t("Save to Favorites"),
            Modifier.scale(s), tint = if (on) Fave.colors.sun else Fave.colors.muted)
    }
}

/** A JPEG/PNG file decoded small, off the main thread. */
@Composable
fun rememberImage(path: String?, maxPx: Int): ImageBitmap? {
    var img by remember(path) { mutableStateOf<ImageBitmap?>(null) }
    LaunchedEffect(path, maxPx) {
        img = if (path == null) null else withContext(Dispatchers.IO) { decodeSmall(path, maxPx) }
    }
    return img
}

fun decodeSmall(path: String, maxPx: Int): ImageBitmap? = runCatching {
    if (!File(path).isFile) return null
    val o = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeFile(path, o)
    var s = 1
    while (o.outWidth / (s * 2) >= maxPx && o.outHeight / (s * 2) >= maxPx) s *= 2
    BitmapFactory.decodeFile(path, BitmapFactory.Options().apply { inSampleSize = s })?.asImageBitmap()
}.getOrNull()

/** Thumbnail when available, otherwise the type tile. */
@Composable
fun ItemThumb(kind: FavoriteKind, path: String?, size: Dp = 44.dp) {
    val img = rememberImage(path, 160)
    if (img != null) Image(img, CoreKindWord(kind), Modifier.size(size).clip(RoundedCornerShape(size * 0.24f)), contentScale = ContentScale.Crop)
    else FaveKindTile(kind, size)
}

@Suppress("FunctionName")
fun CoreKindWord(k: FavoriteKind) = com.localpocket.core.CoreText.kindWord(k)

@Composable
fun StrengthMeter(password: String) {
    val s = PasswordStrength.evaluate(password)
    val c = Fave.colors
    val tint = when (s) { PasswordStrength.TOO_SHORT -> c.danger; PasswordStrength.WEAK -> c.tang; PasswordStrength.FAIR -> c.sky; PasswordStrength.STRONG -> c.mint }
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        ProgressBar(if (password.isEmpty()) 0f else s.fraction, tint)
        Txt(t(s.labelKey), Ty.footSemi, if (password.isEmpty()) c.muted else tint)
    }
}

/** A styled single-line field (surface2 fill, hairline). */
@Composable
fun Field(
    value: String, onChange: (String) -> Unit, placeholder: String, modifier: Modifier = Modifier, tag: String? = null,
    mono: Boolean = false, keyboard: KeyboardType = KeyboardType.Text, singleLine: Boolean = true, minLines: Int = 1,
    imeAction: ImeAction = ImeAction.Done, onDone: () -> Unit = {}, secret: Boolean = false, capitalizeChars: Boolean = false,
    autoCorrect: Boolean = true, trailing: @Composable RowScope.() -> Unit = {},
) {
    val c = Fave.colors
    Row(modifier.fillMaxWidth().heightIn(min = 44.dp).background(c.surface2, Radius).border(FaveShape.hairline, c.line, Radius).padding(start = 12.dp),
        verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.weight(1f).padding(vertical = 12.dp).padding(end = 12.dp)) {
            if (value.isEmpty()) Txt(placeholder, if (mono) Ty.mono else Ty.body, c.muted)
            BasicTextField(value, onChange, Modifier.fillMaxWidth().then(if (tag != null) Modifier.testTag(tag) else Modifier).semantics { contentDescription = placeholder },
                singleLine = singleLine, minLines = minLines, textStyle = (if (mono) Ty.mono else Ty.body).copy(color = c.ink), cursorBrush = SolidColor(c.primary),
                visualTransformation = if (secret) PasswordVisualTransformation() else VisualTransformation.None,
                keyboardOptions = KeyboardOptions(keyboardType = keyboard, imeAction = imeAction, autoCorrectEnabled = autoCorrect,
                    capitalization = if (capitalizeChars) androidx.compose.ui.text.input.KeyboardCapitalization.Characters else androidx.compose.ui.text.input.KeyboardCapitalization.Sentences),
                keyboardActions = KeyboardActions(onDone = { onDone() }, onGo = { onDone() }, onNext = { onDone() }))
        }
        trailing()
    }
}

/** Password field with show/hide (autocorrect off). */
@Composable
fun PasswordField(text: String, onChange: (String) -> Unit, label: String = t("Group password"), onSubmit: () -> Unit = {}) {
    var visible by remember { mutableStateOf(true) }
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Txt(label, Ty.subSemi)
        Field(text, onChange, "", tag = "password.field", mono = true, keyboard = KeyboardType.Password, imeAction = ImeAction.Go, onDone = onSubmit,
            secret = !visible, autoCorrect = false) {
            IconButton({ visible = !visible }) {
                Icon(if (visible) Icons.Outlined.VisibilityOff else Icons.Outlined.Visibility, if (visible) t("Hide password") else t("Show password"), tint = Fave.colors.muted)
            }
        }
    }
}

/** Label + value row in the info card. */
@Composable
fun InfoRow(label: String, value: @Composable () -> Unit) {
    Row(Modifier.fillMaxWidth().heightIn(min = 30.dp), verticalAlignment = Alignment.CenterVertically) {
        Txt(label, Ty.sub, Fave.colors.muted, Modifier.width(96.dp))
        Box(Modifier.weight(1f)) { value() }
    }
}

@Composable
fun Hairline() = HorizontalDivider(color = Fave.colors.line, thickness = 1.dp)

/** Error line with an icon. */
@Composable
fun ErrorLine(text: String, tag: String? = null) {
    Row(Modifier.then(if (tag != null) Modifier.testTag(tag) else Modifier), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        Icon(Icons.Filled.Error, null, Modifier.size(17.dp), tint = Fave.colors.danger)
        Txt(text, Ty.subSemi, Fave.colors.danger)
    }
}

/** The two digits both screens show. */
@Composable
fun NumberBadge(text: String) {
    Box(Modifier.background(Fave.colors.primarySoft, RadiusL).padding(horizontal = 26.dp, vertical = 6.dp).testTag("invite.number")
        .semantics { contentDescription = "Number $text" }) {
        Text(text, style = TextStyle(fontSize = 52.sp, fontWeight = FontWeight.Bold, letterSpacing = 6.sp), color = Fave.colors.primary)
    }
}

/** Material bottom sheet in FaveShare colours. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun FaveSheet(onDismiss: () -> Unit, full: Boolean = false, dismissable: Boolean = true, content: @Composable ColumnScope.() -> Unit) {
    val state = rememberModalBottomSheetState(skipPartiallyExpanded = full, confirmValueChange = { dismissable || it != SheetValue.Hidden })
    ModalBottomSheet(onDismiss, sheetState = state, containerColor = Fave.colors.surface, shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        contentWindowInsets = { WindowInsets.navigationBars }) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 22.dp).padding(bottom = 22.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp), content = content)
    }
}

/** Confirmation dialog ("Remove X?" with a destructive button). */
@Composable
fun ConfirmDialog(title: String, message: String, confirm: String, onConfirm: () -> Unit, onDismiss: () -> Unit, destructive: Boolean = true) {
    AlertDialog(onDismiss, containerColor = Fave.colors.surface,
        title = { Txt(title, Ty.headline) }, text = { Txt(message, Ty.sub, Fave.colors.muted) },
        confirmButton = { TextButton({ onDismiss(); onConfirm() }, Modifier.testTag("confirm.ok")) { Text(confirm, color = if (destructive) Fave.colors.danger else Fave.colors.primary, style = Ty.subSemi) } },
        dismissButton = { TextButton(onDismiss) { Text(t("Cancel"), color = Fave.colors.primary, style = Ty.sub) } })
}

/** Text prompt dialog ("New collection", "Name this phone"). */
@Composable
fun PromptDialog(title: String, message: String, initial: String, confirm: String, onConfirm: (String) -> Unit, onDismiss: () -> Unit, tag: String) {
    var v by remember { mutableStateOf(initial) }
    AlertDialog(onDismiss, containerColor = Fave.colors.surface, title = { Txt(title, Ty.headline) },
        text = { Column(verticalArrangement = Arrangement.spacedBy(12.dp)) { Txt(message, Ty.sub, Fave.colors.muted); Field(v, { v = it }, t("Name"), tag = tag) } },
        confirmButton = { TextButton({ onDismiss(); onConfirm(v) }, Modifier.testTag("$tag.ok")) { Text(confirm, color = Fave.colors.primary, style = Ty.subSemi) } },
        dismissButton = { TextButton(onDismiss) { Text(t("Cancel"), color = Fave.colors.primary, style = Ty.sub) } })
}

/** Bottom sheet that confirms a delete that affects every group device. */
@Composable
fun DeleteConfirmSheet(title: String, onDelete: () -> Unit, onDismiss: () -> Unit) {
    FaveSheet(onDismiss) {
        Txt(com.localpocket.android.l10n.tf("Delete “%@”?", title), Ty.title3, maxLines = 2)
        Txt(t("It leaves your iPhone and your Mac. You can restore it for 30 days."), Ty.sub, Fave.colors.muted)
        BigButton(t("Delete on both"), { onDismiss(); onDelete() }, kind = BigKind.DANGER, tag = "delete.confirm")
        BigButton(t("Cancel"), onDismiss, kind = BigKind.GHOST)
    }
}

@Suppress("unused") val unusedColors: FaveColors? = null
