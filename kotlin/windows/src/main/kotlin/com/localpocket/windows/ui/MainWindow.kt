package com.localpocket.windows.ui

import com.localpocket.core.SaveClipsText

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.focusGroup
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Group
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.outlined.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.input.key.onKeyEvent
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.localpocket.core.CollectionInfo
import com.localpocket.shared.theme.Fave
import com.localpocket.shared.theme.FaveShape
import com.localpocket.windows.AppEnv
import com.localpocket.windows.f
import com.localpocket.windows.model.SidebarItem
import com.localpocket.windows.model.SyncStatusModel
import com.localpocket.windows.t
import kotlinx.coroutines.launch

/** The main window's content: sidebar · screen, the toolbar band, sheets, dialogs and toasts. */
@Composable
fun MainContent(env: AppEnv, dropTargeted: Boolean = false) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    val sheets = remember { mutableIntStateOf(0) }
    CompositionLocalProvider(LocalOpenSheets provides sheets) {
    Box(Modifier.fillMaxSize().background(c.surface).testTag("main").onKeyEvent { com.localpocket.windows.shortcuts(env, it) }) {
        // Covered by an expanded text: Tab, arrows and screen readers stay out of what is below.
        val covered = env.library.expandedDetail != null
        Row(Modifier.fillMaxSize().then(if (covered) Modifier.clearAndSetSemantics { } else Modifier).focusProperties { onEnter = { if (covered) cancelFocusChange() } }.focusGroup()) {
            Sidebar(env, Modifier.width(216.dp).fillMaxHeight())
            VDivider()
            Column(Modifier.weight(1f).fillMaxHeight().background(c.surface)) {
                Toolbar(env)
                Divider()
                Box(Modifier.weight(1f).fillMaxWidth()) {
                    when (env.library.sidebar) {
                        SidebarItem.All, SidebarItem.Unsorted, is SidebarItem.Collection -> FavoritesScreen(env)
                        SidebarItem.History -> HistoryScreen(env)
                        SidebarItem.Trash -> TrashScreen(env)
                        SidebarItem.Devices -> DevicesScreen(env)
                        SidebarItem.Settings -> SettingsScreen(env, embedded = true)
                    }
                }
            }
        }
        env.library.expandedDetail?.let { ExpandedText(env, it) }
        if (dropTargeted) DropHint()
        Dialogs(env)
        ToastOverlay(env.toasts) { scope.launch { env.toasts.performUndo() } }
    }
    }
}

