package com.localpocket.android.platform

import android.app.LocaleManager
import android.content.Context
import android.os.Build
import android.os.LocaleList
import java.util.Locale

/**
 * Settings › Language: follow the system or one of the 21 app languages, for FaveShare only.
 * Android 13+: the system per-app language (LocaleManager); older: a saved choice applied at start.
 */
object LanguagePrefs {
    /** Apple tags in the iPhone's order; "" = Follow system. */
    val choices = listOf("", "en", "zh-Hans", "zh-Hant", "ja", "ko", "de", "es", "fr", "it", "nl", "pl", "pt-BR", "ru", "uk", "tr", "ar", "hi", "id", "ms", "th", "vi")

    fun nativeName(tag: String): String = when (tag) {
        "en" -> "English"; "zh-Hans" -> "简体中文"; "zh-Hant" -> "繁體中文"; "ja" -> "日本語"; "ko" -> "한국어"; "de" -> "Deutsch"
        "es" -> "Español"; "fr" -> "Français"; "it" -> "Italiano"; "nl" -> "Nederlands"; "pl" -> "Polski"; "pt-BR" -> "Português (Brasil)"
        "ru" -> "Русский"; "uk" -> "Українська"; "tr" -> "Türkçe"; "ar" -> "العربية"; "hi" -> "हिन्दी"; "id" -> "Bahasa Indonesia"
        "ms" -> "Bahasa Melayu"; "th" -> "ไทย"; "vi" -> "Tiếng Việt"; else -> tag
    }

    fun localeFor(tag: String): Locale = Locale.forLanguageTag(when (tag) { "zh-Hans" -> "zh-Hans-CN"; "zh-Hant" -> "zh-Hant-TW"; else -> tag })

    fun current(context: Context): String = context.getSharedPreferences("language", 0).getString("tag", "") ?: ""

    fun set(context: Context, tag: String) {
        context.getSharedPreferences("language", 0).edit().putString("tag", tag).apply()
        if (Build.VERSION.SDK_INT >= 33) {
            context.getSystemService(LocaleManager::class.java).applicationLocales =
                if (tag.isEmpty()) LocaleList.getEmptyLocaleList() else LocaleList(localeFor(tag))
        }
        apply(context)
    }

    fun effectiveLocale(context: Context): Locale = current(context).takeIf { it.isNotEmpty() }?.let(::localeFor) ?: Locale.getDefault()

    /** Pre-33: make the chosen locale the process default so resources and CoreText follow it. */
    fun apply(context: Context) {
        val tag = current(context)
        if (tag.isNotEmpty()) Locale.setDefault(localeFor(tag))
    }
}
