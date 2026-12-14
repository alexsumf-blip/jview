package com.jview.app

import android.net.Uri
import org.json.JSONArray
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

/** Узел дерева на экране. */
class Item(val node: LongArray, val label: String, val hasKids: Boolean, val depth: Int) {
    var expanded = false
    var children: List<Item>? = null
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
    var format = "JSON"
    var multi = false
    var error: String? = null
    var errorOffset = -1L

    val roots = ArrayList<Item>()
    val visible = ArrayList<Item>()
    var selected: Item? = null

    var searchGen = 0
    var searchCancel: AtomicBoolean? = null
    var searchRunning = false
    var hitCount = 0
    var hitSelected = -1
    var hitsTitle = ""
    var hitsVisible = false
    var searchVisible = false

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

    fun indexOf(item: Item): Int = visible.indexOfFirst { it === item }

    fun clearTree() {
        roots.clear()
        visible.clear()
        selected = null
    }
}
