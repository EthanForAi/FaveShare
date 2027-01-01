package com.localpocket.core

// Value types shared by the Android and Windows apps and the core adapters. Mirrors
// apple/Packages/LocalPocketKit/Sources/LocalPocketKit/Models.swift (same names, same meaning).
// Ids are lowercase hex strings produced by the core. Times are Unix epoch milliseconds.

enum class FavoriteKind {
    TEXT, LINK, IMAGE, VIDEO, FILE, CODE;

    val isTextual: Boolean get() = this == TEXT || this == LINK || this == CODE
}

enum class KindFilter {
    ALL, TEXT, LINKS, IMAGES, FILES;

    fun matches(k: FavoriteKind): Boolean = when (this) {
        ALL -> true
        TEXT -> k == FavoriteKind.TEXT || k == FavoriteKind.CODE
        LINKS -> k == FavoriteKind.LINK
        IMAGES -> k == FavoriteKind.IMAGE
        FILES -> k == FavoriteKind.FILE || k == FavoriteKind.VIDEO
    }
}

/** Whether a favorite's file is on this device. */
enum class AssetLocalState { NONE, LOCAL, REMOTE, DOWNLOADING }

/** Delivery of a favorite to the group, as one word for list rows. */
enum class DeliveryState { ONLY_HERE, SYNCED, SENDING, WAITING, CONFLICT }

data class FavoriteQuery(
    val text: String = "",
    /** null = all collections. */
    val collectionId: String? = null,
    val kind: KindFilter = KindFilter.ALL,
    val offset: Int = 0,
    val limit: Int = 200,
    val unsortedOnly: Boolean = false,
)

data class FavoriteSummary(
    val id: String,
    val kind: FavoriteKind,
    val title: String,
    val subtitle: String,
    val collectionId: String?,
    val pinned: Boolean,
    val delivery: DeliveryState,
    val localState: AssetLocalState,
    val byteSize: Long?,
    /** Absolute path of a JPEG thumbnail on this device, if any. */
    val thumbnailPath: String?,
    val updatedAtMs: Long,
)

data class ConflictVersion(val deviceName: String, val editedAtMs: Long, val text: String)

data class ConflictInfo(val field: String, val a: ConflictVersion, val b: ConflictVersion)

enum class ConflictChoice { A, B, KEEP_BOTH }

enum class DeliveryCode {
    SAVED_HERE, UP_TO_DATE, SENDING, WAITING_FOR_WIFI, OFFLINE, DOWNLOADS_WHEN_OPENED, DOWNLOADING,
    DIFFERENT_VERSION, NOT_PAIRED, PAUSED, UPDATE_REQUIRED, OTHER,
}

data class DeviceDelivery(
    val deviceId: String,
    val deviceName: String,
    val deviceKind: DeviceKind,
    val isThisDevice: Boolean,
    /** Already-worded status line ("Up to date"), see [CoreText]. */
    val status: String,
    val ok: Boolean,
    val code: DeliveryCode = DeliveryCode.OTHER,
)

data class FavoriteDetail(
    val summary: FavoriteSummary,
    val body: String?,
    val notes: String,
    val tags: List<String>,
    val filename: String?,
    val mime: String?,
    val info: String?,
    /** Path of the complete local file (under its original name where possible), or null. */
    val filePath: String?,
    val keepOffline: Boolean,
    val createdAtMs: Long,
    val originDeviceName: String,
    val deliveries: List<DeviceDelivery>,
    val conflict: ConflictInfo?,
    val team: Boolean = false,
    val addedBy: String? = null,
) {
    val id: String get() = summary.id
    /** The titles this shows: its own and both sides of a conflict. */
    val shownTitles: List<String> get() = listOf(summary.title) + shown("title")
    /** The texts this shows, likewise. */
    val shownBodies: List<String> get() = listOf(body ?: "") + shown("body")
    private fun shown(field: String) = conflict?.takeIf { it.field == field }?.let { listOf(it.a.text, it.b.text) }.orEmpty()
}

data class CollectionInfo(
    val id: String,
    val name: String,
    val parentId: String?,
    val colorIndex: Int,
    val count: Int,
    /** Team collection (shared with everyone in the team) vs Only me. */
    val team: Boolean = false,
)

data class TrashItem(val id: String, val kind: FavoriteKind, val title: String, val deletedAtMs: Long, val daysLeft: Int)

/** `alreadyIn`: the collection name (or "Unsorted") of an existing copy, else null. */
data class SaveResult(val favoriteId: String, val alreadyIn: String?)

// History

