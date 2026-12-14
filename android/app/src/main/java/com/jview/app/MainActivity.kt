package com.jview.app

import android.app.Activity
import android.app.AlertDialog
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.graphics.Typeface
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import android.view.KeyEvent
import android.view.LayoutInflater
import android.view.Menu
import android.view.MenuItem
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.ArrayAdapter
import android.widget.BaseAdapter
import android.widget.Button
import android.widget.CheckBox
import android.widget.EditText
import android.widget.ListView
import android.widget.ProgressBar
import android.widget.ScrollView
import android.widget.Spinner
import android.widget.TextView
import android.widget.Toast
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.atomic.AtomicBoolean
import com.jview.app.AppState as S

class MainActivity : Activity() {

    companion object {
        private const val REQ_OPEN = 1
        private const val MAX_HITS = 1_000_000
        private const val VALUE_MAX = 256 * 1024
        private const val COPY_MAX = 512 * 1024
        private const val MAX_RECENT = 10

        /** Текущий экран — фоновые задачи обращаются к нему через это поле. */
        var current: MainActivity? = null
    }

    private val ui = Handler(Looper.getMainLooper())

    private lateinit var progress: ProgressBar
    private lateinit var status: TextView
    private lateinit var tree: ListView
    private lateinit var empty: View
    private lateinit var recentList: ListView
    private lateinit var recentTitle: TextView
    private lateinit var searchBar: View
    private lateinit var searchEdit: EditText
    private lateinit var chkCase: CheckBox
    private lateinit var chkWord: CheckBox
    private lateinit var chkRegex: CheckBox
    private lateinit var scope: Spinner
    private lateinit var hitsPanel: View
    private lateinit var hitsTitle: TextView
    private lateinit var hits: ListView
    private lateinit var btnStop: Button

    // Отладочный сценарий (только debug-сборка): используется для автоматических скриншотов.
    private var pendingSearch: String? = null
    private var pendingScope = 0
    private var pendingShowValue = false

    private val treeAdapter by lazy { TreeAdapter() }
    private val hitsAdapter by lazy { HitsAdapter() }

    // ---------------- жизненный цикл ----------------

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        current = this
        setContentView(R.layout.activity_main)

        progress = findViewById(R.id.progress)
        status = findViewById(R.id.status)
        tree = findViewById(R.id.tree)
        empty = findViewById(R.id.empty)
        recentList = findViewById(R.id.recent)
        findViewById<TextView>(R.id.version).text = "JView ${appVersion()}"
        recentTitle = findViewById(R.id.recent_title)
        searchBar = findViewById(R.id.search_bar)
        searchEdit = findViewById(R.id.search_edit)
        chkCase = findViewById(R.id.chk_case)
        chkWord = findViewById(R.id.chk_word)
        chkRegex = findViewById(R.id.chk_regex)
        scope = findViewById(R.id.scope)
        hitsPanel = findViewById(R.id.hits_panel)
        hitsTitle = findViewById(R.id.hits_title)
        hits = findViewById(R.id.hits)
        btnStop = findViewById(R.id.btn_stop)

        tree.adapter = treeAdapter
        tree.setOnItemClickListener { _, _, pos, _ -> onTreeClick(pos) }
        tree.setOnItemLongClickListener { _, _, pos, _ ->
            select(pos)
            S.visible.getOrNull(pos)?.let { showValue(it) }
            true
        }

        hits.adapter = hitsAdapter
        hits.setOnItemClickListener { _, _, pos, _ -> openHit(pos) }

        scope.adapter = ArrayAdapter(this, android.R.layout.simple_spinner_dropdown_item, arrayOf("Везде", "Ключи", "Значения"))

