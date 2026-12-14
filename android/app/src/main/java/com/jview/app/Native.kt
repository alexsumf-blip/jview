package com.jview.app

/** Колбэк прогресса из Rust. phase: 0 — проверка кодировки, 1 — перекодирование, 2 — индексация, 3 — поиск. */
fun interface Progress {
    /** Вернуть false, чтобы отменить операцию. */
    fun onProgress(phase: Int, done: Long, total: Long): Boolean
}

/**
 * Функции ядра на Rust (libjview_jni.so).
 * Узел дерева — LongArray (см. android/rust/src/lib.rs), списки узлов — JSON.
 */
object Native {
    init {
        System.loadLibrary("jview_jni")
    }

    /** Открыть документ; fd переходит во владение ядра. Ошибка — RuntimeException. */
    @JvmStatic external fun open(fd: Int, name: String, tempDir: String, encoding: String?, listener: Progress?): Long
    @JvmStatic external fun close(h: Long)
    @JvmStatic external fun info(h: Long): String
    @JvmStatic external fun encodings(): String
    /** Язык сообщений ядра: "uk", "ru" или "en". */
    @JvmStatic external fun setLanguage(code: String)

    /** Версия ядра (совпадает с версией релиза). */
    @JvmStatic external fun version(): String

    @JvmStatic external fun top(h: Long): String
    /** Какой узел верхнего уровня раскрыть сразу (-1 — никакой). */
    @JvmStatic external fun mainRoot(h: Long): Int
    @JvmStatic external fun expand(h: Long, node: LongArray): String
    @JvmStatic external fun value(h: Long, node: LongArray, maxBytes: Int): String
    @JvmStatic external fun copyValue(h: Long, node: LongArray, maxBytes: Int): String?
    @JvmStatic external fun path(h: Long, node: LongArray): String
    @JvmStatic external fun describe(h: Long, node: LongArray): String
    @JvmStatic external fun key(h: Long, node: LongArray): String
    @JvmStatic external fun positions(h: Long, offset: Long): LongArray
    /** Сравнить документ h с файлом fd (отсоединённый). Прогресс: phase 0 — открытие, 1 — сравнение.
     *  Возвращает число отличий; исключение — ошибка или отмена. */
    @JvmStatic external fun diff(h: Long, fd: Int, name: String, tempDir: String, listener: Progress?): Int
    @JvmStatic external fun diffSummary(h: Long): String
    /** {"sign","path","text","left"} */
    @JvmStatic external fun diffRow(h: Long, i: Int): String
    /** Полные значения в обоих файлах. */
    @JvmStatic external fun diffDetail(h: Long, i: Int, max: Int): String

    /** flags: 1 — regex, 2 — регистр, 4 — слово. scope: 0 — везде, 1 — ключи, 2 — значения.
     *  Результат: 0 — готово, 1 — лимит, 2 — отменено. Ошибка запроса — RuntimeException. */
    @JvmStatic external fun search(h: Long, pattern: String, flags: Int, scope: Int, maxResults: Int, listener: Progress?): Int
    @JvmStatic external fun hitCount(h: Long): Int
    @JvmStatic external fun hitOffset(h: Long, i: Int): Long
    @JvmStatic external fun hitRow(h: Long, i: Int): String
}