data class HistoryClip(
    val id: String,
    val kind: FavoriteKind,
    val text: String,
    val sourceApp: String?,
    val copiedAtMs: Long,
    val byteSize: Long?,
    val storedAs: String,
    val pinned: Boolean,
    val sourceMissing: Boolean,
    /** Saved as a favorite that is still in Favorites (off once it is deleted anywhere, on again when restored). */
    val favorited: Boolean,
    val nameOnly: Boolean = false,
    val fromDevice: String? = null,
    val receivedFile: ReceivedFile? = null,
    val mime: String? = null,
    /** Sent here on purpose from another of my devices ("Send to …"): no expiry, file already here. */
    val sent: Boolean = false,
    /** Its favorite is in a Team collection: turning the star off removes it for the team. */
    val favoriteTeam: Boolean = false,
)

/** What "Save to collection…" did with History clips ([FaveCore.saveClips]), counted per outcome. */
data class SaveClipsResult(
    /** New favorites made in the collection. */
    val saved: Int = 0,
    /** Clips that were already favorites elsewhere and moved into the collection. */
    val moved: Int = 0,
    /** Clips that were already favorites in that collection (nothing changed). */
    val alreadyThere: Int = 0,
    /** Images or files still on another device: download them first. */
    val notDownloaded: Int = 0,
    /** The original file is gone, or the clip was removed meanwhile. */
    val missing: Int = 0,
    /** Anything else (disk full…). */
    val failed: Int = 0,
    /** The favorites now in the collection (saved, moved and already there), in clip order. */
    val favoriteIds: List<String> = emptyList(),
) {
    /** Clips now in the collection. */
    val inCollection: Int get() = saved + moved + alreadyThere
    /** Clips that could not be saved. */
    val notSaved: Int get() = notDownloaded + missing + failed
}

data class ReceivedFile(val requested: Boolean, val downloaded: Boolean, val expiresAtMs: Long)

data class Invite(val code: String, val myDevice: Boolean, val expiresAtMs: Long, val port: Int?) {
    /** The QR-code link (`faveshare://join?h=…&p=…&c=…&k=mine|family`), or null without a port. */
    fun url(host: String): String? {
        val p = port ?: return null
        return "faveshare://join?h=${enc(host)}&p=$p&c=${enc(code)}&k=${if (myDevice) "mine" else "family"}"
    }

    private fun enc(s: String): String = buildString {
        for (b in s.encodeToByteArray()) {
            val c = b.toInt().toChar()
            if (c.isLetterOrDigit() && b >= 0 || c in "-._~") append(c) else append('%' + (b.toInt() and 0xff).toString(16).uppercase().padStart(2, '0'))
        }
    }
}

data class ScannedInvite(val host: String, val port: Int, val code: String, val myDevice: Boolean) {
    val endpoint: PeerEndpoint get() = PeerEndpoint(host, port, host, DeviceKind.OTHER, null, null)

    companion object {
        /** Parses a scanned `faveshare://join?...` link; null when it is not a valid invite. */
        fun parse(string: String): ScannedInvite? {
            val prefix = "faveshare://join"
            if (!string.startsWith(prefix)) return null
            val rest = string.removePrefix(prefix)
            if (rest.isNotEmpty() && !rest.startsWith("?") && !rest.startsWith("/?")) return null
            val query = rest.substringAfter('?', "")
            val q = LinkedHashMap<String, String>()
            for (part in query.split('&')) {
                if (part.isEmpty()) continue
                val k = dec(part.substringBefore('='))
                if (k !in q) q[k] = dec(part.substringAfter('=', ""))
            }
            val h = q["h"]?.takeIf { it.isNotEmpty() } ?: return null
            val p = q["p"]?.toIntOrNull()?.takeIf { it in 1..65535 } ?: return null
            val c = q["c"]?.takeIf { it.length >= 8 } ?: return null
            return ScannedInvite(h, p, c, q["k"] == "mine")
        }

        private fun dec(s: String): String {
            val out = ArrayList<Byte>()
            var i = 0
            while (i < s.length) {
                val ch = s[i]
                if (ch == '%' && i + 2 < s.length) {
                    val v = s.substring(i + 1, i + 3).toIntOrNull(16)
                    if (v != null) { out.add(v.toByte()); i += 3; continue }
                }
                if (ch == '+') out.add(' '.code.toByte()) else out.addAll(ch.toString().encodeToByteArray().toList())
                i++
            }
            return out.toByteArray().decodeToString()
        }
    }
}

sealed interface ClipContent {
    data class Text(val text: String) : ClipContent
    data class File(val path: String) : ClipContent
    data object Unavailable : ClipContent
}

