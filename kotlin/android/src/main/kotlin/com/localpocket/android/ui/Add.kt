package com.localpocket.android.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.ContentPaste
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import com.localpocket.android.l10n.t
import com.localpocket.android.model.AppModel
import com.localpocket.android.model.TextClassifier
import com.localpocket.android.model.ToastTone
import com.localpocket.core.CoreError
import com.localpocket.core.FavoriteKind
import com.localpocket.shared.theme.Fave
import kotlinx.coroutines.launch

enum class ComposeKind { NOTE, LINK }

/** "Add to Favorites": Paste, photo picker (original quality), files, note, link. */
@Composable
fun AddSheet(model: AppModel, defaultCollection: String?, onDismiss: () -> Unit) {
    val platform = LocalPlatform.current
    val scope = rememberCoroutineScope()
    var compose by remember { mutableStateOf<ComposeKind?>(null) }
    FaveSheet(onDismiss, full = compose != null) {
        val k = compose
        if (k != null) { ComposerView(model, k, defaultCollection, { compose = null }) { onDismiss() }; return@FaveSheet }
        Txt(t("Add to Favorites"), Ty.title3)
        OptionRow(FavoriteKind.TEXT, t("Paste from clipboard"), null, "add.paste") {
            val content = platform.readClipboard()
            if (content == null) model.show(t("The clipboard is empty."), ToastTone.WARN)
            else { onDismiss(); scope.launch { model.saveFavorite(content, defaultCollection) } }
        }
        OptionRow(FavoriteKind.IMAGE, t("Photo or video"), t("from Photos"), "add.photos") {
            platform.pickPhotos { paths -> if (paths.isNotEmpty()) { onDismiss(); scope.launch { model.importFiles(paths, defaultCollection, photos = true) } } }
        }
        OptionRow(FavoriteKind.FILE, t("File"), t("from Files"), "add.file") {
            platform.pickFiles { paths -> if (paths.isNotEmpty()) { onDismiss(); scope.launch { model.importFiles(paths, defaultCollection, photos = false) } } }
        }
        OptionRow(FavoriteKind.CODE, t("Write a note"), null, "add.note") { compose = ComposeKind.NOTE }
        OptionRow(FavoriteKind.LINK, t("Add a link"), null, "add.link") { compose = ComposeKind.LINK }
        Txt(t("In WeChat, Photos or Files you can also tap Share, then FaveShare."), Ty.foot, Fave.colors.muted)
    }
}

@Composable
private fun OptionRow(kind: FavoriteKind, title: String, subtitle: String?, tag: String, onClick: () -> Unit) {
    val c = Fave.colors
    Row(Modifier.fillMaxWidth().heightIn(min = 58.dp).background(c.surface2, Radius).border(1.dp, c.line, Radius).clickable(onClick = onClick).testTag(tag).padding(horizontal = 12.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        FaveKindTile(kind, 40.dp)
        Txt(title, Ty.bodyMedium, modifier = Modifier.weight(1f))
        if (subtitle != null) Txt(subtitle, Ty.sub, c.muted)
        if (tag == "add.paste") Icon(Icons.Filled.ContentPaste, null, tint = c.primary)
    }
}

/** "New note" / "New link" composer with collection chips. */
@Composable
fun ComposerView(model: AppModel, kind: ComposeKind, initialCollection: String?, onBack: () -> Unit, onDone: () -> Unit) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    var title by remember { mutableStateOf("") }
    var text by remember { mutableStateOf("") }
    var collectionId by remember { mutableStateOf(initialCollection) }
    var error by remember { mutableStateOf<String?>(null) }
    var saving by remember { mutableStateOf(false) }
    fun save() {
        val body = text.trim()
        if (body.isEmpty()) { error = if (kind == ComposeKind.LINK) t("Add a link first.") else t("Write something first."); return }
        var stored = body
        if (kind == ComposeKind.LINK) { stored = TextClassifier.link(body) ?: run { error = t("That doesn't look like a web link."); return } }
        if (!model.requirePaid()) return
        saving = true
        scope.launch {
            try {
                val k = if (kind == ComposeKind.LINK) FavoriteKind.LINK else if (TextClassifier.looksLikeCode(stored)) FavoriteKind.CODE else FavoriteKind.TEXT
                model.core.createText(title.ifEmpty { null }, stored, k, collectionId)
                onDone()
                model.show(model.savedMessage())
            } catch (e: CoreError) { saving = false; error = e.message ?: t("Couldn't save. Try again.") }
        }
    }
    Row(verticalAlignment = Alignment.CenterVertically) {
        IconButton(onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, t("Back"), tint = c.ink) }
        Txt(if (kind == ComposeKind.LINK) t("New link") else t("New note"), Ty.headline, modifier = Modifier.weight(1f))
        TextButton(::save, Modifier.testTag("compose.save"), enabled = !saving) { Text(t("Save"), color = c.primary, style = Ty.subSemi) }
    }
    Txt(t("Title"), Ty.subSemi)
    Field(title, { title = it }, t("Optional"), tag = "compose.title", imeAction = ImeAction.Next)
    Txt(if (kind == ComposeKind.LINK) t("Link") else t("Text"), Ty.subSemi)
    if (kind == ComposeKind.LINK) Field(text, { text = it }, "https://", tag = "compose.body", keyboard = KeyboardType.Uri, autoCorrect = false, onDone = ::save)
    else Field(text, { text = it }, t("Write the text you reuse"), tag = "compose.body", singleLine = false, minLines = 6, imeAction = ImeAction.Default)
    error?.let { ErrorLine(it, "compose.error") }
    Txt(t("Save to"), Ty.subSemi)
    Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Chip(t("Unsorted"), collectionId == null) { collectionId = null }
        model.collections.forEach { col -> Chip(col.name, collectionId == col.id, c.collectionColor(col.colorIndex), modifier = Modifier.testTag("compose.chip.${col.name}")) { collectionId = col.id } }
    }
}
