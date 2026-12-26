package com.gooseberrydevelopment.pinepods.network

import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.database.Cursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.util.Log
import java.io.File
import java.io.FileNotFoundException
import java.io.IOException
import java.security.MessageDigest
import java.util.concurrent.ConcurrentHashMap

/**
 * Artwork from the user's server for Android Auto, which loads icons in its own process
 * and so can't send the custom headers or follow a change of address. Only pictures the
 * app itself listed can be opened.
 */
class ArtworkProvider : ContentProvider() {
    override fun onCreate(): Boolean = true

    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
        if (mode != "r") throw SecurityException("Read only")
        val id = uri.lastPathSegment?.takeIf { ID.matches(it) } ?: throw FileNotFoundException()
        val directory = File(context!!.cacheDir, "car_artwork").apply { mkdirs() }
        // The caller's text only picks a file; it never becomes a path.
        val file = directory.listFiles()?.firstOrNull { it.name == id } ?: run {
            val url = listed[id] ?: throw FileNotFoundException()
            try {
                File(directory, idOf(url)).also { download(url, it) }
            } catch (e: IOException) {
                Log.w("ArtworkProvider", "Could not load artwork: ${e.javaClass.simpleName}")
                throw FileNotFoundException()
            }
        }
        return ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)
    }

    private fun download(url: String, target: File) {
        val connection = ServerConnection.open(ServerConnection.route(url))
        val partial = File.createTempFile("artwork", null, target.parentFile)
        try {
            if (connection.responseCode != 200) throw IOException("HTTP ${connection.responseCode}")
            partial.outputStream().use { out ->
                connection.inputStream.use { input ->
                    val buffer = ByteArray(16 * 1024)
                    var total = 0L
                    while (true) {
                        val read = input.read(buffer)
                        if (read == -1) break
                        total += read
                        if (total > MAX_BYTES) throw IOException("Artwork too large")
                        out.write(buffer, 0, read)
                    }
                }
            }
            if (!partial.renameTo(target)) throw IOException("Could not save artwork")
        } finally {
            partial.delete()
            connection.disconnect()
        }
    }

    override fun getType(uri: Uri): String = "image/*"
    override fun query(u: Uri, p: Array<String>?, s: String?, a: Array<String>?, o: String?): Cursor? = null
    override fun insert(uri: Uri, values: ContentValues?): Uri? = null
    override fun delete(uri: Uri, selection: String?, selectionArgs: Array<String>?): Int = 0
    override fun update(uri: Uri, values: ContentValues?, selection: String?, selectionArgs: Array<String>?): Int = 0

    companion object {
        private const val MAX_BYTES = 10L * 1024 * 1024
        private val ID = Regex("[0-9a-f]{64}")
        private val listed = ConcurrentHashMap<String, String>()

        private fun idOf(url: String): String =
            MessageDigest.getInstance("SHA-256").digest(url.toByteArray()).joinToString("") { "%02x".format(it) }

        /** [url] as an icon Android Auto can load. */
        fun iconUri(context: Context, url: String): Uri {
            if (!ServerConnection.handles(url)) return Uri.parse(url)
            val id = idOf(url)
            listed[id] = url
            return Uri.Builder().scheme("content").authority("${context.packageName}.artwork").appendPath(id).build()
        }
    }
}
