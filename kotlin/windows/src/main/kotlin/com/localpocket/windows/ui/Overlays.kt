package com.localpocket.windows.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.focusable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.scale
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.pointer.PointerButton
import androidx.compose.ui.input.pointer.PointerEventType
import androidx.compose.ui.input.pointer.onPointerEvent
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.DpOffset
import androidx.compose.ui.unit.dp
import com.localpocket.shared.theme.Fave
import com.localpocket.shared.theme.FaveShape
import com.localpocket.windows.t

/** Material3 pieces (menus, switches) themed with FaveShare tokens. */
@Composable
fun FaveMaterial(content: @Composable () -> Unit) {
    val c = Fave.colors
    val scheme = if (c.isDark) darkColorScheme(primary = c.primary, onPrimary = c.onPrimary, surface = c.surface, onSurface = c.ink, background = c.bg, surfaceContainer = c.surface, outline = c.line)
    else lightColorScheme(primary = c.primary, onPrimary = c.onPrimary, surface = c.surface, onSurface = c.ink, background = c.bg, surfaceContainer = c.surface, outline = c.line)
    MaterialTheme(colorScheme = scheme, content = content)
}

/** How many sheets and confirmations are open in this window. What lies below takes the keys back when it is 0 again. */
val LocalOpenSheets = compositionLocalOf { mutableIntStateOf(0) }

/**
 * A modal sheet inside the window (the Mac's `.sheet`): dims the window, centres a card, Esc
 * cancels. Kept in-window (not a separate OS window) so it reads like the Mac sheet and can be
 * tested and captured with the window.
 */
@Composable
fun Sheet(onDismiss: () -> Unit, width: Int = 420, tag: String = "sheet", dismissible: Boolean = true, content: @Composable ColumnScope.() -> Unit) {
    val open = LocalOpenSheets.current
    DisposableEffect(open) { open.intValue++; onDispose { open.intValue-- } }
    LaunchedEffect(tag) { com.localpocket.core.ActivityLog.screen("Sheet $tag") }
    val c = Fave.colors
    val focus = remember { FocusRequester() }
    Box(
        Modifier.fillMaxSize().background(Color.Black.copy(alpha = 0.28f))
            .pointerInput(Unit) { detectTapGestures { } }
            .onPreviewKeyEvent { e -> if (dismissible && e.type == KeyEventType.KeyDown && e.key == Key.Escape) { onDismiss(); true } else false },
        contentAlignment = Alignment.Center,
    ) {
        Column(
            Modifier.width(width.dp).heightIn(max = 720.dp).background(c.surface, RoundedCornerShape(FaveShape.radiusL))
                .border(FaveShape.hairline, c.line, RoundedCornerShape(FaveShape.radiusL)).padding(20.dp)
                .focusRequester(focus).focusable().testTag(tag),
            verticalArrangement = Arrangement.spacedBy(14.dp),
            content = content,
        )
    }
    LaunchedEffect(Unit) { runCatching { focus.requestFocus() } }
}

data class DialogButton(val label: String, val destructive: Boolean = false, val tag: String? = null, val action: () -> Unit)

/** A confirmation dialog (the Mac's confirmationDialog / alert): title, message, buttons, Cancel. */
@Composable
fun ConfirmDialog(title: String, message: String?, buttons: List<DialogButton>, onCancel: () -> Unit, tag: String = "confirm") {
    Sheet(onCancel, width = 400, tag = tag) {
        Txt(title, 16f, FontWeight.SemiBold)
        if (message != null) Txt(message, 13f, color = Fave.colors.muted)
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End)) {
            Pill(t("Cancel"), tag = "$tag.cancel", onClick = onCancel)
            for (b in buttons) Pill(b.label, if (b.destructive) PillKind.DANGER else PillKind.PRIMARY, tag = b.tag, onClick = b.action)
        }
    }
}

