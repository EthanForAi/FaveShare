package com.localpocket.android

import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import androidx.lifecycle.lifecycleScope
import com.localpocket.android.l10n.t
import com.localpocket.android.l10n.tf
import com.localpocket.android.model.TextClassifier
import com.localpocket.android.ui.*
import com.localpocket.core.CoreError
import com.localpocket.core.FavoriteKind
import com.localpocket.core.FaveCore
import com.localpocket.shared.theme.Fave
import com.localpocket.shared.theme.FaveTheme
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** One shared thing: text/link, or a stream (file, photo, video). */
data class SharedItem(val text: String? = null, val uri: Uri? = null, val name: String? = null, val mime: String? = null) {
    val kind: FavoriteKind get() = when {
        text != null -> if (TextClassifier.link(text) != null) FavoriteKind.LINK else FavoriteKind.TEXT
        mime?.startsWith("image/") == true -> FavoriteKind.IMAGE
        mime?.startsWith("video/") == true -> FavoriteKind.VIDEO
        else -> FavoriteKind.FILE
    }

    companion object {
        /** ACTION_SEND / SEND_MULTIPLE → items (streams win over text, like the iOS extension's file-first order). */
        fun from(intent: Intent, nameOf: (Uri) -> String?): List<SharedItem> {
            val streams = ArrayList<Uri>()
            @Suppress("DEPRECATION")
            when (intent.action) {
                Intent.ACTION_SEND -> (if (Build.VERSION.SDK_INT >= 33) intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java) else intent.getParcelableExtra(Intent.EXTRA_STREAM) as? Uri)?.let { streams.add(it) }
                Intent.ACTION_SEND_MULTIPLE -> (if (Build.VERSION.SDK_INT >= 33) intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java) else intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM))?.let { streams.addAll(it) }
            }
            if (streams.isEmpty()) intent.clipData?.let { cd -> for (i in 0 until cd.itemCount) cd.getItemAt(i).uri?.let { streams.add(it) } }
            if (streams.isNotEmpty()) return streams.map { SharedItem(uri = it, name = nameOf(it), mime = intent.type?.takeIf { t -> !t.endsWith("/*") }) }
            return fromText(intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString(), intent.getStringExtra(Intent.EXTRA_SUBJECT))
        }

        /** EXTRA_TEXT + EXTRA_SUBJECT → one item: a link keeps just the URL (see [TextClassifier.shared]). */
        fun fromText(text: String?, subject: String?): List<SharedItem> {
            val r = text?.let { TextClassifier.shared(it, subject) } ?: return emptyList()
            return listOf(SharedItem(text = r.body, name = r.title))
        }
    }
}

/**
 * Saves shared items through the normal commit flow: text with createText, streams copied into
 * the inbox (cache, original name) and imported (streamed, hashed, de-duplicated by the core).
 */
class ShareSaver(private val core: FaveCore, private val copyIn: suspend (SharedItem) -> String?) {
    /** Returns how many items were saved; throws the first CoreError when none could be. */
    suspend fun save(items: List<SharedItem>, collectionId: String?): Int {
        var saved = 0
        var first: CoreError? = null
        for (it in items) {
            try {
                if (it.text != null) {
                    val link = TextClassifier.link(it.text)
                    if (link != null) core.createText(it.name, link, FavoriteKind.LINK, collectionId)
                    else core.createText(it.name, it.text, if (TextClassifier.looksLikeCode(it.text)) FavoriteKind.CODE else FavoriteKind.TEXT, collectionId)
                } else {
                    val path = copyIn(it) ?: throw CoreError.Other(t("FaveShare can't save this kind of item."))
                    try { core.importFile(path, null, collectionId) } finally { java.io.File(path).parentFile?.deleteRecursively() }
                }
                saved++
            } catch (e: CoreError) { if (first == null) first = e }
        }
        if (saved == 0 && first != null) throw first
        return saved
    }
}