/** One file of a clipboard batch ([FaveCore.filesForClipboard]); [named] is false when only the stored file (no name) could be given. */
data class ClipboardFile(val clipId: String, val path: String, val named: Boolean)

data class LibraryCounts(val all: Int, val unsorted: Int, val byCollection: Map<String, Int>, val history: Int, val trash: Int)

data class NewClip(val content: Content, val sourceApp: String?) {
    sealed interface Content {
        data class Text(val text: String) : Content
        data class Link(val text: String) : Content
        data class Code(val text: String) : Content
        class ImageData(val bytes: ByteArray, val mime: String) : Content
        /** A copied file kept as a reference; `nameOnly` when only its name could be read. */
        data class File(val path: String, val nameOnly: Boolean) : Content
    }
}

// Group & sync

enum class DeviceKind { MAC, IPHONE, IPAD, WINDOWS, ANDROID, OTHER;

    /** The name the core and the Bonjour TXT record use ("mac", "android", …). */
    val wireName: String get() = name.lowercase()
}

enum class MemberStatusCode { THIS_DEVICE, UP_TO_DATE, SENDING, WAITING_FOR_NETWORK, PAUSED, OFFLINE, UPDATE_REQUIRED, RECEIVING, CONNECTED }

data class DeviceInfo(
    val id: String,
    val name: String,
    val kind: DeviceKind,
    val isThisDevice: Boolean,
    val online: Boolean,
    val status: String,
    val favoriteCount: Int?,
    val statusCode: MemberStatusCode? = null,
    val pendingChanges: Int = 0,
    val personId: String? = null,
    val personName: String? = null,
)

data class GroupState(
    val hasGroup: Boolean,
    val members: List<DeviceInfo>,
    val passwordChangeRecommended: Boolean,
    val removedFromGroup: Boolean,
    val shortCode: String? = null,
    val myPersonId: String? = null,
    val myPersonName: String? = null,
    /** In a team with other people. */
    val isTeam: Boolean = false,
    /** No password of my own to show or change (made by a nearby invite). */
    val autoPassword: Boolean = false,
    val inShared: Boolean = false,
) {
    /** Members grouped by person, me first, then by person id (as on Apple). */
    val people: List<PersonGroup>
        get() {
            val mine = myPersonId ?: ""
            val order = ArrayList<String>()
            val byPerson = LinkedHashMap<String, MutableList<DeviceInfo>>()
            for (m in members) {
                val p = m.personId ?: mine
                if (p !in byPerson) order.add(p)
                byPerson.getOrPut(p) { ArrayList() }.add(m)
            }
            order.sortWith { a, b -> if (a == b) 0 else if (a == mine) -1 else if (b == mine) 1 else a.compareTo(b) }
            return order.map { p ->
                val devices = byPerson[p].orEmpty()
                PersonGroup(p, devices.firstNotNullOfOrNull { it.personName } ?: if (p == mine) myPersonName else null, p == mine, devices)
            }
        }
}

data class PersonGroup(val id: String, val name: String?, val isMe: Boolean, val devices: List<DeviceInfo>)

sealed interface JoinAs {
    data class NewPerson(val name: String?) : JoinAs
    data class MyDevice(val code: String) : JoinAs
}

data class PeerEndpoint(
    val host: String,
    val port: Int,
    val name: String,
    val kind: DeviceKind,
    val shortCode: String?,
    val groupTag: String?,
    val instanceName: String? = null,
    val acceptsInvites: Boolean = false,
    val sharedTag: String? = null,
    /** TXT `j=1`: this device is in a group and takes "Ask to join" requests (1.2 and later). */
    val acceptsJoinRequests: Boolean = false,
) {
    val id: String get() = "$host:$port"
}

/** `canAskToJoin`: it is in a group and takes "Ask to join" requests. */
data class NearbyDevice(val id: String, val model: String, val kind: DeviceKind, val shortCode: String?, val inOtherGroup: Boolean, val canAskToJoin: Boolean = false)

/** An "Ask to join" request this device sent; the answer arrives as [CoreEvent.JoinRequestAnswered]. */
data class OutgoingJoinRequest(val id: ULong, val number: Int) {
    /** 0–99; both screens show it as two digits. */
    val numberText: String get() = number.toString().padStart(2, '0')
}

/** Someone nearby asks to join this device's shared group. `fromName`: the name they typed, else their device model. */
data class IncomingJoinRequest(val id: ULong, val fromName: String, val fromKind: DeviceKind, val number: Int) {
    val numberText: String get() = number.toString().padStart(2, '0')
}

