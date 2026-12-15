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
import android.widget.LinearLayout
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
        /** Последний выпуск на GitHub и страница программы. */
        private const val UPDATE_API = "https://api.github.com/repos/alexsumf-blip/jview/releases/latest"
        private const val UPDATE_PAGE = "https://diy-app.org/jview"
        private const val REQ_OPEN = 1
        private const val REQ_DIFF = 7
        private const val REQ_SCHEMA = 8
        private const val REQ_MAKE_SCHEMA = 9
        private const val REQ_SAVE = 2
        private const val REQ_CSV = 3
        private const val REQ_REPLACE_SAVE = 10
        private const val MAX_HITS = 1_000_000
        /** Сколько узлов может быть видно после «развернуть до уровня». */
        private const val LEVEL_NODE_LIMIT = 50_000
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
    private lateinit var tabsScroll: View
    private lateinit var tabsBar: LinearLayout
    private lateinit var searchBar: View
    private lateinit var replaceRow: View
    private lateinit var replaceEdit: EditText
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

    override fun attachBaseContext(newBase: Context) {
        super.attachBaseContext(Settings.wrap(newBase))
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        current = this
        try {
            Native.setLanguage(Settings.effectiveLang(this))
        } catch (_: Throwable) {
            // ядро не загрузилось — ошибку покажем при открытии файла
        }
        setContentView(R.layout.activity_main)

        progress = findViewById(R.id.progress)
        status = findViewById(R.id.status)
        tree = findViewById(R.id.tree)
        empty = findViewById(R.id.empty)
        recentList = findViewById(R.id.recent)
        findViewById<TextView>(R.id.version).text = "JView ${appVersion()}"
        recentTitle = findViewById(R.id.recent_title)
        tabsScroll = findViewById(R.id.tabs_scroll)
        tabsBar = findViewById(R.id.tabs_bar)
        searchBar = findViewById(R.id.search_bar)
        replaceRow = findViewById(R.id.replace_row)
        replaceEdit = findViewById(R.id.replace_edit)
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
            S.visible.getOrNull(pos)?.let { S.visit(it.offset) }
            S.visible.getOrNull(pos)?.let { if (S.editing) showEdit(it) else showValue(it) }
            true
        }

        hits.adapter = hitsAdapter
        hits.setOnItemClickListener { _, _, pos, _ -> openHit(pos) }

        scope.adapter = ArrayAdapter(this, android.R.layout.simple_spinner_dropdown_item, arrayOf(getString(R.string.scope_all), getString(R.string.scope_keys), getString(R.string.scope_values), getString(R.string.scope_query)))
        scope.onItemSelectedListener = object : android.widget.AdapterView.OnItemSelectedListener {
            override fun onItemSelected(p: android.widget.AdapterView<*>?, v: View?, pos: Int, id: Long) = updateSearchHint()
            override fun onNothingSelected(p: android.widget.AdapterView<*>?) {}
        }

        findViewById<Button>(R.id.btn_open).setOnClickListener { pickFile() }
        findViewById<Button>(R.id.btn_find).setOnClickListener { startSearch() }
        findViewById<Button>(R.id.btn_replace).setOnClickListener { startReplace() }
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
            loadRecent().getOrNull(pos)?.let { (u, _) -> openInTab(Uri.parse(u)) }
        }
        recentList.setOnItemLongClickListener { _, _, pos, _ ->
            loadRecent().getOrNull(pos)?.let { (u, n) ->
                AlertDialog.Builder(this).setTitle(n)
                    .setItems(arrayOf(getString(R.string.open_file), getString(R.string.remove_from_recent))) { _, w ->
                        if (w == 0) openInTab(Uri.parse(u)) else removeRecent(Uri.parse(u))
                    }
                    .setNegativeButton(R.string.cancel, null).show()
            }
            true
        }

        setupDragAndDrop()
        refreshAll()
        if (savedInstanceState == null) handleIntent(intent)
        if (savedInstanceState == null && Settings.checkUpdates(this) && Settings.updateDay(this) != today()) checkUpdates(false)
    }

    override fun onDestroy() {
        if (current === this) current = null
        super.onDestroy()
    }

    // ---------------- слежение за файлом ----------------

    private val watchTick = object : Runnable {
        override fun run() {
            checkWatch()
            ui.postDelayed(this, 2000)
        }
    }

    override fun onResume() {
        super.onResume()
        ui.postDelayed(watchTick, 2000)
    }

    override fun onPause() {
        ui.removeCallbacks(watchTick)
        super.onPause()
    }

    /** Раз в 2 с при включённом слежении: если файл изменился, открыть заново. */
    private fun checkWatch() {
        if (!S.watch || S.busy || S.searchRunning || S.handle == 0L || !S.watchable) return
        if (System.currentTimeMillis() < S.reloadAfter) return
        val uri = S.uri ?: return
        val ch = try {
            contentResolver.openFileDescriptor(uri, "r")?.use { Native.changed(S.handle, it.fd) } ?: 3
        } catch (_: Exception) {
            3
        }
        when (ch) {
            1 -> reload(true)
            2 -> reload(false)
        }
    }

    /** Открыть файл заново: выделить тот же узел или (toEnd) последний элемент. */
    private fun reload(toEnd: Boolean) {
        val uri = S.uri ?: return
        if (S.busy) return
        S.afterOpen = when {
            toEnd -> -2L
            // -3: тихое обновление без восстановления выделения
            else -> S.selected?.let { Native.nodeOffset(S.handle, it.node) }?.takeIf { it >= 0 } ?: -3L
        }
        openUri(uri)
        if (!S.busy) S.afterOpen = -1L // открыть не удалось сразу (файл исчез)
    }

    private fun revealEnd() {
        if (S.handle == 0L) return
        revealPositions(Native.endPositions(S.handle))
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
            S.diag("Intent: ${i.action?.substringAfterLast('.')}, type: ${i.type}, flags: 0x${Integer.toHexString(i.flags)}")
            S.diag("data: ${describeUri(i.data)}")
            @Suppress("DEPRECATION")
            val st: Uri? = i.getParcelableExtra(Intent.EXTRA_STREAM)
            if (st != null) S.diag("stream: ${describeUri(st)}")
            i.getCharSequenceExtra(Intent.EXTRA_TEXT)?.let { S.diag("text: ${it.length} chars") }
        }
        if (handleDebugExtras(i)) return
        when (i.action) {
            Intent.ACTION_VIEW -> i.data?.let { openInTab(it) } ?: toast(getString(R.string.no_file_passed))
            Intent.ACTION_SEND -> {
                val stream: Uri? = i.getParcelableExtra(Intent.EXTRA_STREAM)
                val text = i.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString()
                when {
                    stream != null -> openInTab(stream)
                    !text.isNullOrBlank() -> openText(text, i.getStringExtra(Intent.EXTRA_SUBJECT))
                    else -> toast(getString(R.string.nothing_shared))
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
        openInTab(Uri.fromFile(java.io.File(path)))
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
        menu.findItem(R.id.action_watch)?.isChecked = S.watch
        menu.findItem(R.id.action_decode_unicode)?.isChecked = Settings.decodeUnicode(this)
        menu.findItem(R.id.action_updates_auto)?.isChecked = Settings.checkUpdates(this)
        menu.findItem(R.id.action_edit_mode)?.isChecked = S.editing
        return true
    }

    override fun onOptionsItemSelected(item: MenuItem): Boolean {
        when (item.itemId) {
            R.id.action_search -> {
                if (S.searchVisible && S.replaceVisible) {
                    S.replaceVisible = false
                    refreshAll()
                } else toggleSearchBar()
            }
            R.id.action_open_url -> askUrl()
            R.id.action_paste -> pasteClipboard()
            R.id.action_replace -> {
                S.replaceVisible = true
                if (!S.searchVisible) toggleSearchBar() else refreshAll()
            }
            R.id.action_diff -> if (S.diffCount > 0) showDiffs() else pickDiffFile()
            R.id.action_make_schema -> pickSchemaTarget()
            R.id.action_validate -> if (S.problemCount > 0) showProblems() else pickSchema()
            R.id.action_open -> pickFile()
            R.id.action_new_tab -> newTab()
            R.id.action_close_tab -> closeTab(S.curTab)
            R.id.action_recent -> showRecentDialog()
            R.id.action_encoding -> chooseEncoding()
            R.id.action_save -> chooseSave(null)
            R.id.action_save_node -> S.selected?.let { chooseSave(it.node) } ?: toast(getString(R.string.select_node_first))
            R.id.action_share -> chooseShare()
            R.id.action_stats -> showStats()
            R.id.action_bookmark -> toggleBookmark()
            R.id.action_bookmarks -> showBookmarks()
            R.id.action_back -> goHistory(-1)
            R.id.action_forward -> goHistory(1)
            R.id.action_table -> showTable()
            R.id.action_copy_path -> S.selected?.let { copy(Native.path(S.handle, it.node), getString(R.string.path_copied)) }
            R.id.action_collapse -> collapseAll()
            R.id.action_expand_level -> chooseLevel()
            R.id.action_watch -> {
                S.watch = !S.watch
                item.isChecked = S.watch
                if (S.watch) {
                    if (!S.watchable && S.handle != 0L) toast(getString(R.string.watch_unavailable))
                    else revealEnd()
                }
            }
            R.id.action_goto_error -> gotoError()
            R.id.action_language -> chooseLanguage()
            R.id.action_theme -> chooseTheme()
            R.id.action_decode_unicode -> {
                val on = !Settings.decodeUnicode(this)
                Settings.setDecodeUnicode(this, on)
                item.isChecked = on
            }
            R.id.action_edit_mode -> toggleEditing(item)
            R.id.action_undo_edit -> undoEdit()
            R.id.action_help -> showHelp()
            R.id.action_about -> about()
            R.id.action_updates -> checkUpdates(true)
            R.id.action_updates_auto -> {
                val on = !Settings.checkUpdates(this)
                Settings.setCheckUpdates(this, on)
                item.isChecked = on
            }
            else -> return super.onOptionsItemSelected(item)
        }
        return true
    }

    // ---------------- открытие ----------------

    private fun pickFile() {
        val i = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = "*/*"
            // право записи — для режима редактирования
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION or Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION)
        }
        try {
            @Suppress("DEPRECATION")
            startActivityForResult(i, REQ_OPEN)
        } catch (e: Exception) {
            toast(getString(R.string.no_file_picker, e.message ?: ""))
        }
    }

    @Deprecated("Activity API")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        @Suppress("DEPRECATION")
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode == REQ_MAKE_SCHEMA && resultCode == RESULT_OK) {
            data?.data?.let { makeSchemaTo(it) }
            return
        }
        if (requestCode == REQ_SCHEMA && resultCode == RESULT_OK) {
            data?.data?.let { validateWith(it) }
            return
        }
        if (requestCode == REQ_DIFF && resultCode == RESULT_OK) {
            data?.data?.let { compareWith(it) }
            return
        }
        if (requestCode == REQ_SAVE) {
            val uri = data?.data
            if (resultCode == RESULT_OK && uri != null) saveTo(uri)
            return
        }
        if (requestCode == REQ_REPLACE_SAVE) {
            val uri = data?.data
            val tmp = S.replaceTmp
            S.replaceTmp = null
            if (resultCode == RESULT_OK && uri != null && tmp != null) saveReplaced(tmp, uri) else tmp?.delete()
            return
        }
        if (requestCode == REQ_CSV) {
            val uri = data?.data
            if (resultCode == RESULT_OK && uri != null) writeCsv(uri)
            return
        }
        if (requestCode == REQ_OPEN && resultCode == RESULT_OK) {
            val uri = data?.data ?: return
            // запись нужна для режима редактирования; если её не дали — только чтение
            try {
                contentResolver.takePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION)
            } catch (_: Exception) {
                try {
                    contentResolver.takePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION)
                } catch (_: Exception) {
                }
            }
            openInTab(uri)
        }
    }

    // ---------------- сравнение ----------------

    private fun pickDiffFile() {
        if (S.handle == 0L) {
            toast(getString(R.string.diff_open_first))
            return
        }
        val i = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = "*/*"
        }
        try {
            @Suppress("DEPRECATION")
            startActivityForResult(i, REQ_DIFF)
        } catch (e: Exception) {
            toast(getString(R.string.no_file_picker, e.message ?: ""))
        }
    }

    private fun compareWith(uri: Uri) {
        if (S.busy || S.handle == 0L) return
        val name = displayName(uri)
        val pfd = try {
            contentResolver.openFileDescriptor(uri, "r")
        } catch (e: Exception) {
            toast(getString(R.string.cannot_open_msg, e.message ?: ""))
            null
        } ?: return
        val h = S.handle
        S.busy = true
        status.text = getString(R.string.diff_running, 0)
        showProgress(0)
        val temp = cacheDir.absolutePath
        S.exec.execute {
            try {
                val fd = if (pfd.statSize < 0) copyToCache(pfd) else pfd.detachFd()
                val n = Native.diff(h, fd, name, temp, Progress { ph, d, t ->
                    val pm = (if (t > 0) d * 500 / t else 0).toInt() + if (ph == 1) 500 else 0
                    ui.post { current?.let { it.showProgress(pm); it.status.text = it.getString(R.string.diff_running, pm / 10) } }
                    true
                })
                ui.post {
                    S.busy = false
                    S.diffCount = n
                    current?.let {
                        it.hideProgress()
                        it.status.text = "$name: ${Native.diffSummary(h)}"
                        if (n == 0) it.toast(it.getString(R.string.diff_same))
                        else it.showDiffs()
                    }
                }
            } catch (e: Throwable) {
                ui.post {
                    S.busy = false
                    current?.let {
                        it.hideProgress()
                        it.refreshAll()
                        AlertDialog.Builder(it).setTitle(R.string.menu_diff)
                            .setMessage("$name\n\n${e.message ?: e}").setPositiveButton(R.string.ok, null).show()
                    }
                }
            }
        }
    }

    // ---------------- проверка по схеме ----------------

    private fun pickSchema() {
        if (S.handle == 0L) {
            toast(getString(R.string.diff_open_first))
            return
        }
        val i = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = "*/*"
        }
        try {
            @Suppress("DEPRECATION")
            startActivityForResult(i, REQ_SCHEMA)
        } catch (e: Exception) {
            toast(getString(R.string.no_file_picker, e.message ?: ""))
        }
    }

    private fun validateWith(uri: Uri) {
        if (S.busy || S.handle == 0L) return
        val name = displayName(uri)
        val pfd = try {
            contentResolver.openFileDescriptor(uri, "r")
        } catch (e: Exception) {
            toast(getString(R.string.cannot_open_msg, e.message ?: ""))
            null
        } ?: return
        val h = S.handle
        S.busy = true
        status.text = getString(R.string.validate_running, 0)
        showProgress(0)
        S.exec.execute {
            try {
                val n = Native.validate(h, pfd.detachFd(), Progress { _, d, t ->
                    val pm = (if (t > 0) minOf(d, t) * 1000 / t else 0).toInt()
                    ui.post { current?.let { it.showProgress(pm); it.status.text = it.getString(R.string.validate_running, pm / 10) } }
                    true
                })
                ui.post {
                    S.busy = false
                    S.problemCount = n
                    current?.let {
                        it.hideProgress()
                        it.status.text = "$name: ${Native.validateSummary(h)}"
                        if (n == 0) it.toast(Native.validateSummary(h))
                        else it.showProblems()
                    }
                }
            } catch (e: Throwable) {
                ui.post {
                    S.busy = false
                    current?.let {
                        it.hideProgress()
                        it.refreshAll()
                        AlertDialog.Builder(it).setTitle(R.string.menu_validate)
                            .setMessage("$name\n\n${e.message ?: e}").setPositiveButton(R.string.ok, null).show()
                    }
                }
            }
        }
    }

    // ---------------- создание схемы по файлу ----------------

    private fun pickSchemaTarget() {
        if (S.handle == 0L) {
            toast(getString(R.string.open_first))
            return
        }
        val xml = S.format == "XML"
        val i = Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = if (xml) "text/xml" else "application/json"
            putExtra(Intent.EXTRA_TITLE, Native.schemaName(S.name, xml))
        }
        try {
            @Suppress("DEPRECATION")
            startActivityForResult(i, REQ_MAKE_SCHEMA)
        } catch (e: Exception) {
            toast(getString(R.string.no_file_picker, e.message ?: ""))
        }
    }

    /** JSON Schema или XSD по всем данным файла — в выбранный файл, затем предложить проверку по ней. */
    private fun makeSchemaTo(uri: Uri) {
        if (S.busy || S.handle == 0L) return
        val pfd = try {
            contentResolver.openFileDescriptor(uri, "wt")
        } catch (_: Exception) {
            null
        } ?: try {
            contentResolver.openFileDescriptor(uri, "w")
        } catch (e: Exception) {
            toast(getString(R.string.save_failed, e.message ?: ""))
            null
        } ?: return
        val h = S.handle
        val title = S.name
        val outName = displayName(uri)
        S.busy = true
        status.text = getString(R.string.schema_running, 0)
        showProgress(0)
        S.exec.execute {
            var err: String? = null
            try {
                Native.makeSchema(h, pfd.detachFd(), title, Progress { _, d, t ->
                    val pm = (if (t > 0) minOf(d, t) * 1000 / t else 0).toInt()
                    ui.post { current?.let { it.showProgress(pm); it.status.text = it.getString(R.string.schema_running, pm / 10) } }
                    true
                })
            } catch (e: Throwable) {
                err = e.message ?: e.toString()
            }
            ui.post {
                S.busy = false
                current?.let { a ->
                    a.hideProgress()
                    a.refreshAll()
                    if (err != null) {
                        AlertDialog.Builder(a).setTitle(R.string.menu_make_schema)
                            .setMessage(err).setPositiveButton(R.string.ok, null).show()
                    } else {
                        AlertDialog.Builder(a).setTitle(R.string.menu_make_schema)
                            .setMessage(a.getString(R.string.schema_saved, outName))
                            .setPositiveButton(R.string.validate_now) { _, _ -> a.validateWith(uri) }
                            .setNegativeButton(R.string.close, null).show()
                    }
                }
            }
        }
    }

    /** Список проблем; нажатие — перейти к узлу. */
    private fun showProblems() {
        val h = S.handle
        if (h == 0L || S.problemCount <= 0) return
        val rows = HashMap<Int, JSONObject>()
        fun row(i: Int) = rows.getOrPut(i) { JSONObject(Native.problemRow(h, i)) }
        val adapter = object : BaseAdapter() {
            override fun getCount() = S.problemCount
            override fun getItem(position: Int): Any = position
            override fun getItemId(position: Int) = position.toLong()
            override fun getView(position: Int, convertView: View?, parent: ViewGroup): View {
                val v = (convertView as? TextView) ?: TextView(this@MainActivity).apply {
                    setPadding(32, 16, 32, 16)
                    maxLines = 4
                }
                val r = row(position)
                v.text = "${r.optString("path")}\n${r.optString("message")}"
                return v
            }
        }
        AlertDialog.Builder(this)
            .setTitle(Native.validateSummary(h))
            .setAdapter(adapter) { _, i -> reveal(row(i).optLong("offset", -1)) }
            .setNeutralButton(R.string.validate_other) { _, _ -> pickSchema() }
            .setNegativeButton(R.string.cancel, null)
            .show()
    }

    /** Список отличий; нажатие — перейти к узлу и показать «было / стало». */
    private fun showDiffs() {
        val h = S.handle
        if (h == 0L || S.diffCount <= 0) return
        val rows = HashMap<Int, JSONObject>()
        fun row(i: Int) = rows.getOrPut(i) { JSONObject(Native.diffRow(h, i)) }
        val adapter = object : BaseAdapter() {
            override fun getCount() = S.diffCount
            override fun getItem(position: Int): Any = position
            override fun getItemId(position: Int) = position.toLong()
            override fun getView(position: Int, convertView: View?, parent: ViewGroup): View {
                val v = (convertView as? TextView) ?: TextView(this@MainActivity).apply {
                    setPadding(32, 16, 32, 16)
                    maxLines = 3
                }
                val r = row(position)
                v.text = "${r.optString("sign")} ${r.optString("path")}\n${r.optString("text")}"
                return v
            }
        }
        AlertDialog.Builder(this)
            .setTitle(Native.diffSummary(h))
            .setAdapter(adapter) { _, i ->
                reveal(row(i).optLong("left", -1))
                showDiffDetail(i)
            }
            .setNeutralButton(R.string.menu_diff_other) { _, _ -> pickDiffFile() }
            .setNegativeButton(R.string.cancel, null)
            .show()
    }

    private fun showDiffDetail(i: Int) {
        val text = Native.diffDetail(S.handle, i, VALUE_MAX)
        val tv = TextView(this).apply {
            setTextIsSelectable(true)
            typeface = Typeface.MONOSPACE
            setPadding(32, 16, 32, 16)
            this.text = text
        }
        AlertDialog.Builder(this)
            .setView(ScrollView(this).apply { addView(tv) })
            .setPositiveButton(R.string.diff_back) { _, _ -> showDiffs() }
            .setNegativeButton(R.string.ok, null)
            .show()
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
        return uri.lastPathSegment ?: getString(R.string.file_default_name)
    }

    private fun openUri(uri: Uri, encoding: String? = S.encoding) {
        if (S.busy) {
            toast(getString(R.string.wait_opening))
            return
        }
        val name = S.pendingTextName?.also { S.pendingTextName = null } ?: displayName(uri)
        val pfd = try {
            contentResolver.openFileDescriptor(uri, "r")
        } catch (e: Exception) {
            toast(getString(R.string.cannot_open_msg, e.message ?: ""))
            removeRecent(uri)
            null
        } ?: return
        // statSize < 0 — это поток (так часто отдают файлы мессенджеры и почта)
        val isStream = pfd.statSize < 0
        S.diag("Open: $name, descriptor size: ${pfd.statSize}${if (pfd.statSize < 0) " (stream)" else ""}")
        // временные копии (поток, текст) в «Недавние» не попадают
        val remember = !isStream && !(uri.scheme == "file" && (uri.path ?: "").startsWith(cacheDir.absolutePath))

        closeDocument()
        S.busy = true
        S.watchable = remember
        S.openStarted = System.currentTimeMillis()
        if (S.uri != uri) S.zipEntry = null
        S.uri = uri
        S.name = name
        title = name
        status.text = getString(R.string.opening, name)
        showProgress(0)
        refreshAll()
        val temp = cacheDir.absolutePath
        S.exec.execute {
            try {
                val fd = if (isStream) copyToCache(pfd) else pfd.detachFd()
                S.diag("Descriptor passed to core: $fd")
                val h = Native.open(fd, name, temp, encoding, S.zipEntry, Progress { ph, d, t ->
                    ui.post { current?.onOpenProgress(ph, d, t) }
                    true
                })
                ui.post { onOpened(h, if (remember) uri else null, name) }
            } catch (e: Throwable) {
                S.diag("Error: $e")
                ui.post {
                    S.busy = false
                    current?.onOpenFailed(name, e.message ?: e.toString())
                }
            }
        }
    }

    /**
     * Перетаскивание файла в окно (планшеты, ChromeOS, режим нескольких окон; Android 7+).
     */
    private fun setupDragAndDrop() {
        if (android.os.Build.VERSION.SDK_INT < 24) return
        val root = findViewById<View>(android.R.id.content)
        root.setOnDragListener { _, ev ->
            when (ev.action) {
                android.view.DragEvent.ACTION_DRAG_STARTED -> !S.busy
                android.view.DragEvent.ACTION_DROP -> {
                    val clip = ev.clipData
                    val item = if (clip != null && clip.itemCount > 0) clip.getItemAt(0) else null
                    val uri = item?.uri
                    if (uri != null) {
                        try {
                            requestDragAndDropPermissions(ev)
                        } catch (_: Exception) {
                        }
                        openInTab(uri)
                        true
                    } else {
                        val text = item?.text?.toString()
                        if (!text.isNullOrBlank()) {
                            openText(text, null)
                            true
                        } else false
                    }
                }
                else -> true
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
        S.diag("Copied from stream: ${tmp.length()} bytes")
        return ParcelFileDescriptor.open(tmp, ParcelFileDescriptor.MODE_READ_ONLY).detachFd()
    }

    /** «Поделиться» текстом (JSON прислали сообщением): сохраняем во временный файл и открываем. */
    private fun openText(text: String, subject: String?) {
        // присланный адрес — скачать
        if (isUrl(text)) {
            openUrl(text.trim())
            return
        }
        // расширение — по содержимому: так ядро узнает YAML, XML, HTML
        val ext = try { Native.extForContent(text) } catch (_: Throwable) { ".json" }
        val dir = java.io.File(cacheDir, "incoming").apply { mkdirs() }
        val f = java.io.File(dir, "text-${System.currentTimeMillis()}$ext")
        f.writeText(text)
        if (!newTabForOpen()) return
        val base = subject?.takeIf { it.isNotBlank() } ?: getString(R.string.shared_text_name)
        S.pendingTextName = if (base.contains('.')) base else base + ext
        openUri(Uri.fromFile(f))
    }

    // ---------------- открытие по адресу и из буфера обмена ----------------

    private fun isUrl(t: String): Boolean {
        val s = t.trim()
        return (s.startsWith("http://", true) || s.startsWith("https://", true)) && s.none { it.isWhitespace() } && s.length > 10
    }

    private fun clipboardText(): String? {
        val cm = getSystemService(Context.CLIPBOARD_SERVICE) as android.content.ClipboardManager
        val clip = cm.primaryClip ?: return null
        if (clip.itemCount == 0) return null
        return clip.getItemAt(0).coerceToText(this)?.toString()
    }

    private fun askUrl() {
        val edit = EditText(this).apply {
            setSingleLine(true)
            inputType = android.text.InputType.TYPE_CLASS_TEXT or android.text.InputType.TYPE_TEXT_VARIATION_URI
            setText(clipboardText()?.trim()?.takeIf { isUrl(it) } ?: "https://")
            setSelection(text.length)
        }
        val pad = (16 * resources.displayMetrics.density).toInt()
        val box = android.widget.FrameLayout(this).apply { setPadding(pad, pad / 2, pad, 0); addView(edit) }
        AlertDialog.Builder(this).setTitle(R.string.menu_open_url).setMessage(R.string.open_url_hint).setView(box)
            .setPositiveButton(R.string.ok) { _, _ -> openUrl(edit.text.toString().trim()) }
            .setNegativeButton(R.string.cancel, null).show()
    }

    private fun pasteClipboard() {
        val t = clipboardText()
        if (t.isNullOrBlank()) {
            toast(getString(R.string.clipboard_empty))
            return
        }
        openText(t, getString(R.string.clipboard_name))
    }

    /** Скачать во временную папку и открыть в новой вкладке. */
    private fun openUrl(url: String) {
        if (!isUrl(url)) {
            toast(getString(R.string.url_bad))
            return
        }
        if (S.busy || S.downloading) {
            toast(getString(R.string.wait_opening))
            return
        }
        S.downloading = true
        showProgress(0)
        status.text = getString(R.string.downloading, url)
        val dir = java.io.File(cacheDir, "downloads").apply { mkdirs() }
        S.exec.execute {
            var file: java.io.File? = null
            var err: String? = null
            try {
                var u = java.net.URL(url)
                var conn: java.net.HttpURLConnection
                var hops = 0
                while (true) {
                    conn = u.openConnection() as java.net.HttpURLConnection
                    conn.connectTimeout = 20000
                    conn.readTimeout = 30000
                    conn.instanceFollowRedirects = true
                    conn.setRequestProperty("User-Agent", "JView/${coreVersion()}")
                    val code = conn.responseCode
                    // переход http ↔ https сам не выполняется
                    if (code in 300..399 && hops < 5) {
                        val loc = conn.getHeaderField("Location") ?: break
                        u = java.net.URL(u, loc)
                        conn.disconnect()
                        hops++
                        continue
                    }
                    if (code >= 400) throw java.io.IOException(getString(R.string.http_error, code))
                    break
                }
                val total = conn.contentLength.toLong()
                val part = java.io.File(dir, "download.part")
                val head = java.io.ByteArrayOutputStream()
                var done = 0L
                var last = 0L
                conn.inputStream.use { inp ->
                    part.outputStream().use { out ->
                        val buf = ByteArray(256 shl 10)
                        while (true) {
                            val n = inp.read(buf)
                            if (n < 0) break
                            if (head.size() < 4096) head.write(buf, 0, minOf(n, 4096 - head.size()))
                            out.write(buf, 0, n)
                            done += n
                            if (done - last >= (256 shl 10)) {
                                last = done
                                val d = done
                                ui.post {
                                    current?.let { a ->
                                        if (total > 0) {
                                            a.showProgress((d * 1000 / total).toInt())
                                            a.status.text = a.getString(R.string.downloading_of, a.humanSize(d), a.humanSize(total))
                                        } else a.status.text = a.getString(R.string.downloading_bytes, a.humanSize(d))
                                    }
                                }
                            }
                        }
                    }
                }
                val name = Native.fileNameForUrl(url, conn.contentType, head.toByteArray())
                val f = java.io.File(dir, name)
                f.delete()
                if (!part.renameTo(f)) throw java.io.IOException("rename")
                file = f
            } catch (e: Throwable) {
                err = e.message ?: e.toString()
            }
            ui.post {
                S.downloading = false
                val a = current ?: return@post
                a.hideProgress()
                val f = file
                if (f == null) {
                    a.updateStatus()
                    AlertDialog.Builder(a).setTitle(R.string.menu_open_url).setMessage(a.getString(R.string.download_failed, err ?: ""))
                        .setPositiveButton(R.string.ok, null).show()
                    return@post
                }
                if (!a.newTabForOpen()) return@post
                S.pendingTextName = f.name
                a.openUri(Uri.fromFile(f))
            }
        }
    }

    private fun onOpenProgress(phase: Int, done: Long, total: Long) {
        if (phase == 4) {
            progress.visibility = View.VISIBLE
            status.text = getString(R.string.receiving_file, humanSize(done))
            return
        }
        val what = when (phase) {
            8 -> getString(R.string.phase_unpack)
            11 -> getString(R.string.phase_convert)
            12 -> getString(R.string.phase_repair)
            0 -> getString(R.string.phase_detect)
            1 -> getString(R.string.phase_decode)
            else -> getString(R.string.phase_index)
        }
        val pm = if (total > 0) (done * 1000 / total).toInt() else 0
        showProgress(pm)
        status.text = "$what… ${pm / 10}%"
    }

    private fun onOpenFailed(name: String, msg: String) {
        hideProgress()
        S.reloadAfter = System.currentTimeMillis() + 2000
        if (S.afterOpen != -1L) {
            // автообновление не удалось (файл как раз перезаписывают): без окна, просто строка состояния
            S.afterOpen = -1L
            status.text = getString(R.string.cannot_open_status, name)
            refreshAll()
            return
        }
        if (msg.startsWith("\u0001ZIP\n")) {
            // в архиве несколько файлов — выбрать один и открыть снова
            val names = msg.substringAfter('\n').split('\n').filter { it.isNotEmpty() }
            status.text = getString(R.string.choose_in_archive)
            AlertDialog.Builder(this)
                .setTitle(R.string.choose_in_archive)
                .setItems(names.toTypedArray()) { _, i ->
                    S.zipEntry = names[i]
                    S.uri?.let { openUri(it) }
                }
                .setNegativeButton(R.string.cancel) { _, _ -> refreshAll() }
                .show()
            refreshAll()
            return
        }
        status.text = getString(R.string.cannot_open_status, name)
        AlertDialog.Builder(this).setTitle(R.string.cannot_open_title).setMessage("$name\n\n$msg").setPositiveButton(R.string.ok, null).show()
        refreshAll()
    }

    private fun onOpened(h: Long, uri: Uri?, name: String) {
        S.busy = false
        S.handle = h
        val info = JSONObject(Native.info(h))
        S.size = info.optLong("size")
        S.encodingName = info.optString("encoding")
        S.packed = if (info.isNull("packed")) null else info.optString("packed")
        S.format = info.optString("format", "JSON")
        S.multi = info.optBoolean("multi")
        S.error = if (info.isNull("error")) null else info.optString("error")
        S.errorOffset = info.optLong("errorOffset", -1)
        val repairs = info.optInt("repairs", 0)
        S.repairAt = if (repairs > 0) info.optLong("repairAt", -1) else -1L
        S.fileErrors = when {
            repairs > 0 -> getString(R.string.repaired_text, name, repairs, info.optString("repairsText"))
            S.error != null -> getString(
                R.string.error_text, name, info.optLong("errorLine"), info.optLong("errorCol"), S.errorOffset,
                S.error ?: "", info.optString("errorContext")
            )
            else -> null
        }
        S.clearTree()
        S.roots.addAll(S.parseItems(Native.top(h), 0))
        S.diag("Core: size ${S.size}, encoding ${S.encodingName}, top-level values ${S.roots.size}, error: ${S.error ?: "none"}")
        S.diag("Screen: ${if (current == null) "NO active screen" else "present"}")
        S.visible.addAll(S.roots)
        if (uri != null) addRecent(uri, name)
        S.clearHistory()
        current?.loadMarks(h)
        val a = current ?: return
        a.hideProgress()
        val main = Native.mainRoot(h)
        if (main >= 0 && S.roots.getOrNull(main)?.hasKids == true) {
            S.expandAt(main)
        }
        if (S.visible.isNotEmpty()) {
            a.select(maxOf(main, 0))
            S.visible.getOrNull(maxOf(main, 0))?.let { S.visit(it.offset) }
        }
        val after = S.afterOpen
        S.afterOpen = -1L
        val took = System.currentTimeMillis() - S.openStarted
        S.reloadAfter = System.currentTimeMillis() + maxOf(2 * took, 1000L)
        when {
            after == -2L -> a.revealEnd()
            after >= 0 -> a.reveal(after)
        }
        if (S.roots.isEmpty() && after == -1L) {
            AlertDialog.Builder(a).setTitle(name)
                .setMessage(if (S.size == 0L) R.string.file_empty else R.string.no_values)
                .setPositiveButton(R.string.ok, null).show()
        }
        if (after == -1L && S.fileErrors != null) a.showFileErrors()
        a.refreshAll()
        a.runPendingScenario()
    }

    // ---------------- вкладки ----------------

    /** Можно ли уйти с текущей вкладки (не идёт открытие, сохранение, поиск, подсчёт). */
    private fun canLeaveTab(): Boolean {
        if (S.busy || S.saving || S.statsRunning || S.searchRunning) {
            toast(getString(R.string.tab_busy))
            return false
        }
        return true
    }

    /** Если в текущей вкладке открыт файл — завести новую пустую вкладку для открытия. */
    private fun newTabForOpen(): Boolean {
        if (S.handle == 0L) return !S.busy || run { toast(getString(R.string.wait_opening)); false }
        if (!canLeaveTab()) return false
        S.stash()
        hitsAdapter.clearCache()
        S.tabs.add(Tab())
        S.curTab = S.tabs.size - 1
        S.resetDoc()
        return true
    }

    /** Открыть файл: уже открытый — перейти на его вкладку, иначе в пустой текущей или новой вкладке. */
    private fun openInTab(uri: Uri) {
        val u = uri.toString()
        val i = S.tabs.indices.firstOrNull { S.tabUri(it)?.toString() == u }
        if (i != null && i != S.curTab) {
            switchTab(i)
            return
        }
        if (i == null && !newTabForOpen()) return
        openUri(uri, S.encoding)
    }

    private fun newTab() {
        if (S.handle == 0L && S.tabs.size == 1) return
        if (!canLeaveTab()) return
        S.stash()
        hitsAdapter.clearCache()
        S.tabs.add(Tab())
        S.curTab = S.tabs.size - 1
        S.resetDoc()
        refreshAll()
    }

    private fun switchTab(i: Int) {
        if (i == S.curTab || i !in S.tabs.indices || !canLeaveTab()) return
        S.stash()
        hitsAdapter.clearCache()
        S.restore(i)
        refreshAll()
        S.selected?.let { sel -> S.indexOf(sel).takeIf { it >= 0 }?.let { tree.setSelection(maxOf(it - 3, 0)) } }
        invalidateOptionsMenu()
    }

    private fun closeTab(i: Int) {
        if (i !in S.tabs.indices) return
        if (i != S.curTab) {
            val h = S.tabs[i].handle
            if (h != 0L) S.exec.execute { Native.close(h) }
            S.tabs.removeAt(i)
            if (i < S.curTab) S.curTab--
            refreshAll()
            return
        }
        if (!canLeaveTab()) return
        closeDocument()
        S.resetDoc()
        if (S.tabs.size > 1) {
            S.tabs.removeAt(i)
            S.restore(minOf(i, S.tabs.size - 1))
        }
        refreshAll()
        invalidateOptionsMenu()
    }

    /** Полоса вкладок: нажатие — перейти, «✕» или долгое нажатие — закрыть. */
    private fun updateTabs() {
        val n = S.tabs.size
        tabsScroll.visibility = if (n > 1) View.VISIBLE else View.GONE
        tabsBar.removeAllViews()
        if (n <= 1) return
        val d = resources.displayMetrics.density
        for (i in 0 until n) {
            val cur = i == S.curTab
            val label = TextView(this).apply {
                text = S.tabName(i).ifEmpty { getString(R.string.new_tab) }
                maxWidth = (180 * d).toInt()
                isSingleLine = true
                ellipsize = android.text.TextUtils.TruncateAt.MIDDLE
                textSize = 13f
                setPadding((12 * d).toInt(), (8 * d).toInt(), (4 * d).toInt(), (8 * d).toInt())
                if (cur) {
                    setTextColor(colorOf(R.color.primary))
                    setTypeface(typeface, Typeface.BOLD)
                } else setTextColor(colorOf(R.color.muted))
                setOnClickListener { switchTab(i) }
                setOnLongClickListener { closeTab(i); true }
            }
            val close = TextView(this).apply {
                text = "✕"
                textSize = 12f
                setTextColor(colorOf(R.color.muted))
                setPadding((4 * d).toInt(), (8 * d).toInt(), (10 * d).toInt(), (8 * d).toInt())
                contentDescription = getString(R.string.menu_close_tab)
                setOnClickListener { closeTab(i) }
            }
            val box = LinearLayout(this).apply {
                orientation = LinearLayout.HORIZONTAL
                gravity = android.view.Gravity.CENTER_VERTICAL
                if (cur) setBackgroundColor(colorOf(R.color.selection))
                addView(label)
                addView(close)
            }
            tabsBar.addView(box)
            if (cur) tabsScroll.post { tabsScroll.scrollTo(maxOf(box.left - (40 * d).toInt(), 0), 0) }
        }
    }

    private fun closeDocument() {
        cancelSearch()
        S.diffCount = -1
        S.problemCount = -1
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
        S.visit(it.offset)
        if (it.hasKids) {
            if (it.expanded) S.collapseAt(pos) else S.expandAt(pos)
            treeAdapter.notifyDataSetChanged()
        } else if (S.editing) {
            showEdit(it)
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
            S.handle == 0L -> if (S.busy) status.text else getString(R.string.open_json_hint)
            sel != null -> "${Native.path(S.handle, sel.node)} · ${Native.describe(S.handle, sel.node)}"
            else -> fileSummary()
        }
    }

    private fun fileSummary(): String {
        val sb = StringBuilder("${S.name} · ${humanSize(S.size)} · ${S.format} · ${S.encodingName}")
        S.packed?.let { sb.append(" · ").append(if (it == "gzip") "gz" else it) }
        if (S.multi) sb.append(getString(R.string.lines_count, S.roots.size))
        return sb.toString()
    }

    private fun collapseAll() {
        for (r in S.roots) collapseRec(r)
        S.visible.clear()
        S.visible.addAll(S.roots)
        treeAdapter.notifyDataSetChanged()
    }

    /** Выбор: свернуть всё или раскрыть дерево на 1…9 уровней. */
    private fun chooseLevel() {
        if (S.handle == 0L) return
        val names = arrayOf(getString(R.string.menu_collapse)) + (1..9).map { getString(R.string.level_n, it) }
        AlertDialog.Builder(this).setTitle(R.string.menu_expand_level)
            .setItems(names) { _, i -> expandToLevel(i) }
            .setNegativeButton(R.string.cancel, null).show()
    }

    private fun expandToLevel(level: Int) {
        val truncated = S.expandToLevel(level, LEVEL_NODE_LIMIT)
        treeAdapter.notifyDataSetChanged()
        S.selected?.let { sel -> S.indexOf(sel).takeIf { it >= 0 }?.let { tree.setSelection(it) } }
        if (level > 0) toast(getString(if (truncated) R.string.expanded_level_partial else R.string.expanded_level, level))
    }

    private fun collapseRec(it: Item) {
        it.expanded = false
        it.children?.forEach { c -> collapseRec(c) }
    }

    /** Раскрыть дерево до смещения и выделить узел. */
    private fun reveal(offset: Long) {
        if (S.handle == 0L || offset < 0) return
        revealPositions(Native.positions(S.handle, offset))
    }

    private fun revealPositions(pos: LongArray) {
        if (pos.isEmpty()) return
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
            S.visit(t.offset)
        }
    }

    private fun gotoError() {
        val at = if (S.errorOffset >= 0) S.errorOffset - 1 else S.repairAt
        if (at < -1 || S.fileErrors == null) {
            toast(getString(R.string.no_errors))
            return
        }
        reveal(maxOf(0, at))
        showFileErrors()
    }

    /** Окно «Ошибки в файле»: что исправлено или где ошибка (моноширинным шрифтом, с прокруткой). */
    private fun showFileErrors() {
        val text = S.fileErrors ?: return
        val pad = (16 * resources.displayMetrics.density).toInt()
        val tv = TextView(this).apply {
            setText(text)
            typeface = android.graphics.Typeface.MONOSPACE
            textSize = 13f
            setTextIsSelectable(true)
            setHorizontallyScrolling(true)
            setPadding(pad, pad / 2, pad, 0)
        }
        val hs = android.widget.HorizontalScrollView(this).apply { addView(tv) }
        val sv = android.widget.ScrollView(this).apply { addView(hs) }
        AlertDialog.Builder(this).setTitle(R.string.error_in_file).setView(sv)
            .setPositiveButton(R.string.ok, null)
            .setNeutralButton(R.string.copy) { _, _ -> copy(text, getString(R.string.copied)) }
            .show()
    }

    // ---------------- значение ----------------

    private fun showValue(it: Item) {
        if (S.handle == 0L) return
        val h = S.handle
        val path = Native.path(h, it.node)
        val text = Native.value(h, it.node, VALUE_MAX, Settings.decodeUnicode(this))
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
            .setPositiveButton(R.string.copy) { _, _ -> copyValue(it) }
            .setNeutralButton(R.string.path) { _, _ -> copy(path, getString(R.string.path_copied)) }
            .setNegativeButton(R.string.close, null)
            .show()
    }

    private fun copyValue(it: Item) {
        val v = Native.copyValue(S.handle, it.node, COPY_MAX)
        if (v == null) toast(getString(R.string.value_too_big)) else copy(v, getString(R.string.value_copied))
    }

    private fun copy(text: String, msg: String) {
        val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        cm.setPrimaryClip(ClipData.newPlainText("JView", text))
        toast(msg)
    }

    // ---------------- «Поделиться» и «Открыть в другой программе» ----------------

    private fun chooseShare() {
        if (S.handle == 0L) {
            toast(getString(R.string.open_first))
            return
        }
        val sel = S.selected
        val items = mutableListOf(getString(R.string.share_file) to { shareFile(false) })
        if (sel != null) {
            items += getString(R.string.share_node_text) to { shareNodeText(sel.node) }
            items += getString(R.string.share_node_file) to { shareNodeFile(sel.node) }
        }
        items += getString(R.string.share_open_with) to { shareFile(true) }
        AlertDialog.Builder(this)
            .setTitle(R.string.share_title)
            .setItems(items.map { it.first }.toTypedArray()) { _, i -> items[i].second() }
            .setNegativeButton(R.string.cancel, null)
            .show()
    }

    /** Адрес открытого файла для другой программы: исходный content:// или файл из кэша через ShareProvider. */
    private fun sharedFileUri(): Uri? {
        val u = S.uri ?: return null
        return when (u.scheme) {
            "content" -> u
            "file" -> {
                val f = java.io.File(u.path ?: return null)
                if (f.canonicalPath.startsWith(cacheDir.canonicalPath)) ShareProvider.uriFor(this, f, S.name) else null
            }
            else -> null
        }
    }

    private fun shareFile(view: Boolean) {
        val uri = sharedFileUri() ?: run {
            toast(getString(R.string.share_failed, S.name))
            return
        }
        sendUri(uri, ShareProvider.mimeOf(S.name, S.format == "XML"), S.name, view)
    }

    private fun sendUri(uri: Uri, mime: String, name: String, view: Boolean) {
        val i = if (view) {
            Intent(Intent.ACTION_VIEW).setDataAndType(uri, mime)
        } else {
            Intent(Intent.ACTION_SEND).apply {
                type = mime
                putExtra(Intent.EXTRA_STREAM, uri)
                putExtra(Intent.EXTRA_SUBJECT, name)
            }
        }
        i.clipData = ClipData.newUri(contentResolver, name, uri)
        i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        startChooser(i)
    }

    private fun startChooser(i: Intent) {
        try {
            startActivity(Intent.createChooser(i, getString(R.string.share_title)))
        } catch (_: android.content.ActivityNotFoundException) {
            toast(getString(R.string.no_app_for_share))
        }
    }

    private fun shareNodeText(node: LongArray) {
        val v = Native.copyValue(S.handle, node, COPY_MAX)
        if (v == null) {
            // слишком большой для сообщения — отправляем файлом
            toast(getString(R.string.value_too_big))
            shareNodeFile(node)
            return
        }
        startChooser(Intent(Intent.ACTION_SEND).apply {
            type = "text/plain"
            putExtra(Intent.EXTRA_TEXT, v)
            putExtra(Intent.EXTRA_SUBJECT, Native.path(S.handle, node))
        })
    }

    /** Узел с отступами — во временный файл, затем «Поделиться». */
    private fun shareNodeFile(node: LongArray) {
        val h = S.handle
        if (S.saving) {
            toast(getString(R.string.save_busy))
            return
        }
        val xml = S.format == "XML"
        val name = Native.key(h, node).ifEmpty { "node" }.replace(Regex("[\\\\/:*?\"<>|\\p{Cntrl}]"), "_").take(60) + if (xml) ".xml" else ".json"
        val dir = java.io.File(cacheDir, "share").apply { mkdirs() }
        dir.listFiles()?.forEach { it.delete() } // прошлые отправки уже прочитаны
        val f = java.io.File(dir, name)
        val pfd = try {
            ParcelFileDescriptor.open(f, ParcelFileDescriptor.MODE_WRITE_ONLY or ParcelFileDescriptor.MODE_CREATE or ParcelFileDescriptor.MODE_TRUNCATE)
        } catch (e: Exception) {
            toast(getString(R.string.share_failed, e.message ?: ""))
            return
        }
        S.saving = true
        showProgress(0)
        status.text = getString(R.string.share_preparing, 0)
        val fd = pfd.detachFd()
        S.exec.execute {
            var err: String? = null
            try {
                Native.export(h, node, 0, fd, Progress { _, d, t ->
                    val pm = if (t > 0) (minOf(d, t) * 1000 / t).toInt() else 0
                    ui.post { current?.let { a -> a.showProgress(pm); a.status.text = a.getString(R.string.share_preparing, pm / 10) } }
                    true
                })
            } catch (e: Throwable) {
                err = e.message ?: e.toString()
            }
            ui.post {
                S.saving = false
                current?.let { a ->
                    a.hideProgress()
                    a.updateStatus()
                    if (err != null) a.toast(a.getString(R.string.share_failed, err))
                    else a.sendUri(ShareProvider.uriFor(a, f, name), ShareProvider.mimeOf(name, xml), name, false)
                }
            }
        }
    }

    // ---------------- режим редактирования ----------------

    private fun toggleEditing(item: MenuItem) {
        val on = !S.editing
        if (on && S.handle != 0L) {
            Native.editCheck(S.handle)?.let { msg ->
                AlertDialog.Builder(this).setTitle(R.string.menu_edit_mode).setMessage(msg).setPositiveButton(R.string.ok, null).show()
                return
            }
        }
        S.editing = on
        item.isChecked = on
        toast(getString(if (on) R.string.edit_mode_on else R.string.edit_mode_off))
    }

    /** Окно правки узла: текст значения, «Записать», «Ещё…» (переименовать, удалить). */
    private fun showEdit(item: Item) {
        val h = S.handle
        if (h == 0L) return
        Native.editCheck(h)?.let { msg ->
            AlertDialog.Builder(this).setTitle(R.string.menu_edit_mode).setMessage(msg).setPositiveButton(R.string.ok, null).show()
            return
        }
        val info = try {
            JSONObject(Native.editBegin(h, item.node))
        } catch (e: Exception) {
            toast(e.message ?: e.toString())
            return
        }
        val path = Native.path(h, item.node)
        val orig = info.optString("text")
        val raw = info.optBoolean("raw")
        val tooLarge = if (info.isNull("tooLarge")) null else info.optString("tooLarge")
        val name = if (info.isNull("name")) null else info.optString("name")
        val canDelete = info.optBoolean("canDelete")
        val pad = (12 * resources.displayMetrics.density).toInt()
        val et = EditText(this).apply {
            setText(orig)
            typeface = Typeface.MONOSPACE
            textSize = 13f
            minLines = 3
            gravity = android.view.Gravity.TOP or android.view.Gravity.START
            inputType = android.text.InputType.TYPE_CLASS_TEXT or android.text.InputType.TYPE_TEXT_FLAG_MULTI_LINE or
                android.text.InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
            setHorizontallyScrolling(false)
        }
        val box = android.widget.FrameLayout(this).apply {
            setPadding(pad, pad / 2, pad, 0)
            addView(et)
        }
        val b = AlertDialog.Builder(this).setTitle(path)
        if (tooLarge != null) b.setMessage(tooLarge) else {
            b.setView(box)
            b.setPositiveButton(R.string.edit_write) { _, _ -> applyEdit(item.node, 0, et.text.toString(), raw, orig) }
        }
        b.setNegativeButton(R.string.cancel, null)
        if (name != null || canDelete) {
            b.setNeutralButton(R.string.edit_more) { _, _ ->
                val acts = ArrayList<Pair<String, () -> Unit>>()
                if (name != null) acts += getString(R.string.edit_rename) to { askRename(item, name) }
                if (canDelete) acts += getString(R.string.edit_delete) to { confirmDelete(item, path) }
                AlertDialog.Builder(this).setTitle(path)
                    .setItems(acts.map { a -> a.first }.toTypedArray()) { _, w -> acts[w].second() }
                    .setNegativeButton(R.string.cancel, null).show()
            }
        }
        b.show()
    }

    private fun askRename(item: Item, name: String) {
        val pad = (12 * resources.displayMetrics.density).toInt()
        val et = EditText(this).apply {
            setText(name)
            isSingleLine = true
            selectAll()
        }
        val box = android.widget.FrameLayout(this).apply {
            setPadding(pad, pad / 2, pad, 0)
            addView(et)
        }
        AlertDialog.Builder(this).setTitle(R.string.edit_rename).setView(box)
            .setPositiveButton(R.string.edit_write) { _, _ -> applyEdit(item.node, 1, et.text.toString(), false, name) }
            .setNegativeButton(R.string.cancel, null).show()
    }

    private fun confirmDelete(item: Item, path: String) {
        AlertDialog.Builder(this).setTitle(R.string.edit_delete).setMessage(getString(R.string.edit_delete_confirm, path))
            .setPositiveButton(R.string.edit_delete) { _, _ -> applyEdit(item.node, 2, "", false, null) }
            .setNegativeButton(R.string.cancel, null).show()
    }

    private fun applyEdit(node: LongArray, op: Int, text: String, raw: Boolean, orig: String?) {
        if (op != 2 && text == orig) {
            toast(getString(R.string.edit_nothing))
            return
        }
        val patch = try {
            Native.editMake(S.handle, node, op, text, raw)
        } catch (e: Exception) {
            AlertDialog.Builder(this).setTitle(R.string.menu_edit_mode).setMessage(e.message ?: e.toString())
                .setPositiveButton(R.string.ok, null).show()
            return
        } ?: return
        writeEdit(patch, false)
    }

    private fun undoEdit() {
        val u = S.uri?.toString()
        val last = S.undo.lastOrNull()
        if (u == null || last == null || last.first != u) {
            toast(getString(R.string.edit_no_undo))
            return
        }
        S.undo.removeAt(S.undo.size - 1)
        writeEdit(last.second, true)
    }

    /**
     * Записать правку: документ с заменой — во временный файл, затем закрыть
     * документ, скопировать временный файл на место исходного и открыть заново.
     * Если записать в исходный файл нельзя (нет прав), открывается изменённая копия.
     */
    private fun writeEdit(patch: ByteArray, isUndo: Boolean) {
        val h = S.handle
        val uri = S.uri ?: return
        if (h == 0L || S.busy || S.saving) {
            toast(getString(R.string.tab_busy))
            if (isUndo) S.undo.add(uri.toString() to patch)
            return
        }
        val anchor = if (patch.size >= 8) java.nio.ByteBuffer.wrap(patch, 0, 8).order(java.nio.ByteOrder.LITTLE_ENDIAN).long else -1L
        val dir = java.io.File(cacheDir, "edit").apply { mkdirs() }
        val tmp = java.io.File(dir, "edit-${System.currentTimeMillis()}")
        val pfd = try {
            ParcelFileDescriptor.open(tmp, ParcelFileDescriptor.MODE_WRITE_ONLY or ParcelFileDescriptor.MODE_CREATE or ParcelFileDescriptor.MODE_TRUNCATE)
        } catch (e: Exception) {
            toast(getString(R.string.save_failed, e.message ?: ""))
            return
        }
        val name = S.name
        S.saving = true
        showProgress(0)
        status.text = getString(R.string.edit_writing, 0)
        val fd = pfd.detachFd()
        S.exec.execute {
            var inv: ByteArray? = null
            var err: String? = null
            try {
                inv = Native.editWrite(h, patch, fd, Progress { _, d, t ->
                    val pm = if (t > 0) (minOf(d, t) * 1000 / t).toInt() else 0
                    ui.post { current?.let { a -> a.showProgress(pm); a.status.text = a.getString(R.string.edit_writing, pm / 10) } }
                    true
                })
            } catch (e: Throwable) {
                err = e.message ?: e.toString()
            }
            ui.post {
                val a = current
                if (err != null || inv == null) {
                    S.saving = false
                    tmp.delete()
                    a?.hideProgress()
                    a?.updateStatus()
                    if (isUndo) S.undo.add(uri.toString() to patch)
                    if (a != null) AlertDialog.Builder(a).setTitle(R.string.menu_edit_mode)
                        .setMessage(a.getString(R.string.edit_failed, err ?: "")).setPositiveButton(R.string.ok, null).show()
                    return@post
                }
                // закрыть документ (ядро снимает отображение файла), потом заменить файл
                a?.closeDocument()
                S.exec.execute {
                    val written = try {
                        val out = contentResolver.openFileDescriptor(uri, "wt") ?: throw java.io.IOException()
                        ParcelFileDescriptor.AutoCloseOutputStream(out).use { o -> tmp.inputStream().use { i -> i.copyTo(o, 1 shl 20) } }
                        true
                    } catch (_: Throwable) {
                        false
                    }
                    ui.post {
                        S.saving = false
                        val target = if (written) {
                            tmp.delete()
                            uri
                        } else {
                            Uri.fromFile(tmp)
                        }
                        if (!isUndo && inv!!.size <= 64 shl 20) {
                            S.undo.add(target.toString() to inv!!)
                            if (S.undo.size > 100) S.undo.removeAt(0)
                        }
                        current?.let { b ->
                            b.hideProgress()
                            if (!written) {
                                S.pendingTextName = "$name *"
                                AlertDialog.Builder(b).setTitle(R.string.menu_edit_mode).setMessage(R.string.edit_no_write_access)
                                    .setPositiveButton(R.string.ok, null).show()
                            } else {
                                b.toast(b.getString(if (isUndo) R.string.edit_undone else R.string.edit_written))
                            }
                            S.afterOpen = if (anchor >= 0) anchor else -3L
                            b.openUri(target)
                        }
                    }
                }
            }
        }
    }

    // ---------------- сохранение в файл ----------------

    /** Выбор вида (с отступами / сжатый / как есть), затем системный диалог «Сохранить». */
    private fun chooseSave(node: LongArray?) {
        if (S.handle == 0L) {
            toast(getString(R.string.open_first))
            return
        }
        if (S.saving) {
            toast(getString(R.string.save_busy))
            return
        }
        val xmlDoc = S.format == "XML"
        // конвертация: из JSON — в YAML и XML (коды 3, 4), из XML — в JSON и YAML (5, 3)
        val conv = if (xmlDoc) listOf(5 to "JSON", 3 to "YAML") else listOf(3 to "YAML", 4 to "XML")
        val names = arrayOf(getString(R.string.save_pretty), getString(R.string.save_min), getString(R.string.save_asis)) +
            conv.map { getString(R.string.save_convert, it.second) }
        AlertDialog.Builder(this)
            .setTitle(if (node == null) R.string.save_title else R.string.save_node_title)
            .setItems(names) { _, pick ->
                val mode = if (pick < 3) pick else conv[pick - 3].first
                S.saveNode = node
                S.saveMode = mode
                val xml = S.format == "XML"
                val base = if (node == null) S.name else {
                    val k = Native.key(S.handle, node).ifEmpty { "node" }.replace(Regex("[\\\\/:*?\"<>|\\p{Cntrl}]"), "_").take(60)
                    k + if (xml) ".xml" else ".json"
                }
                val name = if (node == null || mode >= 3) Native.suggestedName(base, mode, xml) else base
                val i = Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
                    addCategory(Intent.CATEGORY_OPENABLE)
                    type = when (mode) {
                        3 -> "application/yaml"
                        4 -> "text/xml"
                        5 -> "application/json"
                        else -> if (xml) "text/xml" else "application/json"
                    }
                    putExtra(Intent.EXTRA_TITLE, name)
                }
                try {
                    @Suppress("DEPRECATION")
                    startActivityForResult(i, REQ_SAVE)
                } catch (e: Exception) {
                    toast(getString(R.string.no_file_picker, e.message ?: ""))
                }
            }
            .setNegativeButton(R.string.cancel, null)
            .show()
    }

    private fun saveTo(uri: Uri) {
        val h = S.handle
        if (h == 0L) return
        // "wt" — с обрезкой старого содержимого; некоторые провайдеры знают только "w"
        val pfd = try {
            contentResolver.openFileDescriptor(uri, "wt")
        } catch (_: Exception) {
            null
        } ?: try {
            contentResolver.openFileDescriptor(uri, "w")
        } catch (e: Exception) {
            toast(getString(R.string.save_failed, e.message ?: ""))
            null
        } ?: return
        val node = S.saveNode
        val mode = S.saveMode
        val name = displayName(uri)
        S.saving = true
        showProgress(0)
        status.text = getString(R.string.saving, 0)
        val fd = pfd.detachFd()
        S.exec.execute {
            var err: String? = null
            try {
                Native.export(h, node, mode, fd, Progress { _, d, t ->
                    ui.post { current?.onSaveProgress(d, t) }
                    true
                })
            } catch (e: Throwable) {
                err = e.message ?: e.toString()
            }
            ui.post {
                S.saving = false
                current?.onSaveDone(name, err)
            }
        }
    }

    private fun onSaveProgress(done: Long, total: Long) {
        if (!S.saving) return
        val pm = if (total > 0) (minOf(done, total) * 1000 / total).toInt() else 0
        showProgress(pm)
        status.text = getString(R.string.saving, pm / 10)
    }

    private fun onSaveDone(name: String, err: String?) {
        hideProgress()
        updateStatus()
        if (err == null) toast(getString(R.string.saved, name))
        else AlertDialog.Builder(this).setTitle(R.string.save_title).setMessage(getString(R.string.save_failed, err)).setPositiveButton(R.string.ok, null).show()
    }

    // ---------------- статистика ----------------

    private fun showStats() {
        if (S.handle == 0L) {
            toast(getString(R.string.open_first))
            return
        }
        if (S.statsRunning) return
        S.statsRunning = true
        val h = S.handle
        showProgress(0)
        status.text = getString(R.string.stats_progress, 0)
        S.exec.execute {
            var text: String? = null
            try {
                text = Native.stats(h, Progress { _, d, t ->
                    ui.post { current?.onStatsProgress(h, d, t) }
                    S.handle == h
                })
            } catch (_: Throwable) {
            }
            ui.post {
                S.statsRunning = false
                current?.onStatsDone(h, text)
            }
        }
    }

    private fun onStatsProgress(h: Long, done: Long, total: Long) {
        if (h != S.handle || !S.statsRunning) return
        val pm = if (total > 0) (minOf(done, total) * 1000 / total).toInt() else 0
        showProgress(pm)
        status.text = getString(R.string.stats_progress, pm / 10)
    }

    private fun onStatsDone(h: Long, text: String?) {
        if (!S.searchRunning) hideProgress()
        updateStatus()
        if (h != S.handle || text == null) return
        val pad = (12 * resources.displayMetrics.density).toInt()
        val tv = TextView(this).apply {
            this.text = text
            setTextIsSelectable(true)
            typeface = Typeface.MONOSPACE
            textSize = 12f
            setPadding(pad, pad, pad, pad)
        }
        val hs = android.widget.HorizontalScrollView(this).apply { addView(tv) }
        val sv = ScrollView(this).apply { addView(hs) }
        AlertDialog.Builder(this)
            .setTitle(getString(R.string.stats_title, S.name))
            .setView(sv)
            .setPositiveButton(R.string.copy) { _, _ -> copy(text, getString(R.string.copied)) }
            .setNegativeButton(R.string.close, null)
            .show()
    }

    // ---------------- закладки и история ----------------

    /** Ключ файла для закладок: адрес (content://…), а для временных копий — ничего. */
    private fun marksKey(): String? = S.uri?.toString()?.takeIf { !(it.startsWith("file:") && it.contains(cacheDir.absolutePath)) }

    private fun loadMarksJson(): JSONObject = try {
        JSONObject(getSharedPreferences("jview", MODE_PRIVATE).getString("bookmarks", "{}") ?: "{}")
    } catch (_: Exception) {
        JSONObject()
    }

    private fun saveMarksJson(o: JSONObject) {
        getSharedPreferences("jview", MODE_PRIVATE).edit().putString("bookmarks", o.toString()).apply()
    }

    /** Закладки открытого файла; если файл изменился (другой размер) — проверяем пути. */
    fun loadMarks(h: Long) {
        S.marks.clear()
        val key = marksKey() ?: return
        val all = loadMarksJson()
        val f = all.optJSONObject(key) ?: return
        val list = f.optJSONArray("marks") ?: return
        val keep = JSONArray()
        val changed = f.optLong("size", -1) != S.size
        for (i in 0 until list.length()) {
            val m = list.getJSONObject(i)
            val off = m.optLong("o", -1)
            if (changed && Native.pathAt(h, off) != m.optString("p")) continue
            keep.put(m)
            S.marks.add(off)
        }
        if (changed) {
            if (keep.length() == 0) all.remove(key) else all.put(key, JSONObject().put("size", S.size).put("marks", keep))
            saveMarksJson(all)
        }
    }

    private fun toggleBookmark() {
        val it = S.selected
        if (S.handle == 0L || it == null) {
            toast(getString(R.string.select_node_first))
            return
        }
        val off = it.offset
        val key = marksKey()
        if (off < 0 || key == null) {
            toast(getString(R.string.cannot_bookmark))
            return
        }
        val all = loadMarksJson()
        val old = all.optJSONObject(key)?.optJSONArray("marks") ?: JSONArray()
        val list = JSONArray()
        var removed = false
        for (i in 0 until old.length()) {
            val m = old.getJSONObject(i)
            if (m.optLong("o") == off) removed = true else list.put(m)
        }
        if (!removed) list.put(JSONObject().put("o", off).put("p", Native.path(S.handle, it.node)))
        if (list.length() == 0) all.remove(key) else all.put(key, JSONObject().put("size", S.size).put("marks", list))
        // не больше 100 файлов: старые (первые) забываем
        while (all.length() > 100) all.remove(all.keys().next())
        saveMarksJson(all)
        if (removed) S.marks.remove(off) else S.marks.add(off)
        treeAdapter.notifyDataSetChanged()
        toast(getString(if (removed) R.string.bookmark_removed else R.string.bookmark_added))
    }

    private fun showBookmarks() {
        val key = marksKey()
        val list = key?.let { loadMarksJson().optJSONObject(it)?.optJSONArray("marks") }
        if (S.handle == 0L || list == null || list.length() == 0) {
            toast(getString(R.string.no_bookmarks))
            return
        }
        val paths = (0 until list.length()).map { list.getJSONObject(it).optString("p") }
        AlertDialog.Builder(this)
            .setTitle(R.string.bookmarks_title)
            .setItems(paths.toTypedArray()) { _, i -> reveal(list.getJSONObject(i).optLong("o", -1)) }
            .setNegativeButton(R.string.close, null)
            .show()
    }

    private fun goHistory(delta: Int) {
        val p = S.historyPos + delta
        if (S.handle == 0L || p < 0 || p >= S.history.size) {
            toast(getString(if (delta < 0) R.string.nothing_back else R.string.nothing_forward))
            return
        }
        S.historyPos = p
        reveal(S.history[p])
    }

    // ---------------- таблица ----------------

    private var csvSep = ';'.code

    /** Таблица для выбранного узла (или для всех строк NDJSON). */
    private fun showTable() {
        if (S.handle == 0L) {
            toast(getString(R.string.open_first))
            return
        }
        val h = S.handle
        val rows = Native.tableOpen(h, S.selected?.node)
        if (rows < 0) {
            AlertDialog.Builder(this).setTitle(R.string.table_title).setMessage(R.string.table_not_applicable).setPositiveButton(R.string.ok, null).show()
            return
        }
        val cols = Native.tableColumns(h).split('\t')
        val cache = HashMap<Long, List<String>>()
        fun rowCells(i: Long): List<String> {
            cache[i]?.let { return it }
            if (cache.size > 3000) cache.clear()
            val block = (i / 50) * 50
            val text = Native.tableRows(h, block, 50, 60)
            text.split('\n').forEachIndexed { k, line -> cache[block + k] = line.split('\t') }
            return cache[i] ?: emptyList()
        }
        // ширина колонки в символах — по заголовку и первым строкам
        val widths = IntArray(cols.size) { minOf(maxOf(cols[it].length, 3), 30) }
        for (r in 0 until minOf(rows, 50L)) {
            rowCells(r).forEachIndexed { k, c -> if (k < widths.size) widths[k] = minOf(maxOf(widths[k], c.length), 30) }
        }
        fun line(cells: List<String>): String {
            val sb = StringBuilder()
            for (k in widths.indices) {
                val c = cells.getOrElse(k) { "" }
                val t = if (c.length > widths[k]) c.substring(0, widths[k] - 1) + "…" else c
                sb.append(t.padEnd(widths[k])).append(" │ ")
            }
            return sb.toString()
        }
        val pad = (8 * resources.displayMetrics.density).toInt()
        val probe = TextView(this).apply { typeface = Typeface.MONOSPACE; textSize = 12f }
        val charW = probe.paint.measureText("M")
        val totalW = ((widths.sum() + widths.size * 3) * charW).toInt() + pad * 2
        val header = TextView(this).apply {
            typeface = Typeface.create(Typeface.MONOSPACE, Typeface.BOLD)
            textSize = 12f
            setPadding(pad, pad, pad, pad)
            text = line(cols)
            maxLines = 1
        }
        val list = ListView(this)
        val dialogHolder = arrayOfNulls<AlertDialog>(1)
        list.adapter = object : BaseAdapter() {
            override fun getCount() = minOf(rows, Int.MAX_VALUE.toLong()).toInt()
            override fun getItem(position: Int): Any = position
            override fun getItemId(position: Int) = position.toLong()
            override fun getView(position: Int, convertView: View?, parent: ViewGroup): View {
                val tv = (convertView as? TextView) ?: TextView(this@MainActivity).apply {
                    typeface = Typeface.MONOSPACE
                    textSize = 12f
                    maxLines = 1
                    setPadding(pad, pad / 2, pad, pad / 2)
                }
                tv.text = line(rowCells(position.toLong()))
                return tv
            }
        }
        list.setOnItemClickListener { _, _, pos, _ ->
            val off = Native.tableRowOffset(h, pos.toLong())
            dialogHolder[0]?.dismiss()
            if (off >= 0 && h == S.handle) reveal(off)
        }
        val column = android.widget.LinearLayout(this).apply {
            orientation = android.widget.LinearLayout.VERTICAL
            addView(header, android.widget.LinearLayout.LayoutParams(totalW, ViewGroup.LayoutParams.WRAP_CONTENT))
            addView(list, android.widget.LinearLayout.LayoutParams(totalW, (resources.displayMetrics.heightPixels * 0.6).toInt()))
        }
        val hs = android.widget.HorizontalScrollView(this).apply { addView(column) }
        dialogHolder[0] = AlertDialog.Builder(this)
            .setTitle(getString(R.string.table_rows, rows, cols.size))
            .setView(hs)
            .setPositiveButton(R.string.csv_export) { _, _ -> chooseCsv() }
            .setNegativeButton(R.string.close, null)
            .show()
    }

    private fun chooseCsv() {
        val names = arrayOf(getString(R.string.csv_excel), getString(R.string.csv_comma))
        AlertDialog.Builder(this)
            .setTitle(R.string.csv_export)
            .setItems(names) { _, which ->
                csvSep = if (which == 0) ';'.code else ','.code
                val i = Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
                    addCategory(Intent.CATEGORY_OPENABLE)
                    type = "text/csv"
                    putExtra(Intent.EXTRA_TITLE, S.name.substringBeforeLast('.') + ".csv")
                }
                try {
                    @Suppress("DEPRECATION")
                    startActivityForResult(i, REQ_CSV)
                } catch (e: Exception) {
                    toast(getString(R.string.no_file_picker, e.message ?: ""))
                }
            }
            .setNegativeButton(R.string.cancel, null)
            .show()
    }

    private fun writeCsv(uri: Uri) {
        val h = S.handle
        if (h == 0L) return
        val pfd = try {
            contentResolver.openFileDescriptor(uri, "wt")
        } catch (_: Exception) {
            null
        } ?: try {
            contentResolver.openFileDescriptor(uri, "w")
        } catch (e: Exception) {
            toast(getString(R.string.csv_failed, e.message ?: ""))
            null
        } ?: return
        val fd = pfd.detachFd()
        val sep = csvSep
        val name = displayName(uri)
        showProgress(0)
        S.exec.execute {
            var err: String? = null
            try {
                Native.tableCsv(h, fd, sep, sep == ';'.code, Progress { _, d, t ->
                    ui.post {
                        current?.let { a ->
                            if (t > 0) {
                                val pm = (d * 1000 / t).toInt()
                                a.showProgress(pm)
                                a.status.text = a.getString(R.string.csv_progress, pm / 10)
                            }
                        }
                    }
                    true
                })
            } catch (e: Throwable) {
                err = e.message ?: e.toString()
            }
            ui.post {
                current?.let { a ->
                    a.hideProgress()
                    a.status.text = if (err == null) a.getString(R.string.csv_saved, name) else a.getString(R.string.csv_failed, err)
                    if (err == null) a.toast(a.getString(R.string.csv_saved, name)) else a.toast(a.getString(R.string.csv_failed, err))
                }
            }
        }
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

    // ---------------- поиск с заменой ----------------

    /** Записать документ с заменами во временный файл, потом спросить, куда его деть. */
    private fun startReplace() {
        val h = S.handle
        if (h == 0L) {
            toast(getString(R.string.open_first))
            return
        }
        val pattern = searchEdit.text.toString()
        if (pattern.isEmpty()) {
            searchEdit.requestFocus()
            return
        }
        if (S.busy || S.saving) {
            toast(getString(R.string.tab_busy))
            return
        }
        hideKeyboard()
        cancelSearch()
        var flags = 0
        if (chkRegex.isChecked) flags = flags or 1
        if (chkCase.isChecked) flags = flags or 2
        if (chkWord.isChecked) flags = flags or 4
        val sc = scope.selectedItemPosition
        val replacement = replaceEdit.text.toString()
        val dir = java.io.File(cacheDir, "edit").apply { mkdirs() }
        val tmp = java.io.File(dir, "replace-${System.currentTimeMillis()}")
        val pfd = try {
            ParcelFileDescriptor.open(tmp, ParcelFileDescriptor.MODE_WRITE_ONLY or ParcelFileDescriptor.MODE_CREATE or ParcelFileDescriptor.MODE_TRUNCATE)
        } catch (e: Exception) {
            toast(getString(R.string.save_failed, e.message ?: ""))
            return
        }
        val fd = pfd.detachFd()
        S.saving = true
        showProgress(0)
        status.text = getString(R.string.replace_running, 0)
        S.exec.execute {
            var n = -1L
            var err: String? = null
            try {
                n = Native.replaceAll(h, pattern, flags, sc, replacement, fd, Progress { _, d, t ->
                    val pm = if (t > 0) (minOf(d, t) * 1000 / t).toInt() else 0
                    ui.post { current?.let { a -> a.showProgress(pm); a.status.text = a.getString(R.string.replace_running, pm / 10) } }
                    true
                })
            } catch (e: Throwable) {
                err = e.message ?: e.toString()
            }
            ui.post {
                S.saving = false
                val a = current
                a?.hideProgress()
                a?.updateStatus()
                when {
                    err != null -> {
                        tmp.delete()
                        if (a != null) AlertDialog.Builder(a).setTitle(R.string.menu_replace).setMessage(err).setPositiveButton(R.string.ok, null).show()
                    }
                    n <= 0L -> {
                        tmp.delete()
                        a?.toast(a.getString(if (n == 0L) R.string.replace_none else R.string.replace_cancelled))
                    }
                    a == null || S.handle != h -> tmp.delete()
                    else -> a.askReplaceTarget(tmp, n)
                }
            }
        }
    }

    /** Замены готовы: записать в открытый файл, сохранить в новый или отменить. */
    private fun askReplaceTarget(tmp: java.io.File, n: Long) {
        val cantWrite = try { Native.editCheck(S.handle) } catch (_: Throwable) { null } ?: if (S.uri == null) "" else null
        val b = AlertDialog.Builder(this).setTitle(R.string.menu_replace)
            .setMessage(if (cantWrite == null) getString(R.string.replace_ask, n) else getString(R.string.replace_ask_copy, n, cantWrite))
            .setNeutralButton(R.string.replace_save_copy) { _, _ -> saveReplacedAs(tmp) }
            .setNegativeButton(R.string.cancel) { _, _ -> tmp.delete() }
            .setOnCancelListener { tmp.delete() }
        if (cantWrite == null) b.setPositiveButton(R.string.replace_write) { _, _ -> writeReplaced(tmp, n) }
        b.show()
    }

    private fun saveReplacedAs(tmp: java.io.File) {
        val xml = S.format == "XML"
        val dot = S.name.lastIndexOf('.')
        val name = if (dot > 0) S.name.substring(0, dot) + "-replaced" + S.name.substring(dot) else S.name + "-replaced"
        S.replaceTmp = tmp
        val i = Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = if (xml) "text/xml" else "application/json"
            putExtra(Intent.EXTRA_TITLE, name)
        }
        try {
            @Suppress("DEPRECATION")
            startActivityForResult(i, REQ_REPLACE_SAVE)
        } catch (e: Exception) {
            S.replaceTmp = null
            tmp.delete()
            toast(getString(R.string.no_file_picker, e.message ?: ""))
        }
    }

    private fun saveReplaced(tmp: java.io.File, uri: Uri) {
        val name = displayName(uri)
        S.exec.execute {
            val err = try {
                val out = contentResolver.openFileDescriptor(uri, "wt") ?: throw java.io.IOException()
                ParcelFileDescriptor.AutoCloseOutputStream(out).use { o -> tmp.inputStream().use { i -> i.copyTo(o, 1 shl 20) } }
                null
            } catch (e: Throwable) {
                e.message ?: e.toString()
            } finally {
                tmp.delete()
            }
            ui.post { current?.toast(if (err == null) getString(R.string.saved, name) else getString(R.string.save_failed, err)) }
        }
    }

    /** Подменить открытый файл результатом замены и открыть его заново. */
    private fun writeReplaced(tmp: java.io.File, n: Long) {
        val uri = S.uri ?: return tmp.let { it.delete(); Unit }
        val keep = S.selected?.let { Native.nodeOffset(S.handle, it.node) }?.takeIf { it >= 0 } ?: -3L
        val name = S.name
        S.saving = true
        closeDocument()
        S.exec.execute {
            val written = try {
                val out = contentResolver.openFileDescriptor(uri, "wt") ?: throw java.io.IOException()
                ParcelFileDescriptor.AutoCloseOutputStream(out).use { o -> tmp.inputStream().use { i -> i.copyTo(o, 1 shl 20) } }
                true
            } catch (_: Throwable) {
                false
            }
            ui.post {
                S.saving = false
                val target = if (written) {
                    tmp.delete()
                    uri
                } else {
                    Uri.fromFile(tmp)
                }
                current?.let { b ->
                    if (!written) {
                        S.pendingTextName = "$name *"
                        AlertDialog.Builder(b).setTitle(R.string.menu_replace).setMessage(R.string.edit_no_write_access)
                            .setPositiveButton(R.string.ok, null).show()
                    } else {
                        b.toast(b.getString(R.string.replace_written, n))
                    }
                    S.afterOpen = keep
                    b.openUri(target)
                }
            }
        }
    }

    private fun hideKeyboard() {
        val imm = getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
        imm.hideSoftInputFromWindow(searchEdit.windowToken, 0)
    }

    /** Подсказка в поле поиска: обычная или пример запроса JSONPath / XPath. */
    private fun updateSearchHint() {
        searchEdit.hint = when {
            scope.selectedItemPosition != 3 -> getString(R.string.search_hint)
            S.format == "XML" -> getString(R.string.hint_xpath)
            else -> getString(R.string.hint_jsonpath)
        }
    }

    private fun startSearch() {
        if (S.handle == 0L) {
            toast(getString(R.string.open_first))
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
        S.hitsTitle = getString(R.string.searching)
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
        val pct = if (total > 0) done * 100 / total else 0L
        S.hitsTitle = getString(R.string.searching_progress, pct.toInt(), S.hitCount)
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
            err != null -> getString(R.string.query_error)
            res == 1 -> getString(R.string.found_first, S.hitCount)
            res == 2 -> getString(R.string.stopped_found, S.hitCount)
            else -> getString(R.string.found, S.hitCount)
        }
        if (err != null) {
            AlertDialog.Builder(this).setTitle(R.string.query_error_title).setMessage(err).setPositiveButton(R.string.ok, null).show()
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
        val labels = listOf(getString(R.string.auto_detect)) + Native.encodings().split("\n")
        val cur = S.encoding?.let { labels.indexOf(it) } ?: 0
        AlertDialog.Builder(this)
            .setTitle(R.string.encoding_title)
            .setSingleChoiceItems(labels.toTypedArray(), cur) { d, which ->
                d.dismiss()
                S.encoding = if (which == 0) null else labels[which]
                S.uri?.let { openUri(it) }
            }
            .setNegativeButton(R.string.cancel, null)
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
            toast(getString(R.string.no_recent))
            return
        }
        AlertDialog.Builder(this)
            .setTitle(R.string.recent_files)
            .setItems(list.map { it.second }.toTypedArray()) { _, i -> openInTab(Uri.parse(list[i].first)) }
            .setNegativeButton(R.string.cancel, null)
            .show()
    }

    private fun describeUri(u: Uri?): String {
        if (u == null) return "none"
        val path = u.path ?: ""
        return "${u.scheme}://${u.authority ?: ""}/…${path.takeLast(40)}"
    }

    private fun coreVersion(): String = try {
        Native.version()
    } catch (_: Throwable) {
        "?"
    }

    /** Справка: все функции на языке интерфейса (assets/help/<язык>.txt), строки «# …» — заголовки. */
    private fun showHelp() {
        val text = try {
            assets.open(getString(R.string.help_asset)).bufferedReader().use { it.readText() }
        } catch (e: Exception) {
            toast(e.message ?: e.toString())
            return
        }
        val sb = android.text.SpannableStringBuilder()
        var title = "JView"
        text.lines().forEachIndexed { i, line ->
            if (line.startsWith("# ")) {
                val h = line.removePrefix("# ")
                if (i == 0) {
                    title = "$h ${appVersion()}"
                    return@forEachIndexed
                }
                val st = sb.length
                sb.append(h).append("\n")
                sb.setSpan(android.text.style.StyleSpan(Typeface.BOLD), st, st + h.length, 0)
                sb.setSpan(android.text.style.RelativeSizeSpan(1.15f), st, st + h.length, 0)
            } else if (line.isNotBlank()) {
                sb.append(line).append("\n\n")
            }
        }
        val pad = (16 * resources.displayMetrics.density).toInt()
        val tv = TextView(this).apply {
            setText(sb.trimEnd())
            setTextIsSelectable(true)
            textSize = 15f
            setPadding(pad, pad / 2, pad, pad)
        }
        val scroll = android.widget.ScrollView(this).apply { addView(tv) }
        AlertDialog.Builder(this).setTitle(title).setView(scroll).setPositiveButton(R.string.ok, null).show()
    }

    // ---------------- проверка обновлений ----------------

    private fun today(): Long = System.currentTimeMillis() / 86_400_000L

    private fun versionParts(v: String): List<Long> =
        v.trim().trimStart('v', 'V').split('.', '-', '+').map { it.toLongOrNull() }.takeWhile { it != null }.map { it!! }

    /** latest новее current (по числам: 0.10.0 > 0.9.3). */
    private fun isNewer(latest: String, current: String): Boolean {
        val a = versionParts(latest).toMutableList()
        val b = versionParts(current).toMutableList()
        if (a.isEmpty()) return false
        while (a.size < b.size) a.add(0)
        while (b.size < a.size) b.add(0)
        for (i in a.indices) if (a[i] != b[i]) return a[i] > b[i]
        return false
    }

    /** Номер последней версии на GitHub; при запуске — раз в день, о той же версии — один раз. */
    private fun checkUpdates(manual: Boolean) {
        if (S.updateRunning) return
        S.updateRunning = true
        if (manual) status.text = getString(R.string.update_checking)
        Thread {
            var latest: String? = null
            var err: String? = null
            try {
                val conn = java.net.URL(UPDATE_API).openConnection() as java.net.HttpURLConnection
                conn.connectTimeout = 15000
                conn.readTimeout = 15000
                conn.setRequestProperty("User-Agent", "JView/${appVersion()}")
                conn.setRequestProperty("Accept", "application/vnd.github+json")
                if (conn.responseCode >= 400) throw java.io.IOException(getString(R.string.http_error, conn.responseCode))
                val text = conn.inputStream.use { it.readBytes().toString(Charsets.UTF_8) }
                latest = JSONObject(text).optString("tag_name").trim().trimStart('v', 'V').ifEmpty { null }
                if (latest == null) err = "tag_name"
            } catch (e: Throwable) {
                err = e.message ?: e.toString()
            }
            ui.post {
                S.updateRunning = false
                val a = current ?: return@post
                a.onUpdateChecked(manual, latest, err)
            }
        }.start()
    }

    private fun onUpdateChecked(manual: Boolean, latest: String?, err: String?) {
        if (manual) updateStatus()
        val cur = appVersion()
        if (latest == null) {
            if (manual) AlertDialog.Builder(this).setTitle(R.string.menu_updates).setMessage(getString(R.string.update_failed, err ?: ""))
                .setPositiveButton(R.string.ok, null).show()
            return
        }
        val newer = isNewer(latest, cur)
        val seen = Settings.updateSeen(this) == latest
        Settings.setUpdateChecked(this, today(), if (newer) latest else Settings.updateSeen(this))
        if (newer && (manual || !seen)) {
            AlertDialog.Builder(this).setTitle(R.string.update_title)
                .setMessage(getString(R.string.update_available, latest, cur, UPDATE_PAGE))
                .setPositiveButton(R.string.update_open) { _, _ ->
                    try {
                        startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(UPDATE_PAGE)))
                    } catch (_: Exception) {
                        toast(UPDATE_PAGE)
                    }
                }
                .setNegativeButton(R.string.update_later, null).show()
        } else if (manual) {
            AlertDialog.Builder(this).setTitle(R.string.menu_updates).setMessage(getString(R.string.update_latest, cur))
                .setPositiveButton(R.string.ok, null).show()
        }
    }

    private fun about() {
        var text = getString(R.string.about_text, appVersion(), coreVersion())
        if (S.diag.isNotEmpty()) text += "\n\n" + getString(R.string.diag_title) + "\n" + S.diag
        AlertDialog.Builder(this)
            .setTitle("JView ${appVersion()}")
            .setMessage(text)
            .setPositiveButton(R.string.ok, null)
            .setNeutralButton(R.string.copy) { _, _ -> copy("JView ${appVersion()}\n${S.diag}", getString(R.string.copied)) }
            .show()
    }

    private fun chooseLanguage() {
        val names = listOf(getString(R.string.lang_auto)) + Settings.LANG_NAMES
        val cur = Settings.LANGS.indexOf(Settings.lang(this)) + 1
        AlertDialog.Builder(this)
            .setTitle(R.string.language_title)
            .setSingleChoiceItems(names.toTypedArray(), cur) { d, which ->
                d.dismiss()
                Settings.setLang(this, if (which == 0) "" else Settings.LANGS[which - 1])
                recreate()
            }
            .setNegativeButton(R.string.cancel, null)
            .show()
    }

    private fun chooseTheme() {
        val names = listOf(getString(R.string.theme_auto), getString(R.string.theme_light), getString(R.string.theme_dark))
        val cur = Settings.THEMES.indexOf(Settings.theme(this)).coerceAtLeast(0)
        AlertDialog.Builder(this)
            .setTitle(R.string.theme_title)
            .setSingleChoiceItems(names.toTypedArray(), cur) { d, which ->
                d.dismiss()
                Settings.setTheme(this, Settings.THEMES[which])
                recreate()
            }
            .setNegativeButton(R.string.cancel, null)
            .show()
    }

    // ---------------- отрисовка ----------------

    private fun refreshAll() {
        val hasDoc = S.handle != 0L
        tree.visibility = if (hasDoc) View.VISIBLE else View.GONE
        empty.visibility = if (hasDoc || S.busy) View.GONE else View.VISIBLE
        searchBar.visibility = if (S.searchVisible) View.VISIBLE else View.GONE
        replaceRow.visibility = if (S.searchVisible && S.replaceVisible) View.VISIBLE else View.GONE
        hitsPanel.visibility = if (S.hitsVisible) View.VISIBLE else View.GONE
        btnStop.visibility = if (S.searchRunning) View.VISIBLE else View.GONE
        hitsTitle.text = S.hitsTitle
        if (hasDoc) title = S.name else if (!S.busy) title = "JView"
        updateTabs()
        updateSearchHint()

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
        packageManager.getPackageInfo(packageName, 0).versionName ?: coreVersion()
    } catch (_: Exception) {
        coreVersion()
    }

    private fun toast(s: String) = Toast.makeText(this, s, Toast.LENGTH_SHORT).show()

    @Suppress("DEPRECATION")
    private fun colorOf(id: Int): Int = resources.getColor(id)

    private fun humanSize(n: Long): String = when {
        n >= 1L shl 30 -> getString(R.string.size_gb, n / 1073741824.0)
        n >= 1L shl 20 -> getString(R.string.size_mb, n / 1048576.0)
        n >= 1L shl 10 -> getString(R.string.size_kb, n / 1024.0)
        else -> getString(R.string.size_b, n)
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
            label.text = if (it.offset >= 0 && S.marks.contains(it.offset)) "★ ${it.label}" else it.label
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
