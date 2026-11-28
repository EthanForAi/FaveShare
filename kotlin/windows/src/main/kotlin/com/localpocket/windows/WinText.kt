package com.localpocket.windows

import com.localpocket.core.CoreText
import com.localpocket.shared.Strings
import java.util.Locale

/**
 * Words for the Windows app. The Mac wording is the source (generated string keys, Mac variants,
 * design §5.3); on top of it:
 * 1. Mac keyboard symbols become Windows shortcuts in every string ("⇧⌘N" → "Ctrl+Shift+N").
 * 2. Strings in [pcKeys] name *this* device: "Mac" becomes the language's word for PC.
 * 3. Windows-only strings live in `resources/strings/Windows.xcstrings` (the xcstrings format,
 *    translated into the 21 app languages with the same brief) and win over both.
 *
 * Screens call [t] / [f] with the English source, exactly like `String(localized:)` on the Mac.
 */
object WinText {
    /** Mac strings whose "Mac" means this computer. */
    val pcKeys: Set<String> = setOf(
        "**History stays on this Mac.** Star an item to keep it and send it to your %@.",
        "**History stays on this Mac.** Star an item to keep it in Favorites.",
        "**Not on Wi-Fi or Ethernet.** Sync starts again when this Mac is back on your network.",
        "Another device stopped syncing with this Mac. Favorites already saved here stay on this Mac.",
        "Changes wait on this Mac until you resume.",
        "Download paused. Free up %@ on this Mac.",
        "It leaves your Mac and your %@. You can restore it from Recently deleted for 30 days.",
        "Not enough space on this Mac. Free up %@ and it continues.",
        "Not on this Mac yet",
        "Not showing up? On the other device, enter this Mac's address:",
        "Only on this Mac",
        "Only on this Mac. History never syncs.",
        "Pick the Mac showing this code, then type the group password.",
        "Storage on this Mac",
        "Sync is off on this network, so other devices can't reach this Mac right now.",
        "Sync is paused or this Mac is off the network. It continues by itself.",
        "The password wasn't typed on this Mac, so it can't be shown. You can set a new one.",
        "This Mac",
        "This Mac was removed",
        "This Mac was removed from its sync group",
        "This Mac was removed from your sync group.",
        "This Mac's code",
        "This file isn't on this Mac yet.",
        "Open it, pick the Mac showing this code and type the group password.",
        "Whose device is this Mac?",
        "Add my device codes make this Mac yours, with all your favorites. Invite family codes make you a new person who sees Team collections.",
        "Copied on %@. Downloads to this Mac and is deleted later.",
        "Leave the group on this Mac?",
        "Open it on the same Wi-Fi. An iPhone can scan the QR code; otherwise pick the Mac showing this code.",
        "Others in the group see this Mac removed. Everything already on it stays. To come back, join again with a code or the group password.",
        "Scan it with the new iPhone, or on the new device pick this Mac and type the code. It gets all your favorites, including Only me ones. Never give it to someone else.",
        "Scan it with their iPhone, or on their device pick this Mac and type the code. They join as a new person and see only Team collections.",
        "This Mac left the group. Its favorites stay here.",
        "This Mac stops syncing and keeps its favorites. Your other devices stay in the group.",
        "With the password you join as a new person: you see only Team collections. To make this Mac one of your devices, use a code from your other device.",
        "Stop syncing this Mac",
        "Stop syncing this Mac?",
        "This Mac stopped syncing. Its favorites stay here.",
        "This Mac stops syncing with your other devices and your team, and keeps its favorites. Your other devices keep syncing with each other.",
        "This Mac stops syncing with your iPhones and with your team. Favorites already on it stay. To sync again, join with a code from one of your devices.",
        "This Mac leaves its current group first and stops syncing with %@. To link your own devices again, use Add my device.",
        "This Mac stops syncing with your iPhones and with your team. Favorites already on it stay. To sync again, join with a code from one of your devices or accept an invitation.",
        "%@ wants to add this Mac as one of its own devices",
        "**This Mac was removed from its group.** Favorites saved here stay on this Mac.",
        "This Mac is now linked with %@",
        "Sync your Mac and iPhone over your Wi-Fi",
        "Your favorites on your Mac and iPhone",
    )

