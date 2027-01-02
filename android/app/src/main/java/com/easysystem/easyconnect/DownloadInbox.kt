package com.easysystem.easyconnect

import android.content.ContentValues
import android.content.Context
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import android.webkit.MimeTypeMap
import java.io.File

/** Only the native receiver writes here. In-progress QUIC files live under staging directories. */
internal object DownloadInbox {
    fun spool(context: Context) = File(context.filesDir, "download-outbox")

    @Synchronized
    fun publish(context: Context): Int {
        val root = spool(context)
        if (!root.isDirectory) return 0
        var saved = 0
        var failed = false
        root.walkTopDown().onEnter { it == root || !it.name.startsWith(".easyconnect-staging-") }
            .filter { it.isFile }.forEach { file ->
                val relative = file.relativeTo(root)
                runCatching {
                    if (Build.VERSION.SDK_INT >= 29) publishModern(context, file, relative)
                    else publishLegacy(file, relative)
                    check(file.delete())
                    saved++
                }.onFailure { failed = true }
            }
        check(!failed) { "Some files are still in EasyConnect. Check Downloads access and available space." }
        return saved
    }

    @androidx.annotation.RequiresApi(29)
    private fun publishModern(context: Context, file: File, relative: File) {
        val resolver = context.contentResolver
        val name = file.name
        val type = MimeTypeMap.getSingleton().getMimeTypeFromExtension(file.extension.lowercase())
            ?: "application/octet-stream"
        val values = ContentValues().apply {
            put(MediaStore.MediaColumns.DISPLAY_NAME, name)
            put(MediaStore.MediaColumns.MIME_TYPE, type)
            put(MediaStore.MediaColumns.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS + "/" + relative.parent.orEmpty())
            put(MediaStore.MediaColumns.IS_PENDING, 1)
        }
        val uri = checkNotNull(resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values))
        try {
            checkNotNull(resolver.openOutputStream(uri, "w")).use { out ->
                file.inputStream().use { input -> check(input.copyTo(out, 256 * 1024) == file.length()) }
            }
            values.clear()
            values.put(MediaStore.MediaColumns.IS_PENDING, 0)
            check(resolver.update(uri, values, null, null) == 1)
        } catch (e: Exception) {
            resolver.delete(uri, null, null)
            throw e
        }
    }

    @Suppress("DEPRECATION")
    private fun publishLegacy(file: File, relative: File) {
        val root = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS)
        val folder = File(root, relative.parent.orEmpty())
        folder.mkdirs()
        require(folder.canonicalFile.toPath().startsWith(root.canonicalFile.toPath()))
        var target = File(folder, file.name)
        var i = 2
        while (!target.createNewFile()) {
            val suffix = file.name.removePrefix(file.nameWithoutExtension)
            target = File(folder, "${file.nameWithoutExtension} (${i++})$suffix")
        }
        try {
            target.outputStream().use { out -> file.inputStream().use { it.copyTo(out, 256 * 1024) } }
        } catch (e: Exception) {
            target.delete()
            throw e
        }
    }
}