sealed interface MenuEntry {
    data class Item(val label: String, val destructive: Boolean = false, val enabled: Boolean = true, val action: () -> Unit) : MenuEntry
    data class Sub(val label: String, val items: List<MenuEntry>) : MenuEntry
    data object Separator : MenuEntry
}

@Composable
fun MenuItems(items: List<MenuEntry>, close: () -> Unit) {
    val c = Fave.colors
    for (e in items) when (e) {
        is MenuEntry.Item -> DropdownMenuItem(
            text = { Txt(e.label, 13f, color = if (e.destructive) c.danger else c.ink) },
            onClick = { close(); e.action() }, enabled = e.enabled,
            modifier = Modifier.heightIn(min = 30.dp).testTag("menu.${e.label}"),
            contentPadding = PaddingValues(horizontal = 12.dp),
        )
        is MenuEntry.Sub -> {
            var open by remember { mutableStateOf(false) }
            Box {
                DropdownMenuItem(
                    text = { Txt(e.label, 13f) }, onClick = { open = true },
                    trailingIcon = { Ic(Icons.AutoMirrored.Outlined.KeyboardArrowRight, c.muted, 14.dp) },
                    modifier = Modifier.heightIn(min = 30.dp).testTag("menu.${e.label}"),
                    contentPadding = PaddingValues(horizontal = 12.dp),
                )
                DropdownMenu(open, { open = false }, offset = DpOffset(180.dp, (-30).dp)) { MenuItems(e.items) { open = false; close() } }
            }
        }
        MenuEntry.Separator -> Divider(Modifier.padding(vertical = 4.dp))
    }
}

/** Right-click (or the Menu key) opens [items] at the pointer: Windows context menus. */
@OptIn(ExperimentalComposeUiApi::class)
@Composable
fun ContextMenu(items: () -> List<MenuEntry>, modifier: Modifier = Modifier, onOpen: () -> Unit = {}, content: @Composable () -> Unit) {
    var open by remember { mutableStateOf(false) }
    var at by remember { mutableStateOf(DpOffset.Zero) }
    val density = LocalDensity.current
    Box(modifier.onPointerEvent(PointerEventType.Press) { ev ->
        if (ev.button == PointerButton.Secondary) {
            val p = ev.changes.first().position
            with(density) { at = DpOffset(p.x.toDp(), p.y.toDp()) }
            onOpen()
            open = true
        }
    }) {
        content()
        if (open) {
            Box(Modifier.offset(at.x, at.y)) {
                FaveMaterial {
                    DropdownMenu(true, { open = false }, modifier = Modifier.testTag("contextMenu")) { MenuItems(items()) { open = false } }
                }
            }
        }
    }
}

/** A button that opens a menu (pickers: collection, retention, language). */
@Composable
fun MenuButton(title: String, items: List<MenuEntry>, tag: String? = null, plain: Boolean = false) {
    var open by remember { mutableStateOf(false) }
    Box {
        if (plain) Box(Modifier.clickable { open = true }.then(if (tag != null) Modifier.testTag(tag) else Modifier)) { Txt(title, 13f, FontWeight.Medium, Fave.colors.primary) }
        else Pill("$title  ▾", PillKind.GHOST, tag = tag) { open = true }
        FaveMaterial { DropdownMenu(open, { open = false }) { MenuItems(items) { open = false } } }
    }
}

/** Switch styled like the Mac's small toggle. */
@Composable
fun Toggle(on: Boolean, enabled: Boolean = true, tag: String? = null, onChange: (Boolean) -> Unit) {
    val c = Fave.colors
    FaveMaterial {
        androidx.compose.material3.Switch(
            on, onChange, enabled = enabled,
            modifier = Modifier.then(if (tag != null) Modifier.testTag(tag) else Modifier).scale(0.72f).height(28.dp),
            colors = androidx.compose.material3.SwitchDefaults.colors(checkedTrackColor = c.primary, checkedThumbColor = c.onPrimary, uncheckedTrackColor = c.line, uncheckedThumbColor = c.surface, uncheckedBorderColor = c.line),
        )
    }
}
