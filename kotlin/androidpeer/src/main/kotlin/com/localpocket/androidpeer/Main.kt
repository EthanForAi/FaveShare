package com.localpocket.androidpeer

import com.localpocket.core.*
import kotlinx.coroutines.runBlocking
import java.io.File
import java.net.ServerSocket
import java.nio.file.Files

/**
 * Headless Mac peer: `run --args="<corePort> <controlPort>"`. One line per request, one line per
 * answer ("OK <value>" or "ERR <message>"). Fields in answers are separated by TAB.
 *
 *   GROUP <password>            create a group           → OK <short code>
 *   DEVICECODE                  "Add my device" code     → OK <code>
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
    dir.deleteRecursively(); Unit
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
        "GROUP" -> { core.createGroup(arg, "Wen"); core.groupState().shortCode ?: "" }
        "DEVICECODE" -> core.newDeviceCode()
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
