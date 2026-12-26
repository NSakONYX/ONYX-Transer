package app.onyxtransfer.mobile

import android.content.ContentResolver
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Environment
import android.os.ParcelFileDescriptor
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import java.io.IOException

/** An error with a text for the user. */
class UserException(message: String) : IOException(message)

/** Reads what the user has selected and saves what has been received, only by content URIs. */
class Documents(private val context: Context) {
  private val resolver: ContentResolver get() = context.contentResolver

  /** Describe documents for the core. Whoever shares them must not choose a private file. */
  fun describe(uris: List<Uri>): JSArray {
    val documents = JSArray()
    for (uri in uris.distinct()) {
      if (uri.scheme != ContentResolver.SCHEME_CONTENT || uri.authority?.startsWith(context.packageName) == true) {
        continue
      }
      var name: String? = null
      var size: Long? = null
      try {
        val columns = arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)
        resolver.query(uri, columns, null, null, null)?.use { cursor ->
          if (cursor.moveToFirst()) {
            name = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
              .takeIf { it >= 0 && !cursor.isNull(it) }?.let(cursor::getString)
            size = cursor.getColumnIndex(OpenableColumns.SIZE)
              .takeIf { it >= 0 && !cursor.isNull(it) }?.let(cursor::getLong)
          }
        }
      } catch (_: Exception) {
        // Opening the document shows later whether it can be used.
      }
      documents.put(JSObject().apply {
        put("uri", uri.toString())
        put("name", name ?: uri.lastPathSegment ?: "file")
        size?.takeIf { it >= 0 }?.let { put("bytes", it) }
      })
    }
    return documents
  }

  /** Keep the access to picked documents, so an interrupted transfer can continue later. */
  fun keepAccess(uris: List<Uri>) {
    for (uri in uris) {
      try {
        resolver.takePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION)
      } catch (_: SecurityException) {
        // The access then ends with the app.
      }
    }
  }

  fun release(uri: Uri) {
    try {
      resolver.releasePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION)
    } catch (_: SecurityException) {
      // Shared documents have no lasting permission.
    }
  }

  private fun descriptor(uri: Uri, mode: String): Int = try {
    resolver.openFileDescriptor(uri, mode)?.detachFd()
  } catch (_: SecurityException) {
    throw UserException("The app has no access to this file any more. Select it again.")
  } ?: throw UserException("The app that provides this file does not answer.")

  fun open(uri: Uri): Int = descriptor(uri, "r")

  /** Create a file that others do not see as a complete one yet. */
  fun beginExport(target: SaveTargetArgs, name: String): Pair<Uri, Int> {
    val uri = if (target.isDownloads) createDownload(name) else createDocument(target.folder(), name)
    try {
      return Pair(uri, descriptor(uri, "w"))
    } catch (error: Exception) {
      discard(uri)
      throw error
    }
  }

  private fun createDownload(name: String): Uri {
    val values = ContentValues().apply {
      put(MediaStore.Downloads.DISPLAY_NAME, name)
      put(MediaStore.Downloads.MIME_TYPE, mimeType(name))
      put(MediaStore.Downloads.RELATIVE_PATH, "${Environment.DIRECTORY_DOWNLOADS}/$FOLDER")
      put(MediaStore.Downloads.IS_PENDING, 1)
    }
    return resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
      ?: throw UserException("Android did not create a file in the downloads.")
  }

  private fun createDocument(tree: Uri, name: String): Uri {
    val folder = DocumentsContract.buildDocumentUriUsingTree(tree, DocumentsContract.getTreeDocumentId(tree))
    val uri = try {
      // Without a known type, the provider does not add an extension of its own.
      DocumentsContract.createDocument(resolver, folder, UNKNOWN_TYPE, ".onyx-$name.part")
    } catch (_: SecurityException) {
      throw UserException("The app has no access to the save folder any more. Choose it again in the settings.")
    } catch (_: IllegalArgumentException) {
      throw UserException("The save folder does not exist any more. Choose another one in the settings.")
    } ?: throw UserException("The save folder did not accept a new file.")
    val flags = resolver.query(uri, arrayOf(Document.COLUMN_FLAGS), null, null, null)?.use {
      if (it.moveToFirst()) it.getInt(0) else 0
    } ?: 0
    if (flags and Document.FLAG_SUPPORTS_RENAME == 0) {
      discard(uri)
      throw UserException("Files in this folder cannot be renamed, so incomplete files would look complete. Choose another folder in the settings.")
    }
    return uri
  }

  /** Give a complete file its name. Android numbers the name if another file has it. */
  fun finishExport(target: SaveTargetArgs, uri: Uri, name: String): Pair<Uri, String> {
    if (target.isDownloads) {
      val values = ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }
      if (resolver.update(uri, values, null, null) != 1) {
        throw UserException("Android did not save the file in the downloads.")
      }
      return Pair(uri, displayName(uri) ?: name)
    }
    val (stem, extension) = splitName(name)
    for (number in 0..999) {
      val candidate = if (number == 0) name else "$stem ($number)$extension"
      if (existsBeside(target.folder(), candidate)) {
        continue
      }
      val renamed = DocumentsContract.renameDocument(resolver, uri, candidate) ?: uri
      return Pair(renamed, displayName(renamed) ?: candidate)
    }
    throw UserException("The save folder has too many files with this name.")
  }

  private fun existsBeside(tree: Uri, name: String): Boolean {
    val children = DocumentsContract.buildChildDocumentsUriUsingTree(tree, DocumentsContract.getTreeDocumentId(tree))
    resolver.query(children, arrayOf(Document.COLUMN_DISPLAY_NAME), null, null, null)?.use { cursor ->
      while (cursor.moveToNext()) {
        if (name.equals(cursor.getString(0), ignoreCase = true)) return true
      }
    }
    return false
  }

  fun discard(uri: Uri) {
    try {
      if (DocumentsContract.isDocumentUri(context, uri)) {
        DocumentsContract.deleteDocument(resolver, uri)
      } else {
        resolver.delete(uri, null, null)
      }
    } catch (_: Exception) {
      // Android deletes unfinished downloads itself after some days.
    }
  }

  private fun displayName(uri: Uri): String? =
    resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
      if (it.moveToFirst()) it.getString(0) else null
    }

  fun folderName(tree: Uri): String? =
    displayName(DocumentsContract.buildDocumentUriUsingTree(tree, DocumentsContract.getTreeDocumentId(tree)))

  fun keepFolder(tree: Uri) {
    resolver.takePersistableUriPermission(
      tree,
      Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION
    )
  }

  fun mimeType(name: String): String {
    val extension = splitName(name).second.removePrefix(".").lowercase()
    return MimeTypeMap.getSingleton().getMimeTypeFromExtension(extension) ?: UNKNOWN_TYPE
  }

  private fun splitName(name: String): Pair<String, String> {
    val dot = name.lastIndexOf('.')
    return if (dot > 0) Pair(name.substring(0, dot), name.substring(dot)) else Pair(name, "")
  }

  /** Let the core own the descriptor, or close it if the core never gets it. */
  fun close(descriptor: Int) {
    ParcelFileDescriptor.adoptFd(descriptor).close()
  }

  companion object {
    const val FOLDER = "ONYX Transfer"
    private const val UNKNOWN_TYPE = "application/octet-stream"
  }
}
