package com.localpocket.shared

import com.localpocket.core.CoreText
import com.localpocket.shared.res.Res
import com.localpocket.shared.res.allStringResources
import org.jetbrains.compose.resources.getString

/**
 * The exported Apple strings at run time. Screens use `stringResource(Res.string.<key>)` (keys:
 * scripts/l10n_export_kotlin.py); [installCoreTranslations] makes [CoreText] (the lines the
 * core adapters word, and error messages) use the same translations for the current locale.
 */
object Strings {
    /** The Compose resource key for an Apple catalog key (its English source), or null. */
    fun keyFor(english: String, mac: Boolean = false): String? {
        val k = StringKeys.byEnglish[english] ?: return null
        return if (mac && k in StringKeys.macVariants) "${k}_mac" else k
    }

    /**
     * Loads every translated string for the current locale and installs it as [CoreText.translator]
     * (English source in, translated Apple-format string out). [mac]: prefer the Mac wording (Windows).
     * Call once at start and again after a language change.
     */
    suspend fun installCoreTranslations(mac: Boolean = false) {
        val all = Res.allStringResources
        val map = HashMap<String, String>(StringKeys.byEnglish.size)
        for (english in StringKeys.byEnglish.keys) {
            val res = all[keyFor(english, mac)] ?: continue
            map[english] = fromCompose(getString(res))
        }
        CoreText.translator = { map[it] ?: it }
    }

    /**
     * Compose positional placeholders back to the Apple ones [CoreText.format] reads: `%1$s` → `%1$@`
     * (`%1$d` is the same in both). A lone "%" (from Apple "%%") is kept; CoreText prints it as is.
     */
    fun fromCompose(s: String): String = s.replace(Regex("%(\\d+)\\\$s")) { "%" + it.groupValues[1] + "\$@" }
}
