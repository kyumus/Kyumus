package io.github.kyumus.playback

import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.database.Cursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import java.io.File
import java.io.FileNotFoundException

/**
 * Hands covers to Android Auto, which draws its own screens in another
 * app and can't open Kyumus's files. It serves only the cover cache,
 * read-only: covers are small JPEGs made from the music's own art.
 */
class CoverProvider : ContentProvider() {
    private lateinit var root: File

    override fun onCreate(): Boolean {
        root = coverDir(context!!).canonicalFile
        return true
    }

    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
        if (mode != "r") throw SecurityException("Covers are read-only")
        val f = File(root, uri.path.orEmpty()).canonicalFile
        // Nothing outside the cover cache, whatever the path says.
        if (!f.path.startsWith(root.path + File.separator) || !f.isFile) throw FileNotFoundException(uri.toString())
        return ParcelFileDescriptor.open(f, ParcelFileDescriptor.MODE_READ_ONLY)
    }

    override fun getType(uri: Uri) = "image/jpeg"
    override fun query(u: Uri, p: Array<out String>?, s: String?, a: Array<out String>?, o: String?): Cursor? = null
    override fun insert(uri: Uri, values: ContentValues?): Uri? = null
    override fun delete(uri: Uri, s: String?, a: Array<out String>?) = 0
    override fun update(uri: Uri, v: ContentValues?, s: String?, a: Array<out String>?) = 0

    companion object {
        fun coverDir(context: Context) = File(context.noBackupFilesDir, "covers")

        /** The content URI for a cached cover's [path], or null if it isn't one. */
        fun uri(context: Context, path: String?): Uri? {
            path ?: return null
            val root = coverDir(context).path + File.separator
            if (!path.startsWith(root)) return null
            return Uri.Builder().scheme("content").authority("${context.packageName}.covers")
                .path(path.removePrefix(root)).build()
        }
    }
}
