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
import com.localpocket.android.l10n.t
import com.localpocket.android.l10n.tf
import com.localpocket.android.model.TextClassifier
import com.localpocket.android.ui.*
import androidx.compose.foundation.clickable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.LinearProgressIndicator
import com.localpocket.android.model.AppModel
import com.localpocket.core.CoreError
import com.localpocket.core.CoreText
import com.localpocket.core.FavoriteKind
import com.localpocket.core.FaveCore
import com.localpocket.core.SendItem
import com.localpocket.core.SendOutcome
import com.localpocket.core.SendRefusal
import com.localpocket.core.SendTarget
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
        /**
         * ACTION_SEND / SEND_MULTIPLE → items (streams win over text, like the iOS extension's file-first order).
         * Each stream's own type comes from [typeOf] (the content resolver): a mixed share of photos, videos
         * and files has a wildcard intent type (any type), which would make every item a plain file.
         */
        fun from(intent: Intent, nameOf: (Uri) -> String?, typeOf: (Uri) -> String? = { null }): List<SharedItem> {
            val streams = ArrayList<Uri>()
            @Suppress("DEPRECATION")
            when (intent.action) {
                Intent.ACTION_SEND -> (if (Build.VERSION.SDK_INT >= 33) intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java) else intent.getParcelableExtra(Intent.EXTRA_STREAM) as? Uri)?.let { streams.add(it) }
                Intent.ACTION_SEND_MULTIPLE -> (if (Build.VERSION.SDK_INT >= 33) intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java) else intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM))?.let { streams.addAll(it) }
            }
            if (streams.isEmpty()) intent.clipData?.let { cd -> for (i in 0 until cd.itemCount) cd.getItemAt(i).uri?.let { streams.add(it) } }
            if (streams.isNotEmpty()) return streams.map { u ->
                val own = runCatching { typeOf(u) }.getOrNull()?.takeIf { t -> t.isNotBlank() && !t.endsWith("/*") }
                SharedItem(uri = u, name = nameOf(u), mime = own ?: intent.type?.takeIf { t -> !t.endsWith("/*") })
            }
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

/** How a "Send to …" from the share card ended: [message] is the §8 wording, [ok] = everything arrived. */
data class SendResult(val ok: Boolean, val message: String)

/**
 * "Send to …" from the share sheet (docs/protocol-send.md §8): text and links travel as text, streams
 * are copied into the inbox (as for Save), sent with progress, and the copies removed afterwards.
 * [prepareNetwork] makes sure the core may use the network (a share can start the process).
 */
class ShareSender(
    private val core: FaveCore,
    private val copyIn: suspend (SharedItem) -> String?,
    private val prepareNetwork: suspend () -> Unit = {},
) {
    suspend fun send(target: SendTarget, items: List<SharedItem>, progress: ((Long, Long) -> Unit)? = null): SendResult {
        val name = target.name
        val copies = ArrayList<String>()
        try {
            val send = items.map { it ->
                if (it.text != null) {
                    val link = TextClassifier.link(it.text)
                    if (link != null) SendItem(FavoriteKind.LINK, text = link)
                    else SendItem(if (TextClassifier.looksLikeCode(it.text)) FavoriteKind.CODE else FavoriteKind.TEXT, text = it.text)
                } else {
                    val path = copyIn(it) ?: return SendResult(false, t("Couldn't read one of the items. Try sharing it again."))
                    copies.add(path)
                    SendItem(it.kind, name = java.io.File(path).name, mime = it.mime, path = path)
                }
            }
            prepareNetwork()
            return when (val o = core.sendItems(target.deviceId, send, progress)) {
                is SendOutcome.Sent -> if (o.failed > 0) SendResult(false, tf("Sent %1\$lld of %2\$lld to %3\$@. Send the others again.", o.stored, o.stored + o.failed, name))
                    else SendResult(true, tf("Sent to %@", name))
                is SendOutcome.Refused -> SendResult(false, refusal(o, name))
            }
        } catch (e: CoreError.SourceMissing) {
            return SendResult(false, t("Couldn't read one of the items. Try sharing it again."))
        } catch (e: Exception) {
            if (e is kotlinx.coroutines.CancellationException) throw e
            return SendResult(false, tf("Couldn't reach %@. Check that it's on, FaveShare is open there, and you're on the same Wi-Fi.", name))
        } finally {
            for (c in copies) java.io.File(c).parentFile?.deleteRecursively()
        }
    }

    companion object {
        fun refusal(o: SendOutcome.Refused, name: String): String = when (o.reason) {
            SendRefusal.HISTORY_OFF -> tf("Turn on History on %@ to send things there.", name)
            SendRefusal.NO_SPACE -> tf("%1\$@ needs %2\$@ more free space.", name, CoreText.bytes(o.neededBytes))
            SendRefusal.NOT_YOUR_DEVICE -> tf("%@ isn't one of your devices any more.", name)
            SendRefusal.BUSY -> tf("%@ is busy. Try again in a moment.", name)
            SendRefusal.NEEDS_UPDATE -> tf("Update FaveShare on %@ to send things there.", name)
        }
    }
}