    /** "Mac" → this language's PC word; inflected forms first. */
    private val pcWords: Map<String, List<Pair<String, String>>> = mapOf(
        "pl" to listOf("Macu" to "komputerze", "Maca" to "komputera", "Mac" to "komputer"),
        "tr" to listOf("Mac'ten" to "PC'den", "Mac'te" to "PC'de", "Mac'in" to "PC'nin", "Mac'i" to "PC'yi", "Mac'e" to "PC'ye", "Mac" to "PC"),
        "ru" to listOf("Mac" to "ПК"),
        "uk" to listOf("Mac" to "ПК"),
        "th" to listOf("Mac" to "พีซี"),
        "nl" to listOf("Mac" to "pc"),
        "zh-Hans" to listOf("Mac" to "电脑"),
        "zh-Hant" to listOf("Mac" to "電腦"),
    )

    /** The app language for [locale]: one of the 21 (en, ar, de, …, zh-Hans, zh-Hant). */
    fun language(locale: Locale = Locale.getDefault()): String {
        val l = locale.language
        return when {
            l == "zh" -> if (locale.script == "Hant" || locale.country in setOf("TW", "HK", "MO")) "zh-Hant" else "zh-Hans"
            l == "pt" -> "pt-BR"
            l == "in" -> "id"
            l in setOf("ar", "de", "es", "fr", "hi", "id", "it", "ja", "ko", "ms", "nl", "pl", "ru", "th", "tr", "uk", "vi") -> l
            else -> "en"
        }
    }

    private val shortcut = Regex("([⌃⌥⇧⌘]+)([A-Z0-9↩⌫]|Space)")

    /** Mac key symbols → Windows ("⇧⌘C" → "Ctrl+Shift+C", "⌘↩" → "Ctrl+Enter"). */
    fun windowsShortcuts(s: String): String {
        if (s.none { it in "⌃⌥⇧⌘" }) return s
        return shortcut.replace(s) { m ->
            val mods = m.groupValues[1]
            val key = when (val k = m.groupValues[2]) { "↩" -> "Enter"; "⌫" -> "Backspace"; else -> k }
            buildString {
                if ('⌘' in mods || '⌃' in mods) append("Ctrl+")
                if ('⌥' in mods) append("Alt+")
                if ('⇧' in mods) append("Shift+")
                append(key)
            }
        }
    }

    /** "Mac" (this device) → PC in [translated], for [english] keys in [pcKeys]. */
    fun pcWording(english: String, translated: String, lang: String): String {
        if (english !in pcKeys) return translated
        var s = translated
        for ((from, to) in pcWords[lang] ?: listOf("Mac" to "PC")) {
            s = s.replace(Regex("(?<![A-Za-z])" + Regex.escape(from) + "(?![A-Za-z])"), to)
        }
        return s
    }

    @Volatile private var windowsOnly: Map<String, String> = emptyMap()
    @Volatile var lang: String = "en"; private set

    /** Windows-only strings for [lang] from the bundled catalog (English source → text). */
    fun loadCatalog(lang: String): Map<String, String> {
        val json = WinText::class.java.getResourceAsStream("/strings/Windows.xcstrings")?.readBytes()?.toString(Charsets.UTF_8) ?: return emptyMap()
        return XcStrings.parse(json, lang)
    }

    /**
     * Installs the translator for [locale]: the exported Mac strings (Compose resources), adapted
     * for Windows, plus the Windows-only catalog. Call once at start.
     */
    suspend fun install(locale: Locale = Locale.getDefault()) {
        lang = language(locale)
        runCatching { Strings.installCoreTranslations(mac = true) }
        installAdapters()
        installNumberFormat()
    }

    /** Wraps the current translator with the Windows rules (tests call this without Compose resources). */
    fun installAdapters(language: String = lang) {
        lang = language
        windowsOnly = loadCatalog(language)
        val base = CoreText.translator
        val l = language
        CoreText.translator = { en -> windowsOnly[en] ?: windowsShortcuts(pcWording(en, base(en), l)) }
    }