/** "Share → FaveShare": a small card over the other app (port of the iOS share extension). */
class ShareActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val app = application as FaveApp
        val h = app.ensureStarted()
        val items = SharedItem.from(intent) { com.localpocket.android.platform.InboxNames.displayName(this, it) }
        setContent {
            FaveTheme {
                Box(Modifier.fillMaxSize().padding(12.dp), Alignment.Center) {
                    if (h == null) Message(app.startError ?: t("Couldn't save. Try again."), false) { finish() }
                    else ShareCard(h, items) { finish() }
                }
            }
        }
    }

    @Composable
    private fun ShareCard(h: AppHolder, items: List<SharedItem>, done: () -> Unit) {
        val c = Fave.colors
        val model = h.model
        var collection by remember { mutableStateOf<String?>(null) }
        var phase by remember { mutableStateOf(if (items.isEmpty()) "failed" else "ready") }
        var message by remember { mutableStateOf(if (items.isEmpty()) t("FaveShare can't save this kind of item.") else "") }
        LaunchedEffect(Unit) { model.reloadCollections() }
        fun save() {
            if (!model.subscription.allowsPaidFeatures) { phase = "failed"; message = t("Saving needs a FaveShare subscription. Open FaveShare to start your free month."); return }
            phase = "saving"
            lifecycleScope.launch {
                try {
                    val n = ShareSaver(model.core) { withContext(Dispatchers.IO) { Inbox.copyIn(this@ShareActivity, it.uri!!, it.mime) } }.save(items, collection)
                    h.thumbnails.backfill()
                    model.show(if (n == 1) t("Saved from the share sheet") else tf("Saved %lld shared items", n))
                    phase = "done"
                    delay(900)
                    done()
                } catch (e: CoreError) { phase = "failed"; message = e.message ?: t("Couldn't save. Try again.") }
            }
        }
        Column(Modifier.fillMaxWidth().background(c.surface, RoundedCornerShape(20.dp)).border(1.dp, c.line, RoundedCornerShape(20.dp)).testTag("share.card")) {
            Row(Modifier.padding(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                TextButton(done) { Text(t("Cancel"), color = c.primary) }
                Txt(t("FaveShare"), Ty.headline, modifier = Modifier.weight(1f).wrapContentWidth())
                TextButton(::save, enabled = phase == "ready") { if (phase == "saving") CircularProgressIndicator(Modifier.size(18.dp)) else Text(t("Save"), color = c.primary, style = Ty.subSemi) }
            }
            HorizontalDivider(color = c.line)
            when (phase) {
                "done" -> Message(t("Saved to FaveShare"), true) {}
                "failed" -> Message(message, false) {}
                else -> Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
                    items.take(3).forEach { item ->
                        Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
                            FaveKindTile(item.kind, 44.dp)
                            Column {
                                Txt(item.name ?: item.text?.take(80) ?: t("Shared item"), Ty.headline, maxLines = 1)
                                Txt(when (item.kind) {
                                    FavoriteKind.IMAGE -> t("Image · original quality"); FavoriteKind.VIDEO -> t("Video"); FavoriteKind.LINK -> t("Link")
                                    FavoriteKind.TEXT, FavoriteKind.CODE -> tf("Text · %lld characters", item.text?.length ?: 0); else -> t("File")
                                }, Ty.foot, c.muted, maxLines = 1)
                            }
                        }
                    }
                    if (items.size > 3) Txt(tf("and %lld more", items.size - 3), Ty.foot, c.muted)
                    Txt(t("Save to"), Ty.subSemi)
                    Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Chip(t("Unsorted"), collection == null) { collection = null }
                        model.collections.forEach { col -> Chip(col.name, collection == col.id, c.collectionColor(col.colorIndex)) { collection = col.id } }
                    }
                    BigButton(if (phase == "saving") t("Saving…") else t("Save to FaveShare"), ::save, enabled = phase == "ready", tag = "share.save")
                    Txt(t("It syncs to your other devices the next time FaveShare is open on Wi-Fi."), Ty.foot, c.muted)
                }
            }
        }
    }

    @Composable
    private fun Message(text: String, ok: Boolean, onClose: () -> Unit) {
        Column(Modifier.fillMaxWidth().padding(24.dp), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Icon(if (ok) Icons.Filled.CheckCircle else Icons.Filled.Warning, null, Modifier.size(48.dp), tint = if (ok) Fave.colors.mint else Fave.colors.coral)
            Txt(text, Ty.body, modifier = Modifier.testTag("share.message"))
            if (!ok) TextButton(onClose) { Text(t("Cancel"), color = Fave.colors.primary) }
        }
    }
}
