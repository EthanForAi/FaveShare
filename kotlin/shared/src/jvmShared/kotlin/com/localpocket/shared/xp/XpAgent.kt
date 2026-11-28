package com.localpocket.shared.xp

import com.localpocket.core.*
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import java.io.File
import java.security.MessageDigest
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

/**
 * Debug-only remote control for the cross-platform test (`scripts/xp/run.sh`,
 * docs/agents/cross-platform-qa.md); the Kotlin twin of Apple's `XPAgent.swift`.
 *
 * The conductor writes `cmd-<n>.json` (`{"id": n, "op": "...", "args": {...}}`) into [dir]; the agent
 * runs the command on the app's own core instance (the one its models use) and answers with
 * `res-<n>.json` (`{"id", "ok", "data" | "error", "t"}`). Same op names, arguments and answers on all
 * four platforms; enums are written the Swift way (`android`, `onlyHere`, `local`). [extra] adds
 * app-specific ops. Started only by debug builds (Android) or the desktop agent entry point (tests).
 */
class XpAgent(
    private val dir: File,
    private val core: FaveCore,
    private val platform: String,
    private val scope: CoroutineScope,
    private val onChange: suspend () -> Unit = {},
    private val extra: (suspend (op: String, args: Map<String, Any?>) -> Any?)? = null,
) {
    private val done = HashSet<Long>()
    private val arrivedAt = ConcurrentHashMap<String, Long>()
    /** Outcomes of invitations / join requests this device sent, by id. */
    private val inviteOutcomes = ConcurrentHashMap<ULong, String>()
    private val joinOutcomes = ConcurrentHashMap<ULong, String>()
    private var loop: Job? = null
    private var events: Job? = null
    /** Called after a `quit` command. */
    var onQuit: () -> Unit = {}
    private val filesDir get() = File(dir, "files")

    fun start() {
        dir.mkdirs(); filesDir.mkdirs()
        // Commands from an earlier run must not run again (the done-set starts empty).
        dir.listFiles()?.filter { it.name.startsWith("cmd-") || it.name.startsWith("res-") }?.forEach { it.delete() }
        events = scope.launch {
            core.events().collect { e ->
                when (e) {
                    is CoreEvent.ItemArrived -> arrivedAt[e.id] = now()
                    is CoreEvent.InviteAnswered -> inviteOutcomes[e.id] = camel(e.outcome.name)
                    is CoreEvent.JoinRequestAnswered -> joinOutcomes[e.id] = camel(e.outcome.name)
                    else -> {}
                }
            }
        }
        write("ready.json", mapOf("t" to now(), "device" to core.deviceName, "platform" to platform))
        loop = scope.launch {
            while (isActive) {
                runCatching { poll() }
                delay(100)
            }
        }
    }

    fun stop() { loop?.cancel(); events?.cancel() }

    private suspend fun poll() {
        val names = dir.list()?.filter { it.startsWith("cmd-") && it.endsWith(".json") }?.sorted() ?: return
        for (name in names) {
            val obj = runCatching { MiniJson.parse(File(dir, name).readText()) as Map<*, *> }.getOrNull() ?: continue
            val id = (obj["id"] as? Number)?.toLong() ?: continue
            if (!done.add(id)) continue
            val op = obj["op"] as? String ?: ""
            @Suppress("UNCHECKED_CAST")
            val args = obj["args"] as? Map<String, Any?> ?: emptyMap()
            val res = LinkedHashMap<String, Any?>()
            res["id"] = id
            try {
                res["data"] = run(op, args)
                res["ok"] = true
            } catch (e: Throwable) {
                res["ok"] = false
                res["error"] = e.message ?: e.toString()
            }
            res["t"] = now()
            write("res-$id.json", res)
            if (op == "quit") onQuit()
        }
    }

    private fun write(name: String, obj: Any?) {
        val tmp = File(dir, ".$name.tmp")
        tmp.writeText(MiniJson.write(obj))
        val dst = File(dir, name)
        dst.delete()
        tmp.renameTo(dst)
    }

    private fun str(a: Map<String, Any?>, k: String): String = a[k] as? String ?: throw IllegalArgumentException("missing $k")
    private fun int(a: Map<String, Any?>, k: String): Int = (a[k] as? Number)?.toInt() ?: throw IllegalArgumentException("missing $k")
    private fun bool(a: Map<String, Any?>, k: String, def: Boolean): Boolean = a[k] as? Boolean ?: def
    @Suppress("UNCHECKED_CAST")
    private fun ids(a: Map<String, Any?>): List<String> = (a["ids"] as? List<String>) ?: listOf(str(a, "id"))
    private fun uid(a: Map<String, Any?>): ULong = ((a["id"] as? Number)?.toLong() ?: -1L).toULong()

    private fun endpoint(a: Map<String, Any?>) = PeerEndpoint(str(a, "host"), int(a, "port"), a["name"] as? String ?: "", DeviceKind.OTHER, null, null)

    // Commands (same names, arguments and answers as XPAgent.swift)

    @Suppress("UNCHECKED_CAST")
    private suspend fun run(op: String, a: Map<String, Any?>): Any? = when (op) {
        "ping" -> mapOf("platform" to platform, "device" to core.deviceName, "deviceId" to core.deviceId)
        "state" -> {
            val g = core.groupState()
            val counts = runCatching { core.counts() }.getOrNull()
            val info = core.discoveryInfo()
            mapOf(
                "platform" to platform, "deviceId" to core.deviceId, "deviceName" to core.deviceName,
                "hasGroup" to g.hasGroup, "removed" to g.removedFromGroup, "isTeam" to g.isTeam,
                "personId" to (g.myPersonId ?: ""), "personName" to (g.myPersonName ?: ""), "shortCode" to (g.shortCode ?: ""),
                "passwordChangeRecommended" to g.passwordChangeRecommended,
                "port" to (info?.port ?: 0), "txt" to (info?.txt ?: emptyMap()),
                "members" to g.members.map { m ->
                    mapOf("id" to m.id, "name" to m.name, "kind" to m.kind.wireName, "this" to m.isThisDevice, "online" to m.online,
                        "personId" to (m.personId ?: ""), "personName" to (m.personName ?: ""), "status" to (m.statusCode?.let { camel(it.name) } ?: m.status))
                },
                "all" to (counts?.all ?: -1), "trash" to (counts?.trash ?: -1), "history" to (counts?.history ?: -1),
            )
        }
        // No password in the apps since 28 Nov 2026: a random internal one unless the conductor gives one.
        "createGroup" -> { core.createGroup(a["password"] as? String ?: GroupSecret.random(), a["person"] as? String); onChange(); null }
        "deviceCode" -> mapOf("code" to core.newDeviceCode())
        "invite" -> core.newInvite(bool(a, "mine", false)).let { mapOf("code" to it.code, "port" to (it.port ?: 0)) }
        "join" -> {
            val code = a["code"] as? String
            core.join(endpoint(a), str(a, "password"), if (code != null) JoinAs.MyDevice(code) else JoinAs.NewPerson(a["person"] as? String))
            onChange(); null
        }
        "joinInvite" -> { core.joinWithInvite(endpoint(a), str(a, "code"), a["name"] as? String); onChange(); null }
        "addPeer" -> { core.addPeer(str(a, "host"), int(a, "port")); null }
        "syncNow" -> { core.syncNow(); null }
        "network" -> { core.setNetworkAllowed(bool(a, "allowed", true)); null }
        // Joining by invitation and "Ask to join" (same names and answers as XPAgent.swift).
        "info" -> core.discoveryInfo()?.let { mapOf("port" to it.port, "instance" to it.instanceName, "txt" to it.txt) }
        "see" -> {
            @Suppress("UNCHECKED_CAST") val t = (a["txt"] as? Map<String, Any?>)?.mapValues { it.value.toString() } ?: emptyMap()
            core.peersChanged(listOf(PeerEndpoint(str(a, "host"), int(a, "port"), t["n"] ?: "", DeviceKind.entries.firstOrNull { it.wireName == t["k"] } ?: DeviceKind.OTHER,
                t["c"], t["g"], a["instance"] as? String, t["i"] == "1", t["s"], t["j"] == "1")))
            null
        }
        "nearby" -> core.nearbyDevices().map { mapOf("id" to it.id, "model" to it.model, "kind" to it.kind.wireName, "inOtherGroup" to it.inOtherGroup, "canAskToJoin" to it.canAskToJoin) }
        "inviteNearby" -> core.invite(str(a, "id"), bool(a, "mine", false)).let { mapOf("id" to it.id.toLong(), "number" to it.number) }
        "inviteOutcome" -> mapOf("outcome" to inviteOutcomes[uid(a)])
        "pendingInvite" -> core.pendingInvite()?.let { mapOf("id" to it.id.toLong(), "number" to it.number, "mine" to it.mine, "fromName" to it.fromName) }
        "answerInvite" -> { core.answerInvite(uid(a), bool(a, "accept", true), a["name"] as? String); onChange(); null }
        "askToJoin" -> core.askToJoin(str(a, "id"), a["name"] as? String).let { mapOf("id" to it.id.toLong(), "number" to it.number) }
        "joinOutcome" -> mapOf("outcome" to joinOutcomes[uid(a)])
        "cancelJoin" -> { core.cancelJoinRequest(uid(a)); null }
        "pendingJoin" -> core.pendingJoinRequest()?.let { mapOf("id" to it.id.toLong(), "number" to it.number, "fromName" to it.fromName) }
        "answerJoin" -> { core.answerJoinRequest(uid(a), bool(a, "accept", true)); onChange(); null }
        "removePerson" -> { core.removePerson(str(a, "personId")); onChange(); null }
        "removeMember" -> { core.removeMember(str(a, "deviceId")); onChange(); null }
        "setPersonName" -> { core.setPersonName(str(a, "name")); null }
        "createText" -> {
            val id = core.createText(a["title"] as? String, str(a, "body"), FavoriteKind.TEXT, a["collection"] as? String)
            onChange(); mapOf("id" to id, "t" to now())
        }
        "find" -> core.favorites(FavoriteQuery(text = a["text"] as? String ?: "", limit = 500)).map(::summary)
        "detail" -> {
            val d = core.favorite(str(a, "id"))
            summary(d.summary) + mapOf(
                "body" to d.body, "notes" to d.notes, "tags" to d.tags, "filename" to d.filename, "mime" to d.mime,
                "team" to d.team, "origin" to d.originDeviceName, "addedBy" to d.addedBy,
            ) + (d.conflict?.let { c ->
                mapOf("conflict" to mapOf("field" to c.field, "a" to mapOf("device" to c.a.deviceName, "text" to c.a.text), "b" to mapOf("device" to c.b.deviceName, "text" to c.b.text)))
            } ?: emptyMap())
        }
        "update" -> { core.update(str(a, "id"), a["title"] as? String, a["body"] as? String, a["notes"] as? String); onChange(); mapOf("t" to now()) }
        "tags" -> { core.setTags(str(a, "id"), (a["tags"] as? List<String>) ?: emptyList()); null }
        "resolve" -> {
            core.resolveConflict(str(a, "id"), when (a["choice"]) { "a" -> ConflictChoice.A; "b" -> ConflictChoice.B; else -> ConflictChoice.KEEP_BOTH })
            onChange(); null
        }
        "writeFile" -> {
            // Deterministic bytes (same formula as XPAgent.swift), so large files never cross adb.
            val name = str(a, "name")
            val size = (a["size"] as? Number)?.toInt() ?: 0
            val seed = (a["seed"] as? Number)?.toInt() ?: 0
            val folder = File(filesDir, UUID.randomUUID().toString()).apply { mkdirs() }
            val f = File(folder, name)
            val text = a["text"] as? String
            val bytes = text?.toByteArray(Charsets.UTF_8) ?: ByteArray(size) { i -> (i * 31 + (i shr 12) * 17 + seed).toByte() }
            f.writeBytes(bytes)
            mapOf("path" to f.absolutePath, "size" to bytes.size, "sha256" to sha256(bytes))
        }
        "importFile" -> {
            val r = core.importFile(str(a, "path"), a["title"] as? String, a["collection"] as? String)
            onChange(); mapOf("id" to r.favoriteId, "alreadyIn" to r.alreadyIn, "t" to now())
        }
        "ensureLocal" -> mapOf("state" to core.ensureLocal(str(a, "id")).name.lowercase())
        "keepOffline" -> { core.setKeepOffline(str(a, "id"), bool(a, "keep", true)); null }
        "file" -> {
            val p = core.filePath(str(a, "id"))
            val f = p?.let(::File)
            if (f == null || !f.isFile) mapOf("present" to false)
            else mapOf("present" to true, "name" to f.name, "size" to f.length(), "sha256" to sha256(f))
        }
        "arrived" -> mapOf("t" to (arrivedAt[str(a, "id")] ?: 0L))
        "delete" -> { core.delete(ids(a)); onChange(); null }
        "restore" -> { core.restore(ids(a)); onChange(); null }
        "trash" -> core.trash().map { mapOf("id" to it.id, "title" to it.title, "daysLeft" to it.daysLeft) }
        "collections" -> core.collections().map { mapOf("id" to it.id, "name" to it.name, "team" to it.team, "count" to it.count, "parentId" to it.parentId) }
        "createCollection" -> {
            val id = core.createCollection(str(a, "name"), a["parentId"] as? String)
            (a["team"] as? Boolean)?.let { core.setCollectionTeam(id, it) }
            onChange(); mapOf("id" to id)
        }
        "setTeam" -> { core.setCollectionTeam(str(a, "id"), bool(a, "team", true)); onChange(); null }
        "move" -> { core.move(ids(a), a["collection"] as? String); onChange(); null }
        "recordClip" -> mapOf("id" to core.recordClip(NewClip(NewClip.Content.Text(str(a, "text")), "xp")))
        "history" -> core.history(a["text"] as? String ?: "").map { mapOf("id" to it.id, "text" to it.text, "kind" to it.kind.name.lowercase(), "fromDevice" to it.fromDevice) }
        "quit" -> null
        else -> extra?.invoke(op, a) ?: throw IllegalArgumentException("unknown op $op")
    }

    private fun summary(s: FavoriteSummary): Map<String, Any?> = mapOf(
        "id" to s.id, "title" to s.title, "kind" to s.kind.name.lowercase(), "localState" to s.localState.name.lowercase(),
        "delivery" to camel(s.delivery.name), "size" to (s.byteSize ?: -1L), "collectionId" to s.collectionId,
        "hasThumb" to (s.thumbnailPath != null),
    )

    companion object {
        fun now(): Long = System.currentTimeMillis()
        /** ONLY_HERE → onlyHere (Swift's enum case names). */
        fun camel(s: String): String = s.lowercase().split('_').mapIndexed { i, w -> if (i == 0) w else w.replaceFirstChar(Char::uppercase) }.joinToString("")
        fun sha256(b: ByteArray): String = MessageDigest.getInstance("SHA-256").digest(b).hex()
        fun sha256(f: File): String {
            val md = MessageDigest.getInstance("SHA-256")
            f.inputStream().use { input ->
                val buf = ByteArray(1 shl 16)
                while (true) { val n = input.read(buf); if (n < 0) break; md.update(buf, 0, n) }
            }
            return md.digest().hex()
        }
        private fun ByteArray.hex() = joinToString("") { "%02x".format(it) }
    }
}
