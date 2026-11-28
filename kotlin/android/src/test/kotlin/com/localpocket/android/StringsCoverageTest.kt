package com.localpocket.android

import com.localpocket.android.l10n.AndroidStrings
import com.localpocket.shared.StringKeys
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class StringsCoverageTest {
    private val src = File("src/main/kotlin")

    @Test fun everyScreenKeyIsTranslated() {
        // Case: every literal passed to t("…") / tf("…") in the app sources.
        // Expected: each key exists in the exported iPhone catalog or the Android catalog (so it is translated in all 21 languages).
        val keys = HashSet<String>()
        val re = Regex("""\bt[f]?\("((?:[^"\\]|\\.)*)"""")
        src.walkTopDown().filter { it.extension == "kt" && it.name != "AndroidStrings.kt" }.forEach { f ->
            re.findAll(f.readText()).forEach { keys.add(it.groupValues[1].replace("\\\"", "\"").replace("\\$", "$")) }
        }
        val android = AndroidStrings.byLanguage["en"]!!.keys
        val missing = keys.filter { it !in StringKeys.byEnglish && it !in android }.sorted()
        assertEquals("keys without translations: $missing", emptyList<String>(), missing)
        assertTrue(keys.size > 200)
    }

    @Test fun androidCatalogHasAllLanguages() {
        // Case: the Android catalog.
        // Expected: 21 languages, each with every key of English.
        val en = AndroidStrings.byLanguage["en"]!!.keys
        assertEquals(21, AndroidStrings.byLanguage.size)
        for ((lang, m) in AndroidStrings.byLanguage) assertEquals("missing in $lang", en, m.keys)
    }
}