        findViewById<Button>(R.id.btn_open).setOnClickListener { pickFile() }
        findViewById<Button>(R.id.btn_find).setOnClickListener { startSearch() }
        findViewById<Button>(R.id.btn_prev).setOnClickListener { stepHit(-1) }
        findViewById<Button>(R.id.btn_next).setOnClickListener { stepHit(1) }
        findViewById<Button>(R.id.btn_close_hits).setOnClickListener { closeSearch() }
        btnStop.setOnClickListener { cancelSearch() }
        searchEdit.setOnEditorActionListener { _, actionId, ev ->
            if (actionId == EditorInfo.IME_ACTION_SEARCH ||
                (ev != null && ev.keyCode == KeyEvent.KEYCODE_ENTER && ev.action == KeyEvent.ACTION_DOWN)
            ) {
                startSearch()
                true
            } else false
        }
        recentList.setOnItemClickListener { _, _, pos, _ ->
            loadRecent().getOrNull(pos)?.let { (u, _) -> openUri(Uri.parse(u)) }
        }

        refreshAll()
        if (savedInstanceState == null) handleIntent(intent)
    }

    override fun onDestroy() {
        if (current === this) current = null
        super.onDestroy()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleIntent(intent)
    }

    @Suppress("DEPRECATION")
    private fun handleIntent(i: Intent?) {
        if (i == null) return
        if (i.action == Intent.ACTION_VIEW || i.action == Intent.ACTION_SEND) {
            S.diag.setLength(0)
            S.diag("Запрос: ${i.action?.substringAfterLast('.')}, тип: ${i.type}, флаги: 0x${Integer.toHexString(i.flags)}")
            S.diag("data: ${describeUri(i.data)}")
            @Suppress("DEPRECATION")
            val st: Uri? = i.getParcelableExtra(Intent.EXTRA_STREAM)
            if (st != null) S.diag("stream: ${describeUri(st)}")
            i.getCharSequenceExtra(Intent.EXTRA_TEXT)?.let { S.diag("text: ${it.length} симв.") }
        }
        if (handleDebugExtras(i)) return
        when (i.action) {
            Intent.ACTION_VIEW -> i.data?.let { openUri(it) } ?: toast("Приложение не передало файл")
            Intent.ACTION_SEND -> {
                val stream: Uri? = i.getParcelableExtra(Intent.EXTRA_STREAM)
                val text = i.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString()
                when {
                    stream != null -> openUri(stream)
                    !text.isNullOrBlank() -> openText(text, i.getStringExtra(Intent.EXTRA_SUBJECT))
                    else -> toast("Приложение не передало ни файла, ни текста")
                }
            }
        }
    }

    /**
     * adb shell am start -n com.jview.app/.MainActivity --es open_file /path --es search текст --ei scope 2 --ez show_value true
     * Работает только в отладочной сборке.
     */
    private fun handleDebugExtras(i: Intent): Boolean {
        if (applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE == 0) return false
        val path = i.getStringExtra("open_file") ?: return false
        pendingSearch = i.getStringExtra("search")
        pendingScope = i.getIntExtra("scope", 0)
        pendingShowValue = i.getBooleanExtra("show_value", false)
        openUri(Uri.fromFile(java.io.File(path)))
        return true
    }

    private fun runPendingScenario() {
        val q = pendingSearch ?: return
        pendingSearch = null
        S.searchVisible = true
        searchEdit.setText(q)
        scope.setSelection(pendingScope)
        refreshAll()
        startSearch()
    }

    @Deprecated("Activity API")
    override fun onBackPressed() {
        if (S.searchVisible || S.hitsVisible) {
            closeSearch()
            return
        }
        @Suppress("DEPRECATION")
        super.onBackPressed()
    }

    // ---------------- меню ----------------

    override fun onCreateOptionsMenu(menu: Menu): Boolean {
        menuInflater.inflate(R.menu.main, menu)
        return true
    }

    override fun onOptionsItemSelected(item: MenuItem): Boolean {
        when (item.itemId) {
            R.id.action_search -> toggleSearchBar()
            R.id.action_open -> pickFile()
            R.id.action_recent -> showRecentDialog()
            R.id.action_encoding -> chooseEncoding()
            R.id.action_copy_path -> S.selected?.let { copy(Native.path(S.handle, it.node), "Путь скопирован") }
            R.id.action_collapse -> collapseAll()
            R.id.action_goto_error -> gotoError()
            R.id.action_about -> about()
            else -> return super.onOptionsItemSelected(item)
        }
        return true
    }

    // ---------------- открытие ----------------

    private fun pickFile() {
        val i = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = "*/*"
        }
        try {
            @Suppress("DEPRECATION")
            startActivityForResult(i, REQ_OPEN)
        } catch (e: Exception) {
            toast("Не найден выбор файлов: ${e.message}")
        }
    }

    @Deprecated("Activity API")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        @Suppress("DEPRECATION")
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode == REQ_OPEN && resultCode == RESULT_OK) {
            val uri = data?.data ?: return
            try {
                contentResolver.takePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION)
            } catch (_: Exception) {
            }
            openUri(uri)
        }
    }

    private fun displayName(uri: Uri): String {
        try {
            contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
                if (c.moveToFirst()) {
                    val n = c.getString(0)
                    if (!n.isNullOrEmpty()) return n
                }
            }
        } catch (_: Exception) {
        }
        return uri.lastPathSegment ?: "файл"
    }

    private fun openUri(uri: Uri, encoding: String? = S.encoding) {
        if (S.busy) {
            toast("Подождите, идёт открытие")
            return
        }
        val name = S.pendingTextName?.also { S.pendingTextName = null } ?: displayName(uri)
        val pfd = try {
            contentResolver.openFileDescriptor(uri, "r")
        } catch (e: Exception) {
            toast("Не удалось открыть: ${e.message}")
            removeRecent(uri)
            null
        } ?: return
        // statSize < 0 — это поток (так часто отдают файлы мессенджеры и почта)
        val isStream = pfd.statSize < 0
        S.diag("Открытие: $name, размер по дескриптору: ${pfd.statSize}${if (pfd.statSize < 0) " (поток)" else ""}")
        // временные копии (поток, текст) в «Недавние» не попадают
        val remember = !isStream && !(uri.scheme == "file" && (uri.path ?: "").startsWith(cacheDir.absolutePath))

        closeDocument()
        S.busy = true
        S.uri = uri
        S.name = name
        title = name
        status.text = "Открытие $name…"
        showProgress(0)
        refreshAll()
        val temp = cacheDir.absolutePath
        S.exec.execute {
            try {
                val fd = if (isStream) copyToCache(pfd) else pfd.detachFd()
                S.diag("Дескриптор передан ядру: $fd")
                val h = Native.open(fd, name, temp, encoding, Progress { ph, d, t ->
                    ui.post { current?.onOpenProgress(ph, d, t) }
                    true
                })
                ui.post { onOpened(h, if (remember) uri else null, name) }
            } catch (e: Throwable) {
                S.diag("Ошибка: $e")
                ui.post {
                    S.busy = false
                    current?.onOpenFailed(name, e.message ?: e.toString())
                }
            }
        }
    }

    /** Копирует поток во временный файл (в фоне) и возвращает его дескриптор. */
    private fun copyToCache(pfd: ParcelFileDescriptor): Int {
        val dir = java.io.File(cacheDir, "incoming").apply { mkdirs() }
        dir.listFiles()?.forEach { it.delete() } // старая копия больше не нужна (открытый файл останется доступен)
        val tmp = java.io.File(dir, "file-${System.currentTimeMillis()}")
        ParcelFileDescriptor.AutoCloseInputStream(pfd).use { input ->
            tmp.outputStream().use { out ->
                val buf = ByteArray(1 shl 20)
                var total = 0L
                var lastShown = 0L
                while (true) {
                    val n = input.read(buf)
                    if (n < 0) break
                    out.write(buf, 0, n)
                    total += n
                    if (total - lastShown >= (8L shl 20)) {
                        lastShown = total
                        val t = total
                        ui.post { current?.onOpenProgress(4, t, 0) }
                    }
                }
            }
        }
        S.diag("Скопировано из потока: ${tmp.length()} байт")
        return ParcelFileDescriptor.open(tmp, ParcelFileDescriptor.MODE_READ_ONLY).detachFd()
    }

    /** «Поделиться» текстом (JSON прислали сообщением): сохраняем во временный файл и открываем. */
    private fun openText(text: String, subject: String?) {
        val dir = java.io.File(cacheDir, "incoming").apply { mkdirs() }
        val f = java.io.File(dir, "text-${System.currentTimeMillis()}.json")
        f.writeText(text)
        S.pendingTextName = subject?.takeIf { it.isNotBlank() } ?: "Текст из «Поделиться»"
        openUri(Uri.fromFile(f))
    }

    private fun onOpenProgress(phase: Int, done: Long, total: Long) {
        if (phase == 4) {
            progress.visibility = View.VISIBLE
            status.text = "Получение файла… ${humanSize(done)}"
            return
        }
        val what = when (phase) {
            0 -> "Проверка кодировки"
            1 -> "Перекодирование"
            else -> "Индексация"
        }
        val pm = if (total > 0) (done * 1000 / total).toInt() else 0
        showProgress(pm)
        status.text = "$what… ${pm / 10}%"
    }

    private fun onOpenFailed(name: String, msg: String) {
        hideProgress()
        status.text = "Не удалось открыть $name"
        AlertDialog.Builder(this).setTitle("Не удалось открыть").setMessage("$name\n\n$msg").setPositiveButton("OK", null).show()
        refreshAll()
    }

    private fun onOpened(h: Long, uri: Uri?, name: String) {
        S.busy = false
        S.handle = h
        val info = JSONObject(Native.info(h))
        S.size = info.optLong("size")
        S.encodingName = info.optString("encoding")
        S.multi = info.optBoolean("multi")
        S.error = if (info.isNull("error")) null else info.optString("error")
        S.errorOffset = info.optLong("errorOffset", -1)
        S.clearTree()
        S.roots.addAll(S.parseItems(Native.top(h), 0))
        S.diag("Ядро: размер ${S.size}, кодировка ${S.encodingName}, значений верхнего уровня ${S.roots.size}, ошибка: ${S.error ?: "нет"}")
        S.diag("Экран: ${if (current == null) "НЕТ активного экрана" else "есть"}")
        S.visible.addAll(S.roots)
        if (uri != null) addRecent(uri, name)
        val a = current ?: return
        a.hideProgress()
        if (S.roots.size == 1 && S.roots[0].hasKids) {
            S.expandAt(0)
        }
        if (S.visible.isNotEmpty()) a.select(0)
        if (S.roots.isEmpty()) {
            AlertDialog.Builder(a).setTitle(name)
                .setMessage(if (S.size == 0L) "Файл пустой — в нём нет данных." else "В файле не найдено ни одного значения JSON.")
                .setPositiveButton("OK", null).show()
        }
        S.error?.let { a.toast("Файл повреждён: $it. Показано до места ошибки.") }
        a.refreshAll()
        a.runPendingScenario()
    }

    private fun closeDocument() {
        cancelSearch()
        val old = S.handle
        S.handle = 0
        S.clearTree()
        S.hitCount = 0
        S.hitSelected = -1
        S.hitsVisible = false
        hitsAdapter.clearCache()
        if (old != 0L) S.exec.execute { Native.close(old) }
    }

    // ---------------- дерево ----------------

    private fun onTreeClick(pos: Int) {
        val it = S.visible.getOrNull(pos) ?: return
        select(pos)
        if (it.hasKids) {
            if (it.expanded) S.collapseAt(pos) else S.expandAt(pos)
            treeAdapter.notifyDataSetChanged()
        } else {
            showValue(it)
        }
    }

    fun select(pos: Int) {
        val it = S.visible.getOrNull(pos) ?: return
        S.selected = it
        updateStatus()
        treeAdapter.notifyDataSetChanged()
    }

    private fun updateStatus() {
        val sel = S.selected
        status.text = when {
            S.handle == 0L -> if (S.busy) status.text else "Откройте JSON-файл"
            sel != null -> "${Native.path(S.handle, sel.node)} · ${Native.describe(S.handle, sel.node)}"
            else -> fileSummary()
        }
    }

    private fun fileSummary(): String {
        val sb = StringBuilder("${S.name} · ${humanSize(S.size)} · ${S.encodingName}")
        if (S.multi) sb.append(" · ${S.roots.size} строк")
        return sb.toString()
    }

    private fun collapseAll() {
        for (r in S.roots) collapseRec(r)
        S.visible.clear()
        S.visible.addAll(S.roots)
        treeAdapter.notifyDataSetChanged()
    }

    private fun collapseRec(it: Item) {
        it.expanded = false
        it.children?.forEach { c -> collapseRec(c) }
    }

    /** Раскрыть дерево до смещения и выделить узел. */
    private fun reveal(offset: Long) {
        if (S.handle == 0L || offset < 0) return
        val pos = Native.positions(S.handle, offset)
        var list: List<Item> = S.roots
        var target: Item? = null
        for ((k, p) in pos.withIndex()) {
            val it = list.getOrNull(p.toInt()) ?: break
            target = it
            if (k < pos.size - 1) {
                if (!it.expanded) {
                    val idx = S.indexOf(it)
                    if (idx >= 0) S.expandAt(idx) else {
                        S.childrenOf(it)
                        it.expanded = true
                    }
                }
                list = S.childrenOf(it)
            }
        }
        val t = target ?: return
        val idx = S.indexOf(t)
        treeAdapter.notifyDataSetChanged()
        if (idx >= 0) {
            select(idx)
            tree.setSelection(maxOf(0, idx - 3))
        }
    }

    private fun gotoError() {
        if (S.errorOffset < 0) {
            toast("В файле нет ошибок")
            return
        }
        reveal(maxOf(0, S.errorOffset - 1))
        AlertDialog.Builder(this).setTitle("Ошибка в файле").setMessage("Позиция ${S.errorOffset}: ${S.error}").setPositiveButton("OK", null).show()
    }

    // ---------------- значение ----------------

    private fun showValue(it: Item) {
        if (S.handle == 0L) return
        val h = S.handle
        val path = Native.path(h, it.node)
        val text = Native.value(h, it.node, VALUE_MAX)
        val pad = (12 * resources.displayMetrics.density).toInt()
        val tv = TextView(this).apply {
            this.text = text
            setTextIsSelectable(true)
            typeface = Typeface.MONOSPACE
            textSize = 13f
            setPadding(pad, pad, pad, pad)
        }
        val sv = ScrollView(this).apply { addView(tv) }
        AlertDialog.Builder(this)
            .setTitle(path)
            .setView(sv)
            .setPositiveButton("Копировать") { _, _ -> copyValue(it) }
            .setNeutralButton("Путь") { _, _ -> copy(path, "Путь скопирован") }
            .setNegativeButton("Закрыть", null)
            .show()
    }

    private fun copyValue(it: Item) {
        val v = Native.copyValue(S.handle, it.node, COPY_MAX)
        if (v == null) toast("Значение слишком большое для буфера обмена") else copy(v, "Значение скопировано")
    }

    private fun copy(text: String, msg: String) {
        val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        cm.setPrimaryClip(ClipData.newPlainText("JView", text))
        toast(msg)
    }

    // ---------------- поиск ----------------

    private fun toggleSearchBar() {
        S.searchVisible = !S.searchVisible
        refreshAll()
        if (S.searchVisible) {
            searchEdit.requestFocus()
            val imm = getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
            imm.showSoftInput(searchEdit, InputMethodManager.SHOW_IMPLICIT)
        } else hideKeyboard()
    }

    private fun hideKeyboard() {
        val imm = getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
        imm.hideSoftInputFromWindow(searchEdit.windowToken, 0)
    }

    private fun startSearch() {
        if (S.handle == 0L) {
            toast("Сначала откройте файл")
            return
        }
        val pattern = searchEdit.text.toString()
        if (pattern.isEmpty()) return
        hideKeyboard()
        cancelSearch()
        var flags = 0
        if (chkRegex.isChecked) flags = flags or 1
        if (chkCase.isChecked) flags = flags or 2
        if (chkWord.isChecked) flags = flags or 4
        val sc = scope.selectedItemPosition
        val cancel = AtomicBoolean(false)
        val gen = ++S.searchGen
        val h = S.handle
        S.searchCancel = cancel
        S.searchRunning = true
        S.hitCount = 0
        S.hitSelected = -1
        S.hitsVisible = true
        S.hitsTitle = "Поиск…"
        hitsAdapter.clearCache()
        showProgress(0)
        refreshAll()
        S.exec.execute {
            var res = 2
            var err: String? = null
            try {
                res = Native.search(h, pattern, flags, sc, MAX_HITS, Progress { _, d, t ->
                    ui.post { if (gen == S.searchGen) current?.onSearchProgress(h, d, t) }
                    !cancel.get()
                })
            } catch (e: Throwable) {
                err = e.message ?: e.toString()
            }
            ui.post { if (gen == S.searchGen) current?.onSearchDone(h, res, err) }
        }
    }

    private fun onSearchProgress(h: Long, done: Long, total: Long) {
        if (h != S.handle) return
        S.hitCount = Native.hitCount(h)
        val pct = if (total > 0) done * 100 / total else 0
        S.hitsTitle = "Поиск… $pct% · найдено ${S.hitCount}"
        showProgress(if (total > 0) (done * 1000 / total).toInt() else 0)
        refreshHits()
    }

    private fun onSearchDone(h: Long, res: Int, err: String?) {
        S.searchRunning = false
        S.searchCancel = null
        hideProgress()
        if (h != S.handle) return
        S.hitCount = Native.hitCount(h)
        S.hitsTitle = when {
            err != null -> "Ошибка запроса"
            res == 1 -> "Найдено: первые ${S.hitCount}"
            res == 2 -> "Остановлено, найдено ${S.hitCount}"
            else -> "Найдено: ${S.hitCount}"
        }
        if (err != null) {
            AlertDialog.Builder(this).setTitle("Ошибка в запросе").setMessage(err).setPositiveButton("OK", null).show()
        }
        refreshHits()
        if (S.hitCount > 0 && S.hitSelected < 0) openHit(0)
        if (pendingShowValue) {
            pendingShowValue = false
            // показываем запись, в которой найдено совпадение (родительский узел)
            val sel = S.selected
            val idx = if (sel != null) S.indexOf(sel) else -1
            var p = idx - 1
            while (p >= 0 && sel != null && S.visible[p].depth >= sel.depth) p--
            (if (p >= 0) S.visible[p] else sel)?.let { showValue(it) }
        }
    }

    private fun cancelSearch() {
        S.searchCancel?.set(true)
        S.searchCancel = null
    }

    private fun closeSearch() {
        cancelSearch()
        S.searchGen++
        S.searchRunning = false
        S.searchVisible = false
        S.hitsVisible = false
        hideKeyboard()
        hideProgress()
        refreshAll()
    }

    private fun openHit(i: Int) {
        if (i < 0 || i >= S.hitCount) return
        S.hitSelected = i
        hitsAdapter.notifyDataSetChanged()
        hits.setSelection(maxOf(0, i - 1))
        reveal(Native.hitOffset(S.handle, i))
    }

    private fun stepHit(delta: Int) {
        if (S.hitCount == 0) return
        val next = if (S.hitSelected < 0) 0 else ((S.hitSelected + delta) % S.hitCount + S.hitCount) % S.hitCount
        openHit(next)
    }

    // ---------------- кодировка, недавние, о программе ----------------

    private fun chooseEncoding() {
        val labels = listOf("Автоопределение") + Native.encodings().split("\n")
        val cur = S.encoding?.let { labels.indexOf(it) } ?: 0
        AlertDialog.Builder(this)
            .setTitle("Кодировка")
            .setSingleChoiceItems(labels.toTypedArray(), cur) { d, which ->
                d.dismiss()
                S.encoding = if (which == 0) null else labels[which]
                S.uri?.let { openUri(it) }
            }
            .setNegativeButton("Отмена", null)
            .show()
    }

    private fun loadRecent(): List<Pair<String, String>> {
        val s = getSharedPreferences("jview", MODE_PRIVATE).getString("recent", "[]") ?: "[]"
        return try {
            val a = JSONArray(s)
            (0 until a.length()).map { val o = a.getJSONObject(it); o.getString("u") to o.getString("n") }
        } catch (_: Exception) {
            emptyList()
        }
    }

    private fun saveRecent(list: List<Pair<String, String>>) {
        val a = JSONArray()
        for ((u, n) in list.take(MAX_RECENT)) a.put(JSONObject().put("u", u).put("n", n))
        getSharedPreferences("jview", MODE_PRIVATE).edit().putString("recent", a.toString()).apply()
    }

    private fun addRecent(uri: Uri, name: String) {
        val u = uri.toString()
        saveRecent(listOf(u to name) + loadRecent().filter { it.first != u })
    }

    private fun removeRecent(uri: Uri) {
        val u = uri.toString()
        saveRecent(loadRecent().filter { it.first != u })
        refreshAll()
    }

    private fun showRecentDialog() {
        val list = loadRecent()
        if (list.isEmpty()) {
            toast("Недавних файлов нет")
            return
        }
        AlertDialog.Builder(this)
            .setTitle("Недавние файлы")
            .setItems(list.map { it.second }.toTypedArray()) { _, i -> openUri(Uri.parse(list[i].first)) }
            .setNegativeButton("Отмена", null)
            .show()
    }

    private fun describeUri(u: Uri?): String {
        if (u == null) return "нет"
        val path = u.path ?: ""
        return "${u.scheme}://${u.authority ?: ""}/…${path.takeLast(40)}"
    }

    private fun about() {
        AlertDialog.Builder(this)
            .setTitle("JView ${appVersion()}")
            .setMessage(
                "Просмотрщик огромных JSON-файлов.\n\n" +
                    "• Нажатие на узел — раскрыть/свернуть, на значение — показать целиком.\n" +
                    "• Долгое нажатие — значение, копирование, путь.\n" +
                    "• Поиск: кнопка «Поиск» вверху.\n" +
                    "• Файлы можно открывать из файлового менеджера («Открыть с помощью») и через «Поделиться».\n\n" +
                    "Версия приложения: ${appVersion()}\nВерсия ядра: ${Native.version()}\n\n" +
                    "https://github.com/alexsumf-blip/jview" +
                    (if (S.diag.isNotEmpty()) "\n\nДиагностика последнего открытия:\n${S.diag}" else "")
            )
            .setPositiveButton("OK", null)
            .setNeutralButton("Копировать") { _, _ -> copy("JView ${appVersion()}\n${S.diag}", "Скопировано") }
            .show()
    }

    // ---------------- отрисовка ----------------

    private fun refreshAll() {
        val hasDoc = S.handle != 0L
        tree.visibility = if (hasDoc) View.VISIBLE else View.GONE
        empty.visibility = if (hasDoc || S.busy) View.GONE else View.VISIBLE
        searchBar.visibility = if (S.searchVisible) View.VISIBLE else View.GONE
        hitsPanel.visibility = if (S.hitsVisible) View.VISIBLE else View.GONE
        btnStop.visibility = if (S.searchRunning) View.VISIBLE else View.GONE
        hitsTitle.text = S.hitsTitle
        if (hasDoc) title = S.name else if (!S.busy) title = "JView"

        val recent = loadRecent()
        recentList.adapter = ArrayAdapter(this, android.R.layout.simple_list_item_1, recent.map { it.second })
        recentTitle.visibility = if (recent.isEmpty()) View.GONE else View.VISIBLE

        if (S.busy) showProgress(progress.progress) else if (!S.searchRunning) hideProgress()
        updateStatus()
        treeAdapter.notifyDataSetChanged()
        hitsAdapter.notifyDataSetChanged()
    }

    private fun refreshHits() {
        hitsTitle.text = S.hitsTitle
        btnStop.visibility = if (S.searchRunning) View.VISIBLE else View.GONE
        hitsAdapter.notifyDataSetChanged()
    }

    private fun showProgress(permille: Int) {
        progress.visibility = View.VISIBLE
        progress.progress = permille
    }

    private fun hideProgress() {
        progress.visibility = View.GONE
    }

    /** Версия из сведений о пакете (то же, что видно в настройках Android). */
    private fun appVersion(): String = try {
        packageManager.getPackageInfo(packageName, 0).versionName ?: Native.version()
    } catch (_: Exception) {
        Native.version()
    }

    private fun toast(s: String) = Toast.makeText(this, s, Toast.LENGTH_SHORT).show()

    @Suppress("DEPRECATION")
    private fun colorOf(id: Int): Int = resources.getColor(id)

    private fun humanSize(n: Long): String = when {
        n >= 1L shl 30 -> String.format("%.2f ГБ", n / 1073741824.0)
        n >= 1L shl 20 -> String.format("%.1f МБ", n / 1048576.0)
        n >= 1L shl 10 -> String.format("%.1f КБ", n / 1024.0)
        else -> "$n Б"
    }

    // ---------------- адаптеры ----------------

    private inner class TreeAdapter : BaseAdapter() {
        private val indent = 16 * resources.displayMetrics.density

        override fun getCount() = S.visible.size
        override fun getItem(position: Int): Any = S.visible[position]
        override fun getItemId(position: Int) = position.toLong()

        override fun getView(position: Int, convertView: View?, parent: ViewGroup): View {
            val v = convertView ?: LayoutInflater.from(parent.context).inflate(R.layout.item_node, parent, false)
            val it = S.visible[position]
            val arrow = v.findViewById<TextView>(R.id.arrow)
            val label = v.findViewById<TextView>(R.id.label)
            arrow.text = if (!it.hasKids) "" else if (it.expanded) "▾" else "▸"
            label.text = it.label
            v.setPaddingRelative((it.depth * indent).toInt(), 0, v.paddingEnd, 0)
            v.setBackgroundColor(if (it === S.selected) colorOf(R.color.selection) else 0)
            return v
        }
    }

    private inner class HitsAdapter : BaseAdapter() {
        private val cache = HashMap<Int, Pair<String, String>>()

        fun clearCache() = cache.clear()

        override fun getCount() = S.hitCount
        override fun getItem(position: Int): Any = position
        override fun getItemId(position: Int) = position.toLong()

        override fun getView(position: Int, convertView: View?, parent: ViewGroup): View {
            val v = convertView ?: LayoutInflater.from(parent.context).inflate(R.layout.item_hit, parent, false)
            val row = cache.getOrPut(position) {
                if (cache.size > 5000) cache.clear()
                val s = if (S.handle != 0L) Native.hitRow(S.handle, position) else ""
                val tab = s.indexOf('\t')
                if (tab >= 0) s.substring(0, tab) to s.substring(tab + 1) else s to ""
            }
            v.findViewById<TextView>(R.id.hit_path).text = row.first
            v.findViewById<TextView>(R.id.hit_value).text = row.second
            v.setBackgroundColor(if (position == S.hitSelected) colorOf(R.color.hit_selection) else 0)
            return v
        }
    }
}
