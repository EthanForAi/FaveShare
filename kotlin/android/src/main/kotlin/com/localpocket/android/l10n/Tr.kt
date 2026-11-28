package com.localpocket.android.l10n

import com.localpocket.core.CoreText
import java.util.Locale

/**
 * Words on screen. Keys are the iPhone app's English source strings (so Android shows the same
 * words); [AndroidStrings] overrides the iPhone-specific ones ("this iPhone" → "this phone") and
 * adds the Android-only strings, in all 21 languages.
 */
object Tr {
    /** Apple language tag for a locale: zh-Hans / zh-Hant / pt-BR / plain language. */
    fun appleTag(locale: Locale): String = when (locale.language) {
        "zh" -> if (locale.script == "Hant" || locale.country in setOf("TW", "HK", "MO")) "zh-Hant" else "zh-Hans"
        "pt" -> "pt-BR"
        "in" -> "id"
        else -> locale.language
    }

    /** Installs the Android overrides on top of the translator `Strings.installCoreTranslations` set. */
    fun install(locale: Locale = Locale.getDefault()) {
        val base = CoreText.translator
        val en = AndroidStrings.byLanguage["en"].orEmpty()
        val mine = AndroidStrings.byLanguage[appleTag(locale)] ?: en
        CoreText.translator = { key -> mine[key] ?: en[key] ?: base(key) }
        installNumberFormat()
    }

    /** Byte sizes use the region's decimal separator ("1,5 MB" in Germany), like the iPhone. */
    fun installNumberFormat(format: Locale = Locale.getDefault(Locale.Category.FORMAT)) {
        CoreText.decimalSeparator = java.text.DecimalFormatSymbols.getInstance(format).decimalSeparator
    }
}

/** Translated text for an iPhone catalog key (or an Android-only key). */
fun t(key: String): String = CoreText.l(key)

/** Translated and formatted (Apple placeholders %@ / %lld). */
fun tf(key: String, vararg args: Any): String = CoreText.f(key, *args)