data class OutgoingInvite(val id: ULong, val number: Int) {
    val numberText: String get() = number.toString().padStart(2, '0')
}

data class IncomingInvite(
    val id: ULong,
    val fromName: String,
    val fromKind: DeviceKind,
    val personName: String?,
    val people: List<String>,
    val number: Int,
    val mine: Boolean = false,
) {
    val numberText: String get() = number.toString().padStart(2, '0')
}

enum class InviteOutcome { JOINED, DECLINED, BUSY, ALREADY_MEMBER, NO_ANSWER, FAILED }

data class DiscoveryInfo(val serviceType: String, val instanceName: String, val port: Int, val txt: Map<String, String>)

enum class SyncPhase { NO_GROUP, PAUSED, OFFLINE, WAITING_FOR_WIFI, IDLE, SYNCING }

data class SyncStatus(val phase: SyncPhase, val onlinePeers: Int, val totalPeers: Int, val pendingChanges: Int)

data class StorageReport(
    val favoritesBytes: Long,
    val historyCacheBytes: Long,
    val historyCacheLimitBytes: Long,
    val trashBytes: Long,
    val partialBytes: Long,
    val databaseBytes: Long,
)

data class DuplicateGroup(val id: String, val favoriteIds: List<String>, val title: String)

data class Settings(
    val historyEnabled: Boolean = true,
    /** 1 (default), 7, 30, 90, 0 = forever. */
    val historyRetentionDays: Int = 1,
    /** 200, 500, 1024, 2048. */
    val historyCacheLimitMB: Int = 500,
    /** Skip clips password managers mark as concealed / sensitive. */
    val skipConcealed: Boolean = true,
    /** App ids (Windows process names, Android packages) whose clips are not recorded. */
    val excludedApps: List<String> = emptyList(),
    /** 0 = never, 5, 20, 100, -1 = always (default). */
    val phoneAutoDownloadMB: Int = -1,
    val checkClipboardOnOpen: Boolean = true,
    val syncPaused: Boolean = false,
    val clipboardSync: Boolean = true,
    val clipFileMinutes: Int = 30,
    /** Put what my other devices send here ("Send to …") on the clipboard. */
    val sentToClipboard: Boolean = true,
    /** On a phone: put what I just copied on my computer on this phone's clipboard when I open the app. */
    val desktopClipToClipboard: Boolean = true,
)

/**
 * The clip just copied on one of my computers to put on this phone's clipboard
 * ([FaveCore.desktopClipForClipboard]); [clip].fromDevice is the computer's name.
 */
data class DesktopClip(val clip: HistoryClip, val action: DesktopClipAction)

sealed interface DesktopClipAction {
    /** Text, link or code: put [HistoryClip.text] on the clipboard now. */
    data object Text : DesktopClipAction
    /** The file is here under its real name. */
    data class Ready(val path: String) : DesktopClipAction
    /** Being downloaded; ask again when History changes. */
    data object Downloading : DesktopClipAction
    /** Too big to fetch automatically: hint, then mark applied. */
    data object TooBig : DesktopClipAction
}

// Send to … (docs/protocol-send.md)

/** One of my other devices I can send to (computers first). `online` = connected now ("Nearby"). */
data class SendTarget(val deviceId: String, val name: String, val kind: DeviceKind, val online: Boolean, val lastSeenMs: Long = 0)

/** One thing to send: [text] for text, links and code; [path] for a file on this device. */
data class SendItem(
    val kind: FavoriteKind,
    val name: String? = null,
    val mime: String? = null,
    val text: String? = null,
    val path: String? = null,
    val thumb: ByteArray? = null,
) {
    override fun equals(other: Any?): Boolean = other is SendItem && kind == other.kind && name == other.name &&
        mime == other.mime && text == other.text && path == other.path && (thumb?.contentEquals(other.thumb ?: ByteArray(0)) ?: (other.thumb == null))
    override fun hashCode(): Int = listOf(kind, name, mime, text, path).hashCode()
}

enum class SendRefusal { HISTORY_OFF, NO_SPACE, NOT_YOUR_DEVICE, BUSY, NEEDS_UPDATE }

/** How a send ended. Not reachable, timed out and a file gone are thrown as [CoreError] instead. */
sealed interface SendOutcome {
    data class Sent(val stored: Int, val failed: Int) : SendOutcome
    data class Refused(val reason: SendRefusal, val neededBytes: Long = 0) : SendOutcome
}

// Events and errors

