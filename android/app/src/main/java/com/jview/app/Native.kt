package com.jview.app

/** Колбэк прогресса из Rust. phase: 0 — проверка кодировки, 1 — перекодирование, 2 — индексация, 3 — поиск, 5 — сохранение. */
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
    /** zipEntry — какой файл открыть из ZIP (null — единственный подходящий).
     *  Если в ZIP несколько файлов, сообщение исключения: "\u0001ZIP\n" + имена через \n.
     *  Прогресс распаковки .gz/.zip приходит с phase = 8. */
    @JvmStatic external fun open(fd: Int, name: String, tempDir: String, encoding: String?, zipEntry: String?, listener: Progress?): Long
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
    @JvmStatic external fun value(h: Long, node: LongArray, maxBytes: Int, decodeUnicode: Boolean): String
    @JvmStatic external fun copyValue(h: Long, node: LongArray, maxBytes: Int): String?
    @JvmStatic external fun path(h: Long, node: LongArray): String
    @JvmStatic external fun describe(h: Long, node: LongArray): String
    @JvmStatic external fun key(h: Long, node: LongArray): String
    @JvmStatic external fun positions(h: Long, offset: Long): LongArray
    /** Позиции до последнего элемента (последняя строка NDJSON и т.п.). */
    @JvmStatic external fun endPositions(h: Long): LongArray
    /** Смещение узла, по нему узел находится снова после повторного открытия; -1 — нет. */
    @JvmStatic external fun nodeOffset(h: Long, node: LongArray): Long
    /** Изменился ли файл (fd — свежий дескриптор, не закрывается): 0 нет, 1 дописан, 2 перезаписан, 3 недоступен. */
    @JvmStatic external fun changed(h: Long, fd: Int): Int
    /** Сравнить документ h с файлом fd (отсоединённый). Прогресс: phase 0 — открытие, 1 — сравнение.
     *  Возвращает число отличий; исключение — ошибка или отмена. */
    @JvmStatic external fun diff(h: Long, fd: Int, name: String, tempDir: String, listener: Progress?): Int
    @JvmStatic external fun diffSummary(h: Long): String
    /** Проверить документ по схеме (fd — отсоединённый дескриптор файла схемы). Прогресс: phase 7.
     *  Возвращает число проблем; исключение — ошибка схемы или отмена. */
    @JvmStatic external fun validate(h: Long, fd: Int, listener: Progress?): Int
    @JvmStatic external fun validateSummary(h: Long): String
    @JvmStatic external fun makeSchema(h: Long, fd: Int, title: String, listener: Progress?)
    @JvmStatic external fun schemaName(name: String, xml: Boolean): String
    /** {"path","message","offset"} */
    @JvmStatic external fun problemRow(h: Long, i: Int): String
    /** {"sign","path","text","left"} */
    @JvmStatic external fun diffRow(h: Long, i: Int): String
    /** Полные значения в обоих файлах. */
    @JvmStatic external fun diffDetail(h: Long, i: Int, max: Int): String

    /** flags: 1 — regex, 2 — регистр, 4 — слово. scope: 0 — везде, 1 — ключи, 2 — значения, 3 — запрос JSONPath (JSON) / XPath (XML).
     *  Результат: 0 — готово, 1 — лимит, 2 — отменено. Ошибка запроса — RuntimeException. */
    @JvmStatic external fun search(h: Long, pattern: String, flags: Int, scope: Int, maxResults: Int, listener: Progress?): Int
    /** Поиск с заменой: документ с заменами пишется в fd (владение переходит к ядру).
     *  flags и scope — как у search. Число замен; -1 — отменено. Прогресс с phase = 10. */
    @JvmStatic external fun replaceAll(h: Long, pattern: String, flags: Int, scope: Int, replacement: String, fd: Int, listener: Progress?): Long
    /** Имя файла для загруженного по адресу: по пути, типу содержимого или самому содержимому. */
    @JvmStatic external fun fileNameForUrl(url: String, contentType: String?, head: ByteArray?): String
    /** Расширение по содержимому текста: ".json", ".xml", ".yaml", ".html". */
    @JvmStatic external fun extForContent(text: String): String
    @JvmStatic external fun hitCount(h: Long): Int
    @JvmStatic external fun hitOffset(h: Long, i: Int): Long
    @JvmStatic external fun hitRow(h: Long, i: Int): String

    /** Сохранить документ (node = null) или узел в fd (владение переходит к ядру).
     *  mode: 0 — с отступами, 1 — сжато, 2 — как в файле. Результат: 0 — готово, 1 — отменено.
     *  Прогресс приходит с phase = 5. Ошибка записи — RuntimeException. */
    @JvmStatic external fun export(h: Long, node: LongArray?, mode: Int, fd: Int, listener: Progress?): Int
    /** Имя файла по умолчанию для сохранения. */
    @JvmStatic external fun suggestedName(name: String, mode: Int, xml: Boolean): String

    /** Статистика по файлу (готовый текст); null — отменено. Прогресс с phase = 6. */
    @JvmStatic external fun stats(h: Long, listener: Progress?): String?

    /** Путь узла, значение которого начинается в offset (пустая строка — нет такого). */
    @JvmStatic external fun pathAt(h: Long, offset: Long): String

    /** Таблица для узла (null — весь документ NDJSON): число строк или -1. */
    @JvmStatic external fun tableOpen(h: Long, node: LongArray?): Long
    /** Заголовки колонок через \t. */
    @JvmStatic external fun tableColumns(h: Long): String
    /** Строки [first, first+n): ячейки через \t, строки через \n. */
    @JvmStatic external fun tableRows(h: Long, first: Long, n: Int, maxChars: Int): String
    @JvmStatic external fun tableRowOffset(h: Long, i: Long): Long
    /** CSV в fd (владение переходит к ядру). sep — код разделителя. 0 — готово, 1 — отменено. */
    @JvmStatic external fun tableCsv(h: Long, fd: Int, sep: Int, bom: Boolean, listener: Progress?): Int

    // правка
    @JvmStatic external fun editCheck(h: Long): String?
    @JvmStatic external fun editBegin(h: Long, node: LongArray): String
    @JvmStatic external fun editMake(h: Long, node: LongArray, op: Int, text: String, raw: Boolean): ByteArray?
    @JvmStatic external fun editWrite(h: Long, patch: ByteArray, fd: Int, listener: Progress?): ByteArray?
}
