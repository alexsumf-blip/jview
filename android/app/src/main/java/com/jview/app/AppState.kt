package com.jview.app

import android.net.Uri
import org.json.JSONArray
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

/** Узел дерева на экране. */
class Item(val node: LongArray, val label: String, val hasKids: Boolean, val depth: Int) {
    var expanded = false
    var children: List<Item>? = null

    /** Смещение начала значения (для истории и закладок); -1 — диапазон. */
    val offset: Long get() = if (node.isNotEmpty() && node[0] == 0L && node.size >= 8) node[4] else -1L
}

/** Вкладка: снимок состояния документа. Состояние текущей вкладки живёт в полях AppState. */
class Tab {
    var handle = 0L
    var uri: Uri? = null
    var name = ""
    var encoding: String? = null
    var zipEntry: String? = null
    var watch = false
    var watchable = false
    var size = 0L
    var encodingName = ""
    var packed: String? = null
    var format = "JSON"
    var multi = false
    var error: String? = null
    var errorOffset = -1L
    /** Текст «Ошибки в файле»: что исправлено или где ошибка. */
    var fileErrors: String? = null
    /** Где первое исправление (в показанном тексте), -1 — не было. */
    var repairAt = -1L
    val roots = ArrayList<Item>()
    val visible = ArrayList<Item>()
    var selected: Item? = null
    val history = ArrayList<Long>()
    var historyPos = -1
    val marks = HashSet<Long>()
    var diffCount = -1
    var problemCount = -1
    var hitCount = 0
    var hitSelected = -1
    var hitsTitle = ""
    var hitsVisible = false
}

/**
 * Состояние, которое живёт столько же, сколько процесс:
 * переживает пересоздание экрана (например, смену темы).
 */
object AppState {
    /** Один фоновый поток: открытие, поиск и закрытие идут строго по очереди. */
    val exec = Executors.newSingleThreadExecutor()!!

    var handle = 0L
    var uri: Uri? = null
    var name = ""
    var encoding: String? = null
    /** Выбранный файл в ZIP-архиве. */
    var zipEntry: String? = null
    var busy = false
    /** Слежение за файлом (как tail -f). */
    var watch = false
    /** Файл можно проверять на изменения (не поток и не временная копия). */
    var watchable = false
    /** После открытия: -1 — обычное открытие, -2 — к концу, -3 — тихое обновление, иначе смещение узла для выделения. */
    var afterOpen = -1L
    /** Время начала открытия и раньше какого момента не переоткрывать автоматически. */
    var openStarted = 0L
    var reloadAfter = 0L
    /** Число отличий последнего сравнения (-1 — сравнения не было). */
    var diffCount = -1
    /** Число проблем последней проверки по схеме (-1 — проверки не было). */
    var problemCount = -1
    /** Диагностика последнего открытия (видна в «О программе»). */
    val diag = StringBuilder()
    fun diag(line: String) {
        if (diag.length > 4000) diag.setLength(0)
        diag.append(line).append('\n')
    }

    /** Имя для текста, полученного через «Поделиться». */
    var pendingTextName: String? = null

    var size = 0L
    var encodingName = ""
    /** "gzip" или "zip: имя" — если файл распакован из архива. */
    var packed: String? = null
    var format = "JSON"
    var multi = false
    var error: String? = null
    var errorOffset = -1L
    /** Текст «Ошибки в файле»: что исправлено или где ошибка. */
    var fileErrors: String? = null
    /** Где первое исправление (в показанном тексте), -1 — не было. */
    var repairAt = -1L

    val roots = ArrayList<Item>()
    val visible = ArrayList<Item>()
    var selected: Item? = null

    /** Идёт сохранение в файл; что и как сохранять (выбрано до системного диалога). */
    var saving = false
    /** Идёт загрузка по адресу. */
    var downloading = false
    /** Идёт проверка обновлений. */
    var updateRunning = false
    var saveNode: LongArray? = null
    var saveMode = 0

    var statsRunning = false

    /** Режим редактирования (по умолчанию выключен) и отмена правок: (адрес файла, обратная правка). */
    var editing = false
    val undo = ArrayList<Pair<String, ByteArray>>()

    /** История переходов (смещения узлов), как в браузере. */
    val history = ArrayList<Long>()
    var historyPos = -1

    fun visit(off: Long) {
        if (off < 0 || history.getOrNull(historyPos) == off) return
        while (history.size > historyPos + 1) history.removeAt(history.size - 1)
        history.add(off)
        if (history.size > 200) history.removeAt(0)
        historyPos = history.size - 1
    }

    fun clearHistory() {
        history.clear()
        historyPos = -1
    }

    /** Смещения узлов с закладками в открытом файле. */
    val marks = HashSet<Long>()

    var searchGen = 0
    var searchCancel: AtomicBoolean? = null
    var searchRunning = false
    var hitCount = 0
    var hitSelected = -1
    var hitsTitle = ""
    var hitsVisible = false
    var searchVisible = false
    /** Строка «Заменить на» в панели поиска. */
    var replaceVisible = false
    /** Результат замены, который ждёт выбора места сохранения. */
    var replaceTmp: java.io.File? = null

    fun parseItems(json: String, depth: Int): List<Item> {
        val a = JSONArray(json)
        val out = ArrayList<Item>(a.length())
        for (i in 0 until a.length()) {
            val o = a.getJSONObject(i)
            val n = o.getJSONArray("n")
            val node = LongArray(n.length()) { n.getLong(it) }
            out.add(Item(node, o.getString("l"), o.getBoolean("k"), depth))
        }
        return out
    }

