package com.localpocket.windows

import com.localpocket.shared.xp.MiniJson
import kotlinx.coroutines.runBlocking
import java.io.File
import java.nio.file.Files
import kotlin.test.*

class SmokeTestTest {
    @Test fun parsesTheSmokeFlags() {
        // Expected: no flag = normal start; all flags read; missing values are errors, not a normal start.
        assertNull(SmokeTest.parse(listOf("--background", "C:\\a.txt")))
        assertEquals(SmokeTest.Args(File("out"), File("lp.exe"), 150), SmokeTest.parse(listOf("--smoke-test", "out", "--smoke-lp", "lp.exe")))
        assertEquals(40, SmokeTest.parse(listOf("--smoke-lp", "lp", "--smoke-timeout", "40", "--smoke-test", "o"))!!.timeoutSeconds)
        assertFailsWith<IllegalArgumentException> { SmokeTest.parse(listOf("--smoke-test")) }
        assertFailsWith<IllegalArgumentException> { SmokeTest.parse(listOf("--smoke-test", "o")) }
        assertFailsWith<IllegalArgumentException> { SmokeTest.parse(listOf("--smoke-test", "--smoke-lp", "lp")) }
        assertFailsWith<IllegalArgumentException> { SmokeTest.parse(listOf("--smoke-test", "o", "--smoke-lp", "lp", "--smoke-timeout", "x")) }
    }

    @Test fun reportPassesOnlyWhenEveryStepPasses() = runBlocking {
        // Expected: empty = fail; passing steps = pass; a failing step is recorded with its message and fails the run.
        val r = SmokeTest.Report()
        assertFalse(r.pass)
        assertEquals(3, r.step("one") { 3 })
        assertTrue(r.pass)
        assertFailsWith<IllegalStateException> { r.step("two") { error("boom") } }
        assertFalse(r.pass)
        val dir = Files.createTempDirectory("smoke").toFile()
        val obj = MiniJson.parse(r.writeTo(dir).readText()) as Map<*, *>
        assertEquals(false, obj["pass"])
        val steps = obj["steps"] as List<*>
        assertEquals(listOf("one", "two"), steps.map { (it as Map<*, *>)["name"] })
        assertEquals("boom", (steps[1] as Map<*, *>)["detail"])
        assertEquals(Version.APP, (obj["versions"] as Map<*, *>)["app"])
        dir.deleteRecursively()
    }

    @Test fun missingLpFailsWithAResultFile() {
        // Expected: exit 1 and a result file naming the problem (CI always gets JSON to read).
        val dir = Files.createTempDirectory("smoke").toFile()
        assertEquals(1, SmokeTest.run(SmokeTest.Args(dir, File(dir, "no-lp"), 10)))
        val obj = MiniJson.parse(File(dir, "smoke-result.json").readText()) as Map<*, *>
        assertEquals(false, obj["pass"])
        assertTrue((obj["error"] as String).contains("lp not found"))
        dir.deleteRecursively()
    }
}
