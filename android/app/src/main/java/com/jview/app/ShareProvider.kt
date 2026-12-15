package com.jview.app

import android.content.ContentProvider
import android.content.ContentValues
import android.database.Cursor
import android.database.MatrixCursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import java.io.File
import java.io.FileNotFoundException

/**
 * Отдаёт другим программам файлы из кэша JView («Поделиться», «Открыть в другой программе»).
 * Адрес: content://com.jview.app.share/<путь внутри cacheDir>?n=<имя для показа>.
 * Только чтение, только файлы внутри cacheDir, доступ — по временному разрешению из Intent.
 */
class ShareProvider : ContentProvider() {
    companion object {
        const val AUTHORITY = "com.jview.app.share"

        fun uriFor(ctx: android.content.Context, f: File, displayName: String): Uri {
            val rel = f.canonicalPath.removePrefix(ctx.cacheDir.canonicalPath).trimStart('/')
            return Uri.Builder().scheme("content").authority(AUTHORITY).path(rel)
                .appendQueryParameter("n", displayName).build()
        }

        fun mimeOf(name: String, xml: Boolean): String {
            val n = name.lowercase()
            return when {
                n.endsWith(".gz") -> "application/gzip"
                n.endsWith(".zip") -> "application/zip"
                n.endsWith(".ndjson") || n.endsWith(".jsonl") -> "application/x-ndjson"
                xml || n.endsWith(".xml") -> "text/xml"
                else -> "application/json"
            }
        }
    }

    override fun onCreate() = true

    private fun fileOf(uri: Uri): File {
        val ctx = context ?: throw FileNotFoundException()
        val root = ctx.cacheDir.canonicalFile
        val f = File(root, uri.path ?: "").canonicalFile
        if (!f.path.startsWith(root.path + File.separator) || !f.isFile) throw FileNotFoundException(uri.toString())
        return f
    }

    private fun nameOf(uri: Uri): String = uri.getQueryParameter("n")?.takeIf { it.isNotBlank() } ?: fileOf(uri).name

    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
        if (mode != "r") throw SecurityException("read only")
        return ParcelFileDescriptor.open(fileOf(uri), ParcelFileDescriptor.MODE_READ_ONLY)
    }

    override fun query(uri: Uri, projection: Array<out String>?, selection: String?, selectionArgs: Array<out String>?, sortOrder: String?): Cursor {
        val f = fileOf(uri)
        val cols = projection?.filter { it == OpenableColumns.DISPLAY_NAME || it == OpenableColumns.SIZE }?.toTypedArray()
            ?: arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)
        val row = cols.map { if (it == OpenableColumns.SIZE) f.length() else nameOf(uri) }.toTypedArray()
        return MatrixCursor(cols, 1).apply { addRow(row) }
    }

    override fun getType(uri: Uri): String = mimeOf(nameOf(uri), false)

    override fun insert(uri: Uri, values: ContentValues?): Uri? = null
    override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?) = 0
    override fun update(uri: Uri, values: ContentValues?, selection: String?, selectionArgs: Array<out String>?) = 0
}