    fun childrenOf(it: Item): List<Item> {
        it.children?.let { c -> return c }
        val c = if (handle != 0L) parseItems(Native.expand(handle, it.node), it.depth + 1) else emptyList()
        it.children = c
        return c
    }

    /** Добавить в список уже раскрытые потомки (рекурсивно). */
    private fun flatten(list: List<Item>, out: ArrayList<Item>) {
        for (c in list) {
            out.add(c)
            if (c.expanded) c.children?.let { flatten(it, out) }
        }
    }

    fun expandAt(pos: Int) {
        val it = visible.getOrNull(pos) ?: return
        if (!it.hasKids || it.expanded) return
        it.expanded = true
        val add = ArrayList<Item>()
        flatten(childrenOf(it), add)
        visible.addAll(pos + 1, add)
    }

    fun collapseAt(pos: Int) {
        val it = visible.getOrNull(pos) ?: return
        if (!it.expanded) return
        it.expanded = false
        var end = pos + 1
        while (end < visible.size && visible[end].depth > it.depth) end++
        visible.subList(pos + 1, end).clear()
    }

    /**
     * Свернуть всё и раскрыть дерево на `level` уровней (0 — только корни).
     * Раскрывает по уровням, пока видимых узлов не больше `limit`.
     * true — остановились из-за предела.
     */
    fun expandToLevel(level: Int, limit: Int): Boolean {
        fun collapse(list: List<Item>) {
            for (c in list) {
                c.expanded = false
                c.children?.let { collapse(it) }
            }
        }
        collapse(roots)
        var count = roots.size
        var layer: List<Item> = roots
        var truncated = false
        loop@ for (d in 0 until level) {
            val below = ArrayList<Item>()
            for (it in layer) {
                if (!it.hasKids) continue
                val kids = childrenOf(it)
                if (count + kids.size > limit) {
                    truncated = true
                    break@loop
                }
                it.expanded = true
                count += kids.size
                below.addAll(kids)
            }
            if (below.isEmpty()) break
            layer = below
        }
        visible.clear()
        flatten(roots, visible)
        return truncated
    }

    fun indexOf(item: Item): Int = visible.indexOfFirst { it === item }

    fun clearTree() {
        roots.clear()
        visible.clear()
        selected = null
    }

    // ---------------- вкладки ----------------

    val tabs = arrayListOf(Tab())
    var curTab = 0

    /** Сложить состояние текущего документа во вкладку. */
    fun stash() {
        val t = tabs[curTab]
        t.handle = handle; t.uri = uri; t.name = name; t.encoding = encoding; t.zipEntry = zipEntry
        t.watch = watch; t.watchable = watchable; t.size = size; t.encodingName = encodingName
        t.packed = packed; t.format = format; t.multi = multi; t.error = error; t.errorOffset = errorOffset
        t.fileErrors = fileErrors; t.repairAt = repairAt
        t.roots.clear(); t.roots.addAll(roots)
        t.visible.clear(); t.visible.addAll(visible)
        t.selected = selected
        t.history.clear(); t.history.addAll(history); t.historyPos = historyPos
        t.marks.clear(); t.marks.addAll(marks)
        t.diffCount = diffCount; t.problemCount = problemCount; t.hitCount = hitCount; t.hitSelected = hitSelected
        t.hitsTitle = hitsTitle; t.hitsVisible = hitsVisible
    }

    /** Сделать вкладку i текущей: развернуть её снимок в поля. */
    fun restore(i: Int) {
        curTab = i
        val t = tabs[i]
        handle = t.handle; uri = t.uri; name = t.name; encoding = t.encoding; zipEntry = t.zipEntry
        watch = t.watch; watchable = t.watchable; size = t.size; encodingName = t.encodingName
        packed = t.packed; format = t.format; multi = t.multi; error = t.error; errorOffset = t.errorOffset
        fileErrors = t.fileErrors; repairAt = t.repairAt
        clearTree()
        roots.addAll(t.roots); visible.addAll(t.visible); selected = t.selected
        history.clear(); history.addAll(t.history); historyPos = t.historyPos
        marks.clear(); marks.addAll(t.marks)
        diffCount = t.diffCount; problemCount = t.problemCount; hitCount = t.hitCount; hitSelected = t.hitSelected
        hitsTitle = t.hitsTitle; hitsVisible = t.hitsVisible
        // снимок больше не нужен (живое состояние — в полях)
        t.roots.clear(); t.visible.clear(); t.selected = null; t.history.clear(); t.marks.clear()
    }

    /** Пустой документ (новая вкладка). Дескриптор не закрывает. */
    fun resetDoc() {
        handle = 0L; uri = null; name = ""; encoding = null; zipEntry = null
        watch = false; watchable = false; size = 0L; encodingName = ""; packed = null
        format = "JSON"; multi = false; error = null; errorOffset = -1L; fileErrors = null; repairAt = -1L
        clearTree(); clearHistory(); marks.clear()
        diffCount = -1; problemCount = -1; hitCount = 0; hitSelected = -1; hitsTitle = ""; hitsVisible = false
    }

    /** Имя вкладки i для полосы вкладок. */
    fun tabName(i: Int): String = if (i == curTab) name else tabs[i].name

    fun tabUri(i: Int): Uri? = if (i == curTab) uri?.takeIf { handle != 0L } else tabs[i].uri?.takeIf { tabs[i].handle != 0L }
}