    /** Byte sizes use the region's decimal separator ("1,5 MB" in Germany), like the Mac. */
    fun installNumberFormat(format: Locale = Locale.getDefault(Locale.Category.FORMAT)) {
        CoreText.decimalSeparator = java.text.DecimalFormatSymbols.getInstance(format).decimalSeparator
    }

    fun t(english: String): String = CoreText.l(english)
    fun f(english: String, vararg args: Any): String = CoreText.f(english, *args)
}

/** `t("Copy")` — the Windows wording of a Mac/English source string. */
fun t(english: String): String = WinText.t(english)
fun f(english: String, vararg args: Any): String = WinText.f(english, *args)

/** Just enough JSON to read an `.xcstrings` catalog. */
object XcStrings {
    /** English source → translation for [lang] (the source itself for "en" or a missing translation). */
    fun parse(json: String, lang: String): Map<String, String> {
        @Suppress("UNCHECKED_CAST")
        val root = Json(json).value() as? Map<String, Any?> ?: return emptyMap()
        @Suppress("UNCHECKED_CAST")
        val strings = root["strings"] as? Map<String, Any?> ?: return emptyMap()
        val out = HashMap<String, String>()
        for ((key, v) in strings) {
            @Suppress("UNCHECKED_CAST")
            val locs = (v as? Map<String, Any?>)?.get("localizations") as? Map<String, Any?>
            @Suppress("UNCHECKED_CAST")
            val unit = ((locs?.get(lang) as? Map<String, Any?>)?.get("stringUnit") as? Map<String, Any?>)?.get("value") as? String
            out[key] = unit ?: key
        }
        return out
    }

    /** Every language present for each key (tests: all 21 languages translated). */
    fun languages(json: String): Map<String, Set<String>> {
        @Suppress("UNCHECKED_CAST")
        val strings = (Json(json).value() as Map<String, Any?>)["strings"] as Map<String, Any?>
        @Suppress("UNCHECKED_CAST")
        return strings.mapValues { (_, v) -> ((v as Map<String, Any?>)["localizations"] as? Map<String, Any?>)?.keys ?: emptySet() }
    }

    private class Json(private val s: String) {
        private var i = 0
        fun value(): Any? {
            ws()
            return when (s[i]) {
                '{' -> obj()
                '[' -> arr()
                '"' -> str()
                't' -> { i += 4; true }
                'f' -> { i += 5; false }
                'n' -> { i += 4; null }
                else -> num()
            }
        }
        private fun ws() { while (i < s.length && s[i].isWhitespace()) i++ }
        private fun obj(): Map<String, Any?> {
            val m = LinkedHashMap<String, Any?>(); i++; ws()
            if (s[i] == '}') { i++; return m }
            while (true) {
                ws(); val k = str(); ws(); i++ /* : */
                m[k] = value(); ws()
                if (s[i++] == '}') return m
            }
        }
        private fun arr(): List<Any?> {
            val l = ArrayList<Any?>(); i++; ws()
            if (s[i] == ']') { i++; return l }
            while (true) { l.add(value()); ws(); if (s[i++] == ']') return l }
        }
        private fun str(): String {
            val b = StringBuilder(); i++
            while (s[i] != '"') {
                val c = s[i++]
                if (c == '\\') {
                    when (val e = s[i++]) {
                        'n' -> b.append('\n'); 't' -> b.append('\t'); 'r' -> b.append('\r'); 'b' -> b.append('\b'); 'f' -> b.append('\u000c')
                        'u' -> { b.append(s.substring(i, i + 4).toInt(16).toChar()); i += 4 }
                        else -> b.append(e)
                    }
                } else b.append(c)
            }
            i++
            return b.toString()
        }
        private fun num(): Number {
            val st = i
            while (i < s.length && (s[i].isDigit() || s[i] in "+-.eE")) i++
            return s.substring(st, i).toDouble()
        }
    }
}
