package com.localpocket.shared

import com.localpocket.core.CoreText
import com.localpocket.core.DeliveryCode
import com.localpocket.shared.res.Res
import com.localpocket.shared.res.allStringResources
import kotlinx.coroutines.runBlocking
import org.jetbrains.compose.resources.getString
import java.util.Locale
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class StringsTest {
    @Test
    fun keysAreStableSnakeCase() {
        // Case: look up keys for short strings, a placeholder string, a long string and the Mac variant set.
        // Expected: "up_to_date", "nearby_sending_x_changes", a cut key with a 6-hex suffix, and every
        // key a valid identifier made of a-z, 0-9 and "_".
        assertEquals("up_to_date", Strings.keyFor("Up to date"))
        assertEquals("nearby_sending_x_changes", Strings.keyFor("Nearby · sending %lld changes"))
        val long = Strings.keyFor("That code didn't match. On your other device, open Devices, tap Add my device and type the code it shows.")!!
        assertTrue(Regex("[a-z0-9_]{1,40}_[0-9a-f]{6}").matches(long), long)
        assertTrue(StringKeys.byEnglish.values.all { Regex("[a-z][a-z0-9_]*").matches(it) })
        assertEquals(StringKeys.byEnglish.size, StringKeys.byEnglish.values.toSet().size)
    }

    @Test
    fun everyKeyHasAResource() {
        // Case: compare StringKeys with the generated Res.allStringResources.
        // Expected: every key (and every <key>_mac variant) is a resource.
        val res = Res.allStringResources.keys
        val missing = StringKeys.byEnglish.values.filter { it !in res } + StringKeys.macVariants.map { "${it}_mac" }.filter { it !in res }
        assertEquals(emptyList(), missing)
    }

    @Test
    fun placeholdersConvertBack() {
        // Case: Compose "%1$s" / "%2$d" strings converted back for CoreText.
        // Expected: "%1$@" and "%2$d"; formatting with CoreText fills them.
        assertEquals("Free up %1\$@ now, %2\$d left", Strings.fromCompose("Free up %1\$s now, %2\$d left"))
        assertEquals("Free up 5 MB now, 3 left", CoreText.format(Strings.fromCompose("Free up %1\$s now, %2\$d left"), "5 MB", 3))
    }

    @Test
    fun germanTranslationsReachCoreText() = runBlocking {
        // Case: JVM locale German; read a resource; install the core translations; then English again.
        // Expected: "Auf dem neuesten Stand" from Res and from CoreText.delivery(UP_TO_DATE); the
        // placeholder line "In der Nähe · 3 Änderungen werden gesendet"; English after restoring.
        val old = Locale.getDefault()
        val oldTr = CoreText.translator
        try {
            Locale.setDefault(Locale.GERMAN)
            assertEquals("Auf dem neuesten Stand", getString(Res.allStringResources.getValue("up_to_date")))
            Strings.installCoreTranslations()
            assertEquals("Auf dem neuesten Stand", CoreText.delivery(DeliveryCode.UP_TO_DATE))
            assertEquals("In der Nähe · 3 Änderungen werden gesendet", CoreText.member(com.localpocket.core.MemberStatusCode.SENDING, true, 3))
        } finally {
            Locale.setDefault(old)
            CoreText.translator = oldTr
        }
        assertEquals("Up to date", CoreText.delivery(DeliveryCode.UP_TO_DATE))
    }
}
