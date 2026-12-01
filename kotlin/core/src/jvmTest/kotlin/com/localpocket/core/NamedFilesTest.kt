package com.localpocket.core

import java.io.File
import java.nio.file.Files
import java.util.concurrent.CountDownLatch
import java.util.concurrent.CopyOnWriteArrayList
import kotlin.concurrent.thread
import kotlin.test.Test
import kotlin.test.assertEquals

class NamedFilesTest {
    @Test
    fun manyCallersAtOnceAllGetTheNamedFileNeverTheRawAsset() {
        // Case: 16 threads ask for the same favorite's named file at the same moment (the detail
        //       view loading while Copy or Share asks), for 20 favorites.
        // Expected: every caller gets named/<favoriteId>/Photo.png with the asset's bytes, never
        //           the asset path (a hash name without an extension); the folder holds only
        //           Photo.png.
        val data = Files.createTempDirectory("lp-named").toFile()
        val named = NamedFiles(File(data, "named"))
        repeat(20) { i ->
            val asset = File(data, "hash$i").apply { writeText("pixels $i") }
            val fav = "fav$i"
            val expected = File(data, "named/$fav/Photo.png").path
            val got = CopyOnWriteArrayList<String>()
            val start = CountDownLatch(1)
            val callers = (1..16).map { thread { start.await(); got += named.path(fav, asset.path, "Photo.png") } }
            start.countDown()
            callers.forEach { it.join() }
            assertEquals(List(16) { expected }, got.toList(), "favorite $i")
            assertEquals("pixels $i", File(expected).readText())
            assertEquals(listOf("Photo.png"), File(data, "named/$fav").list()!!.toList())
        }
    }

    @Test
    fun aRenamedFavoriteKeepsOnlyItsNewName() {
        // Case: path() with "old.txt", then with "new.txt" for the same favorite.
        // Expected: the second path ends in new.txt; only new.txt is left in the folder.
        val data = Files.createTempDirectory("lp-named").toFile()
        val named = NamedFiles(File(data, "named"))
        val asset = File(data, "hash1").apply { writeText("one") }
        named.path("fav1", asset.path, "old.txt")
        val p = named.path("fav1", asset.path, "new.txt")
        assertEquals("new.txt", File(p).name)
        assertEquals(listOf("new.txt"), File(data, "named/fav1").list()!!.toList())
    }
}