/** "Share → FaveShare": a small card over the other app (port of the iOS share extension). */
class ShareActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val app = application as FaveApp
        app.startActivityLog()
        val h = app.ensureStarted()
        val items = SharedItem.from(intent, { com.localpocket.android.platform.InboxNames.displayName(this, it) }, { contentResolver.getType(it) })
        com.localpocket.core.ActivityLog.info("send", "share card opened: ${items.size} item(s) ${items.groupingBy { it.kind.name.lowercase() }.eachCount()}")
        setContent {
            FaveTheme {
                Box(Modifier.fillMaxSize().padding(12.dp), Alignment.Center) {
                    if (h == null) ShareMessage(app.startError ?: t("Couldn't save. Try again."), false) { finish() }
                    else {
                        val copy: suspend (SharedItem) -> String? = { withContext(Dispatchers.IO) { Inbox.copyIn(this@ShareActivity, it.uri!!, it.mime) } }
                        ShareCard(h.model, items, ShareSaver(h.model.core, copy),
                            // A share can start the process: the core needs the network rule before it dials.
                            ShareSender(h.model.core, copy) { h.coordinator.prepareForSend() },
                            afterSave = { h.thumbnails.backfill() }) { finish() }
                    }
                }
            }
        }
    }
}

/** The share card: Save to Favorites (collections), and Send to my other devices (protocol-send §8). */
@Composable
fun ShareCard(model: AppModel, items: List<SharedItem>, saver: ShareSaver, sender: ShareSender, afterSave: () -> Unit = {}, done: () -> Unit) {
    val c = Fave.colors
    val scope = rememberCoroutineScope()
    var collection by remember { mutableStateOf<String?>(null) }
    var phase by remember { mutableStateOf(if (items.isEmpty()) "failed" else "ready") }
    var message by remember { mutableStateOf(if (items.isEmpty()) t("FaveShare can't save this kind of item.") else "") }
    var targets by remember { mutableStateOf<List<SendTarget>>(emptyList()) }
    var sendingTo by remember { mutableStateOf<SendTarget?>(null) }
    var progress by remember { mutableStateOf<Float?>(null) }
    val rowMessages = remember { mutableStateMapOf<String, String>() }
    LaunchedEffect(Unit) {
        com.localpocket.core.ActivityLog.screen("Share card")
        model.reloadCollections()
        targets = runCatching { model.core.sendTargets() }.getOrDefault(emptyList())
        com.localpocket.core.ActivityLog.info("send", "${targets.size} send target(s), ${targets.count { it.online }} nearby")
    }
    fun save() {
        com.localpocket.core.ActivityLog.ui("Share card: Save ${items.size} item(s)")
        phase = "saving"
        scope.launch {
            try {
                val n = saver.save(items, collection)
                afterSave()
                model.show(if (n == 1) t("Saved from the share sheet") else tf("Saved %lld shared items", n))
                phase = "done"
                delay(900)
                done()
            } catch (e: CoreError) { phase = "failed"; message = e.message ?: t("Couldn't save. Try again."); com.localpocket.core.ActivityLog.shown(message) }
        }
    }
    fun send(target: SendTarget) {
        com.localpocket.core.ActivityLog.ui("Share card: Send to ${target.deviceId.take(8)} (${target.kind.wireName}, ${if (target.online) "nearby" else "away"}) ${items.size} item(s)")
        rowMessages.remove(target.deviceId)
        sendingTo = target
        progress = null
        phase = "sending"
        scope.launch {
            val r = sender.send(target, items) { d, total -> if (total > 0) progress = (d.toDouble() / total).toFloat() }
            sendingTo = null
            if (r.ok) com.localpocket.core.ActivityLog.info("send", "sent to ${target.deviceId.take(8)}") else com.localpocket.core.ActivityLog.shown(r.message)
            if (r.ok) {
                message = r.message
                phase = "sent"
                delay(900)
                done()
            } else {
                rowMessages[target.deviceId] = r.message
                phase = "ready"
            }
        }
    }
    Column(Modifier.fillMaxWidth().background(c.surface, RoundedCornerShape(20.dp)).border(1.dp, c.line, RoundedCornerShape(20.dp)).testTag("share.card")) {
        Row(Modifier.padding(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically) {
            TextButton({ com.localpocket.core.ActivityLog.ui("Share card: Cancel"); done() }) { Text(t("Cancel"), color = c.primary) }
            Txt(t("FaveShare"), Ty.headline, modifier = Modifier.weight(1f).wrapContentWidth())
            TextButton(::save, enabled = phase == "ready") { if (phase == "saving") CircularProgressIndicator(Modifier.size(18.dp)) else Text(t("Save"), color = c.primary, style = Ty.subSemi) }
        }
        HorizontalDivider(color = c.line)
        when (phase) {
            "done" -> ShareMessage(t("Saved to FaveShare"), true) {}
            "sent" -> ShareMessage(message, true) {}
            "failed" -> ShareMessage(message, false) {}
            else -> Column(Modifier.verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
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
                if (targets.isNotEmpty()) {
                    HorizontalDivider(color = c.line)
                    Txt(t("Send to"), Ty.subSemi, modifier = Modifier.testTag("share.sendTo"))
                    targets.forEach { target ->
                        SendTargetRow(target, sendingTo?.deviceId == target.deviceId, progress, rowMessages[target.deviceId], enabled = phase == "ready") { send(target) }
                    }
                    Txt(t("Sends straight to that device. It lands in History there."), Ty.foot, c.muted)
                }
            }
        }
    }
}

@Composable
private fun SendTargetRow(target: SendTarget, sending: Boolean, progress: Float?, error: String?, enabled: Boolean, onTap: () -> Unit) {
    val c = Fave.colors
    Column(Modifier.fillMaxWidth().clickable(enabled = enabled, onClick = onTap).testTag("share.target.${target.deviceId}").padding(vertical = 4.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
            DeviceTile(target.kind)
            Column(Modifier.weight(1f)) {
                Txt(target.name, Ty.headline, maxLines = 1)
                if (target.online) Txt(t("Nearby"), Ty.foot, c.mint, maxLines = 1, modifier = Modifier.testTag("share.nearby.${target.deviceId}"))
            }
        }
        if (sending) {
            Txt(tf("Sending to %@…", target.name), Ty.foot, c.muted, modifier = Modifier.testTag("share.sending"))
            if (progress != null) Box(Modifier.testTag("share.progress")) { ProgressBar(progress) }
            else LinearProgressIndicator(Modifier.fillMaxWidth().testTag("share.progress.indeterminate"))
        }
        if (error != null) Txt(error, Ty.foot, c.coral, modifier = Modifier.testTag("share.error.${target.deviceId}"))
    }
}

@Composable
private fun ShareMessage(text: String, ok: Boolean, onClose: () -> Unit) {
    Column(Modifier.fillMaxWidth().padding(24.dp), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Icon(if (ok) Icons.Filled.CheckCircle else Icons.Filled.Warning, null, Modifier.size(48.dp), tint = if (ok) Fave.colors.mint else Fave.colors.coral)
        Txt(text, Ty.body, modifier = Modifier.testTag("share.message"))
        if (!ok) TextButton(onClose) { Text(t("Cancel"), color = Fave.colors.primary) }
    }
}