/** Status pill and the quick panel button (the Mac's window toolbar). */
@Composable
private fun Toolbar(env: AppEnv) {
    val c = Fave.colors
    val (text, tone) = env.status.pill
    val tint = when (tone) {
        SyncStatusModel.Tone.GOOD -> c.mint
        SyncStatusModel.Tone.BUSY -> c.primary
        SyncStatusModel.Tone.WARN -> c.tang
        SyncStatusModel.Tone.QUIET -> c.muted
    }
    Row(Modifier.fillMaxWidth().height(44.dp).padding(horizontal = 14.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Tooltip(env.status.menuTitle) { Box(Modifier.testTag("statusPill").semantics { contentDescription = env.status.menuTitle }) { StatusDotPill(text, tint) } }
        Tooltip(t("Search favorites from any app")) {
            Row(
                Modifier.height(30.dp).background(c.surface, RoundedCornerShape(7.dp)).border(FaveShape.hairline, c.line, RoundedCornerShape(7.dp))
                    .clickable { env.showQuickPanel() }.padding(horizontal = 12.dp).testTag("toolbar.quickPanel"),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Txt(t("Quick panel"), 13f, FontWeight.Medium)
                KeyCap(env.settings.hotKey.display)
            }
        }
    }
}

@Composable
private fun DropHint() {
    val c = Fave.colors
    Box(Modifier.fillMaxSize().padding(12.dp).background(c.primary.copy(alpha = 0.06f), RoundedCornerShape(FaveShape.radiusL)).border(2.dp, c.primary, RoundedCornerShape(FaveShape.radiusL)).testTag("dropHint"), contentAlignment = Alignment.Center) {
        Column(Modifier.background(c.surface, RoundedCornerShape(FaveShape.radiusL)).border(FaveShape.hairline, c.line, RoundedCornerShape(FaveShape.radiusL)).padding(24.dp),
            horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Ic(Icons.Outlined.MoveToInbox, c.primary, 28.dp)
            Txt(t("Drop to save to Favorites"), 17f, FontWeight.SemiBold)
            Txt(t("A full copy is kept, even if you delete the original."), 13f, color = c.muted)
        }
    }
}

/** Left column: Favorites + collections (by audience with a group), History, Recently deleted, Devices, Settings. */
@Composable
fun Sidebar(env: AppEnv, modifier: Modifier = Modifier) {
    val c = Fave.colors
    val lib = env.library
    val scope = rememberCoroutineScope()
    val byAudience = env.status.group.hasGroup || lib.collections.any { it.team }
    Column(modifier.background(c.surface2).testTag("sidebar")) {
        Row(Modifier.padding(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 10.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            PocketMark(26.dp)
            Txt("FaveShare", 15f, FontWeight.SemiBold, letterSpacing = -0.2f)
        }
        LazyColumn(Modifier.weight(1f).padding(horizontal = 8.dp)) {
            item { SectionTitle(t("Favorites")) }
            item { SideRow(env, SidebarItem.All, t("All"), lib.allCount, { Ic(Icons.Filled.Star, c.sun, 15.dp) }) }
            if (byAudience) {
                item { SectionTitle(t("Only me"), Icons.Filled.Lock) }
                items(lib.collections.filter { !it.team }.size) { i -> CollectionRow(env, lib.collections.filter { !it.team }[i]) }
                item { SideRow(env, SidebarItem.Unsorted, t("Unsorted"), lib.unsortedCount, { Ic(Icons.Outlined.Inbox, c.muted, 15.dp) }) }
                item { SectionTitle(t("Team"), Icons.Filled.Group) }
                val shared = lib.collections.filter { it.team }
                items(shared.size) { i -> CollectionRow(env, shared[i]) }
                if (shared.isEmpty()) item { Txt(t("Nothing shared yet"), 12f, color = c.muted, maxLines = 1, modifier = Modifier.padding(start = 10.dp, top = 4.dp, bottom = 4.dp)) }
            } else {
                items(lib.collections.size) { i -> CollectionRow(env, lib.collections[i]) }
                item { SideRow(env, SidebarItem.Unsorted, t("Unsorted"), lib.unsortedCount, { Ic(Icons.Outlined.Inbox, c.muted, 15.dp) }) }
            }
            item { SectionTitle(t("Only on this Mac")) }
            item { SideRow(env, SidebarItem.History, t("History"), lib.historyCount, { Ic(Icons.Outlined.Schedule, c.muted, 15.dp) }) }
            item { SideRow(env, SidebarItem.Trash, t("Recently deleted"), lib.trash.size, { Ic(Icons.Outlined.Delete, c.muted, 15.dp) }) }
            item { SectionTitle(t("Sync")) }
            item { SideRow(env, SidebarItem.Devices, t("Devices"), env.status.group.members.size, { Ic(Icons.Outlined.Devices, c.muted, 15.dp) }) }
            item { SideRow(env, SidebarItem.Settings, t("Settings"), null, { Ic(Icons.Outlined.Settings, c.muted, 15.dp) }) }
        }
        Column(Modifier.padding(horizontal = 10.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Tooltip(t("Create a collection (⇧⌘N)")) {
                Row(Modifier.fillMaxWidth().clickable { lib.beginCreateCollection() }.padding(horizontal = 6.dp, vertical = 6.dp).testTag("sidebar.newCollection"),
                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Ic(Icons.Outlined.Add, c.primary, 14.dp)
                    Txt(t("New collection"), 13f, FontWeight.SemiBold, c.primary)
                }
            }
            Divider()
            Box(Modifier.padding(horizontal = 2.dp)) { TrustFootnote() }
        }
    }
}

@Composable
private fun SectionTitle(title: String, icon: androidx.compose.ui.graphics.vector.ImageVector? = null) {
    val c = Fave.colors
    Row(Modifier.padding(start = 10.dp, top = 12.dp, bottom = 4.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
        if (icon != null) Ic(icon, c.muted, 10.dp)
        Txt(title, 11f, FontWeight.SemiBold, c.muted)
    }
}

@Composable
private fun CollectionRow(env: AppEnv, col: CollectionInfo) {
    val c = Fave.colors
    val lib = env.library
    val scope = rememberCoroutineScope()
    ContextMenu({
        buildList {
            add(MenuEntry.Item(t("Rename…")) { lib.beginRename(col) })
            if (env.status.group.hasGroup) add(MenuEntry.Item(if (col.team) t("Make Only me…") else t("Share with team")) { scope.launch { lib.toggleTeam(col) } })
            add(MenuEntry.Item(t("Delete…"), destructive = true) { lib.requestDeleteCollection(col) })
        }
    }) {
        SideRow(env, SidebarItem.Collection(col.id), col.name, lib.count(col), { CollectionDot(c.collectionColor(col.colorIndex), 10.dp) }, team = col.team)
    }
}

@Composable
private fun SideRow(env: AppEnv, item: SidebarItem, title: String, count: Int?, icon: @Composable () -> Unit, team: Boolean = false) {
    val c = Fave.colors
    val selected = env.library.sidebar == item
    val label = if (team) title + ", " + t("Shared with your team") else title
    Row(
        Modifier.fillMaxWidth().height(30.dp).clip8()
            .background(if (selected) c.ink.copy(alpha = if (c.isDark) 0.14f else 0.08f) else Color.Transparent, RoundedCornerShape(7.dp))
            .clickable { env.library.select(item) }
            .padding(horizontal = 10.dp)
            .semantics { this.selected = selected; contentDescription = label }
            .testTag("sidebar.$title"),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(9.dp),
    ) {
        Box(Modifier.width(18.dp), contentAlignment = Alignment.Center) { icon() }
        Txt(title, 13f, if (selected) FontWeight.Medium else FontWeight.Normal, maxLines = 1, modifier = Modifier.weight(1f))
        if (count != null) Txt("$count", 12f, color = c.muted)
    }
}

private fun Modifier.clip8() = this.clip(RoundedCornerShape(7.dp))

/** Every sheet and confirmation the main window shows (the Mac's .sheet / .confirmationDialog). */
@Composable
fun Dialogs(env: AppEnv) {
    val lib = env.library
    val dev = env.devices
    val scope = rememberCoroutineScope()
    if (lib.showNewFavorite) NewFavoriteSheet(env)
    lib.collectionEditor?.let { CollectionEditorSheet(env, it) }
    dev.incomingInvite?.let { InvitePromptSheet(env, it) }
    dev.outgoing?.let { InvitingSheet(env, it) }
    dev.incomingJoin?.let { JoinRequestPromptSheet(env, it) }
    dev.outgoingJoin?.let { AskingToJoinSheet(env, it) }
    lib.pendingDelete?.let {
        ConfirmDialog(lib.pendingDeleteTitle, env.status.deleteExplanation,
            listOf(DialogButton(env.status.deleteButtonTitle, destructive = true, tag = "confirm.delete") { scope.launch { lib.confirmDelete() } }),
            onCancel = { lib.pendingDelete = null })
    }
    env.history.teamConfirm?.let {
        ConfirmDialog(SaveClipsText.teamConfirmTitle, SaveClipsText.teamConfirmMessage,
            listOf(DialogButton(SaveClipsText.teamConfirmButton, destructive = true, tag = "confirm.unfavorite") { scope.launch { env.history.confirmUnfavorite() } }),
            onCancel = { env.history.teamConfirm = null })
    }
    lib.pendingPurge?.let {
        ConfirmDialog(t("Delete permanently?"), t("This removes it from all your devices. It can't be undone."),
            listOf(DialogButton(t("Delete permanently"), destructive = true, tag = "confirm.purge") { scope.launch { lib.confirmPurge() } }),
            onCancel = { lib.pendingPurge = null })
    }
    lib.collectionToDelete?.let { col ->
        val buttons = if (col.count > 0) listOf(
            DialogButton(t("Move them to Unsorted"), tag = "confirm.moveToUnsorted") { scope.launch { lib.deleteCollection(col, false) } },
            DialogButton(t("Delete them too"), destructive = true, tag = "confirm.deleteContents") { scope.launch { lib.deleteCollection(col, true) } },
        ) else listOf(DialogButton(t("Delete collection"), destructive = true, tag = "confirm.deleteCollection") { scope.launch { lib.deleteCollection(col, false) } })
        val msg = if (col.count > 0) f("What should happen to its %lld favorites? Deleted favorites go to Recently deleted on all your devices for 30 days.", col.count)
        else t("It's empty. This removes it on all your devices.")
        ConfirmDialog(f("Delete “%@”?", col.name), msg, buttons, onCancel = { lib.collectionToDelete = null })
    }
    lib.collectionToUnshare?.let { col ->
        ConfirmDialog(f("Stop sharing “%@” with your team?", col.name),
            t("Teammates' devices remove it and its favorites, including ones they added. Copies they already saved elsewhere can't be taken back."),
            listOf(DialogButton(t("Make Only me"), destructive = true, tag = "confirm.unshare") { scope.launch { lib.setTeam(col, false) } }),
            onCancel = { lib.collectionToUnshare = null })
    }
    dev.memberToRemove?.let { m ->
        ConfirmDialog(f("Remove the %@?", m.name),
            f("Sync stops right away. Favorites already on the %@ stay there and cannot be erased from here.", SyncStatusModel.kindName(m.kind)),
            listOf(DialogButton(t("Remove"), destructive = true, tag = "confirm.removeMember") { scope.launch { dev.confirmRemove() } }),
            onCancel = { dev.memberToRemove = null })
    }
    dev.personToRemove?.let { p ->
        ConfirmDialog(f("Remove %@ and all their devices?", p.name ?: t("this person")),
            t("All of their devices stop syncing with the group. What they already have stays on their devices."),
            listOf(DialogButton(t("Remove"), destructive = true, tag = "confirm.removePerson") { scope.launch { dev.confirmRemovePerson() } }),
            onCancel = { dev.personToRemove = null })
    }
    if (dev.confirmLeave) {
        ConfirmDialog(t("Stop syncing this Mac?"), t("This Mac stops syncing with your iPhones and with your team. Favorites already on it stay. To sync again, accept an invitation or ask to join."),
            listOf(DialogButton(t("Stop syncing"), true, "confirm.leave") { dev.confirmLeave = false; scope.launch { dev.leaveGroup() } }), onCancel = { dev.confirmLeave = false })
    }
    if (dev.confirmLeaveShared) {
        ConfirmDialog(t("Leave the shared group?"), t("All your devices leave together and stay linked to each other. The others keep what they already have."),
            listOf(DialogButton(t("Leave shared group"), true, "confirm.leaveShared") { dev.confirmLeaveShared = false; scope.launch { dev.leaveShared() } }), onCancel = { dev.confirmLeaveShared = false })
    }
    if (env.history.confirmClear) {
        ConfirmDialog(t("Clear History?"), t("Pinned items stay. Favorites are not touched."),
            listOf(DialogButton(t("Clear History"), destructive = true, tag = "confirm.clearHistory") { env.history.confirmClear = false; scope.launch { env.history.clear() } }),
            onCancel = { env.history.confirmClear = false })
    }
}

/** New / rename collection. */
@Composable
fun CollectionEditorSheet(env: AppEnv, e: com.localpocket.windows.model.LibraryModel.CollectionEditor) {
    val lib = env.library
    val scope = rememberCoroutineScope()
    val isNew = e.collectionId == null
    val focus = remember { androidx.compose.ui.focus.FocusRequester() }
    Sheet({ lib.collectionEditor = null }, 380, tag = "collectionEditor") {
        Txt(if (isNew) t("New collection") else t("Rename collection"), 17f, FontWeight.SemiBold)
        Column(verticalArrangement = Arrangement.spacedBy(5.dp)) {
            Txt(t("Name"), 13f, FontWeight.SemiBold)
            Field(e.name, { lib.collectionEditor = e.copy(name = it) }, t("Sales kit"), Modifier.fillMaxWidth(), tag = "collectionEditor.name", focus = focus,
                onSubmit = { scope.launch { lib.commitCollectionEditor() } })
        }
        Txt(t("Collections sync to all your devices."), 12f, color = Fave.colors.muted)
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End)) {
            Pill(t("Cancel")) { lib.collectionEditor = null }
            Pill(if (isNew) t("Create") else t("Rename"), PillKind.PRIMARY, enabled = e.name.isNotBlank(), tag = "collectionEditor.save") { scope.launch { lib.commitCollectionEditor() } }
        }
    }
    LaunchedEffect(Unit) { runCatching { focus.requestFocus() } }
}
