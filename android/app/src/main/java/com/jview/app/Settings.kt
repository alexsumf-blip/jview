package com.jview.app

import android.content.Context
import android.content.res.Configuration
import android.content.res.Resources
import java.util.Locale

/**
 * Язык и тема приложения.
 * lang: "" — как в системе, "uk" / "ru" / "en".
 * theme: "auto" — как в системе, "light", "dark".
 */
object Settings {
    val LANGS = listOf("uk", "ru", "en")
    val LANG_NAMES = listOf("Українська", "Русский", "English")
    val THEMES = listOf("auto", "light", "dark")

    private fun prefs(c: Context) = c.getSharedPreferences("jview", Context.MODE_PRIVATE)

    fun lang(c: Context): String = prefs(c).getString("lang", "") ?: ""
    fun theme(c: Context): String = prefs(c).getString("theme", "auto") ?: "auto"

    fun setLang(c: Context, v: String) = prefs(c).edit().putString("lang", v).apply()
    fun setTheme(c: Context, v: String) = prefs(c).edit().putString("theme", v).apply()

    /** Раскодировать \uXXXX в просмотре объектов и массивов (по умолчанию — да). */
    fun decodeUnicode(c: Context): Boolean = prefs(c).getBoolean("decode_unicode", true)
    fun setDecodeUnicode(c: Context, v: Boolean) = prefs(c).edit().putBoolean("decode_unicode", v).apply()

    @Suppress("DEPRECATION")
    private fun systemLanguage(): String = Resources.getSystem().configuration.locale?.language ?: "en"

    /** Язык, на котором реально показывается интерфейс. */
    fun effectiveLang(c: Context): String {
        val l = lang(c)
        if (l in LANGS) return l
        val sys = systemLanguage()
        return when {
            sys.startsWith("uk") -> "uk"
            sys.startsWith("ru") || sys.startsWith("be") -> "ru"
            else -> "en"
        }
    }

    /** Контекст с выбранным языком и темой (вызывается из attachBaseContext). */
    fun wrap(base: Context): Context {
        val conf = Configuration(base.resources.configuration)
        val l = lang(base)
        if (l in LANGS) {
            val loc = Locale(l)
            Locale.setDefault(loc)
            conf.setLocale(loc)
        }
        val night = when (theme(base)) {
            "light" -> Configuration.UI_MODE_NIGHT_NO
            "dark" -> Configuration.UI_MODE_NIGHT_YES
            else -> null
        }
        if (night != null) {
            conf.uiMode = (conf.uiMode and Configuration.UI_MODE_NIGHT_MASK.inv()) or night
        }
        return base.createConfigurationContext(conf)
    }
}