sealed interface CoreEvent {
    data object LibraryChanged : CoreEvent
    data object HistoryChanged : CoreEvent
    data object MembersChanged : CoreEvent
    data object SyncStatusChanged : CoreEvent
    data class ItemArrived(val id: String, val title: String, val fromDevice: String) : CoreEvent
    data class TransferProgress(val favoriteId: String?, val done: Long, val total: Long) : CoreEvent
    data class TransferFinished(val favoriteId: String?, val ok: Boolean) : CoreEvent
    data class TransferPaused(val favoriteId: String?, val reason: TransferPauseReason) : CoreEvent
    data class VersionMismatch(val deviceName: String) : CoreEvent
    data object RemovedFromGroup : CoreEvent
    data object NearbyChanged : CoreEvent
    data class InviteReceived(val invite: IncomingInvite) : CoreEvent
    data class InviteClosed(val id: ULong) : CoreEvent
    data class InviteAnswered(val id: ULong, val outcome: InviteOutcome, val name: String) : CoreEvent
    /** Someone nearby asks to join this device's shared group: answer with [FaveCore.answerJoinRequest]. */
    data class JoinRequestReceived(val request: IncomingJoinRequest) : CoreEvent
    /** A request shown here was answered elsewhere, withdrawn or timed out. */
    data class JoinRequestClosed(val id: ULong) : CoreEvent
    /** How an "Ask to join" request this device sent ended (invitation outcomes reused). */
    data class JoinRequestAnswered(val id: ULong, val outcome: InviteOutcome) : CoreEvent
    /** Another of my devices sent items here ("Send to …"); they are in History as [clipIds], oldest first. */
    data class SentItemsArrived(val fromDeviceId: String, val fromName: String, val clipIds: List<String>) : CoreEvent
    /**
     * The device at [address] ("host:port", entered by hand) answered but is in another group, so
     * it never syncs from there: say so and point to "Add my device". Once per address.
     */
    data class PeerInOtherGroup(val address: String) : CoreEvent {
        /** The host as the user typed it ("[fe80::1]:7" → "fe80::1", "10.0.0.2:5" → "10.0.0.2"). */
        val host: String get() = when {
            address.startsWith("[") && address.contains(']') -> address.substring(1, address.indexOf(']'))
            address.count { it == ':' } == 1 -> address.substringBeforeLast(':')
            else -> address
        }
    }
}

sealed interface TransferPauseReason {
    data class NoSpace(val neededBytes: Long) : TransferPauseReason
    data object NetworkNotAllowed : TransferPauseReason
    data object Disconnected : TransferPauseReason
}

/** The errors the apps see (mirrors Swift `CoreError`). `message` is worded through [CoreText]. */
sealed class CoreError(message: String) : Exception(message) {
    class NoSpace(val neededBytes: Long) : CoreError(CoreText.f("Not enough free space. Free up %@ and try again.", CoreText.bytes(neededBytes)))
    class SourceMissing : CoreError(CoreText.l("The original file is missing, so it can't be saved. Find the file and copy it again."))
    class NotFound : CoreError(CoreText.l("This item no longer exists."))
    class Corrupt : CoreError(CoreText.l("The file didn't pass its integrity check. It will be downloaded again."))
    class WrongPassword(val attemptsLeft: Int?) : CoreError(
        if (attemptsLeft != null) CoreText.f("That password didn't work. %lld tries left before a short wait.", attemptsLeft)
        else CoreText.l("That password didn't work."),
    )
    class WrongDeviceCode : CoreError(CoreText.l("That code didn't match. On your other device, open Devices, tap Add my device and type the code it shows."))
    class TooManyAttempts(val retryAfterSeconds: Int) : CoreError(CoreText.f("Too many tries. Wait %lld minutes, then try again.", maxOf(1, retryAfterSeconds / 60)))
    class VersionMismatch : CoreError(CoreText.l("Update FaveShare on all your devices to keep syncing."))
    class NotMember : CoreError(CoreText.l("This device isn't in your sync group."))
    class NoGroup : CoreError(CoreText.l("Set up your sync group first."))
    class NetworkNotAllowed : CoreError(CoreText.l("Sync waits for Wi-Fi. Nothing uses mobile data."))
    class Invalid(val detail: String) : CoreError(detail)
    class Other(val detail: String) : CoreError(detail)

    override fun equals(other: Any?): Boolean = other is CoreError && other::class == this::class && other.message == message
    override fun hashCode(): Int = this::class.hashCode() * 31 + (message?.hashCode() ?: 0)
    override fun toString(): String = "${this::class.simpleName}($message)"
}
