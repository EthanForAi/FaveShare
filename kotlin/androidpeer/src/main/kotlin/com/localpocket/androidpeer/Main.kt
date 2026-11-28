package com.localpocket.androidpeer

import com.localpocket.core.*
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import java.io.File
import java.net.ServerSocket
import java.nio.file.Files

/**
 * Headless Mac peer: `run --args="<corePort> <controlPort>"`. One line per request, one line per
 * answer ("OK <value>" or "ERR <message>"). Fields in answers are separated by TAB.
 *
 *   GROUP                       create a group (random internal password) → OK <short code>
 *   INFO                        this core's DNS-SD record → OK <port>\t<instance>\t<k=v;k=v…>
 *   NEARBY <host>\t<port>\t<instance>\t<k=v;…>  a device seen by "DNS-SD" (peersChanged)
 *   INVITE <mine|family>        invite the nearby device  → OK <number>
 *   ANSWER                      the last invitation's outcome (waits up to 30 s) → OK <OUTCOME>
 *   ACCEPTJOIN / DECLINEJOIN    answer the "Ask to join" request shown here (waits up to 30 s) → OK <from name>
 *   NOTE <title>\t<body>        Unsorted note            → OK <id>
 *   TEAMNOTE <coll>\t<title>\t<body>  note in a Team collection (created if needed)
 *   ONLYME <coll>\t<title>\t<body>    note in an Only me collection
 *   FILE <name>\t<bytes>        import a file of that size (pattern bytes) → OK <id>
 *   TITLES                      titles of all favorites  → OK t1\tt2…
 *   BODY <title>                body of a favorite       → OK <body>
 *   LOCAL <title>               file here? size          → OK <LOCAL|REMOTE|…>\t<bytes>
 *   DELETE <title> / RESTORE <title>
 *   TRASH                       titles in Recently Deleted
 *   PEER <host> <port>          static peer
 *   PEOPLE                      number of people         → OK <n>
 *   ONLINE                      online peers
 *   QUIT
 */
fun main(args: Array<String>): Unit = runBlocking {
    val corePort = args.getOrNull(0)?.toInt() ?: 47611
    val controlPort = args.getOrNull(1)?.toInt() ?: 47612
    val dir = Files.createTempDirectory("faveshare-androidpeer").toFile()
    val core = RustFaveCore.start(dir, "Test Mac", DeviceKind.MAC, MemorySecretStore(), RustFaveCore.Profile.DESKTOP,
        RustFaveCore.Options(networkAllowed = true, listenPort = corePort, testMode = true, modelName = "MacBook"))
    launch(kotlinx.coroutines.Dispatchers.Default) {
        core.events().collect { e -> if (e is CoreEvent.InviteAnswered && e.id == lastInvite) lastAnswer = e.outcome }
    }
    println("androidpeer: core on $corePort, control on $controlPort, data $dir")
    val server = ServerSocket(controlPort, 5, java.net.InetAddress.getLoopbackAddress())
    var quit = false
    while (!quit) {
        server.accept().use { s ->
            val r = s.getInputStream().bufferedReader()
            val w = s.getOutputStream().bufferedWriter()
            while (true) {
                val line = r.readLine() ?: break
                val answer = try { handle(core, dir, line).let { "OK $it" } } catch (e: Exception) { "ERR ${e.message ?: e}" }
                if (line == "QUIT") quit = true
                w.write(answer.replace('\n', ' ')); w.newLine(); w.flush()
                if (quit) break
            }
        }
    }
    core.shutdown()
    dir.deleteRecursively()
    kotlin.system.exitProcess(0)
}

@Volatile private var lastInvite: ULong? = null
@Volatile private var lastAnswer: InviteOutcome? = null

private suspend fun waitFor(seconds: Int = 30, check: suspend () -> Boolean) {
    repeat(seconds * 10) { if (check()) return; kotlinx.coroutines.delay(100) }
    throw IllegalStateException("timed out")
}

private suspend fun find(core: FaveCore, title: String) = core.favorites(FavoriteQuery(limit = 500)).first { it.title == title }

private suspend fun collection(core: FaveCore, name: String, team: Boolean): String {
    val id = core.collections().firstOrNull { it.name == name }?.id ?: core.createCollection(name, null)
    core.setCollectionTeam(id, team)
    return id
}

private suspend fun handle(core: RustFaveCore, dir: File, line: String): String {
    val cmd = line.substringBefore(' ')
    val arg = line.substringAfter(' ', "")
    val f = arg.split('\t')
    return when (cmd) {
        "GROUP" -> { core.createGroup(GroupSecret.random(), "Wen"); core.groupState().shortCode ?: "" }
        "INFO" -> core.discoveryInfo()!!.let { "${it.port}\t${it.instanceName}\t" + it.txt.entries.joinToString(";") { (k, v) -> "$k=$v" } }
        "NEARBY" -> {
            val txt = f[3].split(';').filter { '=' in it }.associate { it.substringBefore('=') to it.substringAfter('=') }
            core.peersChanged(listOf(PeerEndpoint(f[0], f[1].toInt(), txt["n"] ?: "", DeviceKind.entries.firstOrNull { it.wireName == txt["k"] } ?: DeviceKind.OTHER,
                txt["c"], txt["g"], f[2], txt["i"] == "1", txt["s"], txt["j"] == "1")))
            waitFor { core.nearbyDevices().isNotEmpty() }
            ""
        }
        "INVITE" -> {
            val d = core.nearbyDevices().first()
            lastAnswer = null
            val o = core.invite(d.id, arg == "mine")
            lastInvite = o.id
            o.number.toString()
        }
        "ANSWER" -> { waitFor { lastAnswer != null }; lastAnswer!!.name }
        "ACCEPTJOIN", "DECLINEJOIN" -> {
            waitFor { core.pendingJoinRequest() != null }
            val r = core.pendingJoinRequest()!!
            core.answerJoinRequest(r.id, cmd == "ACCEPTJOIN")
            r.fromName
        }
        "NOTE" -> core.createText(f[0], f[1], FavoriteKind.TEXT, null)
        "TEAMNOTE" -> core.createText(f[1], f[2], FavoriteKind.TEXT, collection(core, f[0], true))
        "ONLYME" -> core.createText(f[1], f[2], FavoriteKind.TEXT, collection(core, f[0], false))
        "FILE" -> {
            val file = File(dir, "src-${System.nanoTime()}").apply { mkdirs() }.resolve(f[0])
            file.writeBytes(ByteArray(f[1].toInt()) { (it % 251).toByte() })
            core.importFile(file.path, null, null).favoriteId
        }
        "TITLES" -> core.favorites(FavoriteQuery(limit = 500)).joinToString("\t") { it.title }
        "BODY" -> core.favorite(find(core, arg).id).body ?: ""
        "LOCAL" -> { val d = core.favorite(find(core, arg).id); "${d.summary.localState}\t${d.filePath?.let { File(it).length() } ?: -1}" }
        "DELETE" -> { core.delete(listOf(find(core, arg).id)); "" }
        "RESTORE" -> { core.restore(listOf(core.trash().first { it.title == arg }.id)); "" }
        "TRASH" -> core.trash().joinToString("\t") { it.title }
        "PEER" -> { core.addPeer(f[0].substringBefore(' '), arg.substringAfter(' ').toInt()); "" }
        "PEOPLE" -> core.groupState().people.size.toString()
        "ONLINE" -> core.syncStatus().onlinePeers.toString()
        "QUIT" -> ""
        else -> throw IllegalArgumentException("unknown $cmd")
    }
}
