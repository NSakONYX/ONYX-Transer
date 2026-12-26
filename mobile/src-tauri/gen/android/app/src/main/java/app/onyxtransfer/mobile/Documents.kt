package app.onyxtransfer.mobile

import android.content.ContentResolver
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.database.Cursor
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.SystemClock
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import java.io.File
import java.io.IOException
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

/** An error with a text for the user. */
class UserException(message: String) : IOException(message)

/** A folder that is being saved. It has no path, so the directories in it are remembered. */
private class OpenFolder(root: Uri, val atomic: Boolean) {
  val directories = ConcurrentHashMap(mapOf("" to root))
}

/** Reads what the user has selected and saves what has been received. */
class Documents(private val context: Context) {
  private val resolver: ContentResolver get() = context.contentResolver
  private val openFolders = ConcurrentHashMap<String, OpenFolder>()

  /**
   * Describe documents for the core. Whoever shares them must not choose a private file, and
   * has to give access to what they share. Everything else is missing in the result.
   */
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
            name = cursor.text(OpenableColumns.DISPLAY_NAME)
            size = cursor.number(OpenableColumns.SIZE)
          }
        }
      } catch (_: SecurityException) {
        continue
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

  /** Keep the access to what was picked, so an interrupted transfer can continue later. */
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
    // Shared documents have no lasting permission.
    val held = resolver.persistedUriPermissions.find { it.uri == uri } ?: return
    var flags = 0
    if (held.isReadPermission) flags = flags or Intent.FLAG_GRANT_READ_URI_PERMISSION
    if (held.isWritePermission) flags = flags or Intent.FLAG_GRANT_WRITE_URI_PERMISSION
    try {
      resolver.releasePersistableUriPermission(uri, flags)
    } catch (_: SecurityException) {
      // It has just been taken away.
    }
  }

  private fun descriptor(uri: Uri, mode: String): Int = try {
    resolver.openFileDescriptor(uri, mode)?.detachFd()
  } catch (_: SecurityException) {
    throw UserException("The app has no access to this file any more. Select it again.")
  } ?: throw UserException("The app that provides this file does not answer.")

  fun open(uri: Uri): Int = descriptor(uri, "r")

  // Folders that are sent

  fun openNode(tree: Uri, id: String): Int = open(DocumentsContract.buildDocumentUriUsingTree(tree, id))

  /** List a directory of a selected folder. An incomplete list must not look like a complete one. */
  fun list(tree: Uri, directory: String?): JSArray {
    val children = DocumentsContract.buildChildDocumentsUriUsingTree(
      tree, directory ?: DocumentsContract.getTreeDocumentId(tree)
    )
    val deadline = SystemClock.elapsedRealtime() + LOADING_TIME
    while (true) {
      val cursor = try {
        resolver.query(children, NODE_COLUMNS, null, null, null)
      } catch (_: SecurityException) {
        throw UserException("The app has no access to this folder any more. Select it again.")
      } catch (_: IllegalArgumentException) {
        throw UserException("This folder has been moved or deleted.")
      } ?: throw UserException("The app that provides this folder does not answer.")
      cursor.use {
        it.extras?.getString(DocumentsContract.EXTRA_ERROR)?.let { error -> throw UserException(error) }
        if (it.extras?.getBoolean(DocumentsContract.EXTRA_LOADING) != true) return nodes(it)
      }
      // A cloud storage answers first with what it knows and loads the rest.
      if (SystemClock.elapsedRealtime() > deadline) {
        throw UserException("The app that provides this folder takes too long to load it.")
      }
      Thread.sleep(LOADING_INTERVAL)
    }
  }

  private fun nodes(cursor: Cursor) = JSArray().apply {
    while (cursor.moveToNext()) {
      val type = cursor.text(Document.COLUMN_MIME_TYPE)
      val flags = cursor.number(Document.COLUMN_FLAGS) ?: 0
      put(JSObject().apply {
        put("id", cursor.text(Document.COLUMN_DOCUMENT_ID) ?: "")
        put("name", cursor.text(Document.COLUMN_DISPLAY_NAME) ?: "")
        put("directory", type == Document.MIME_TYPE_DIR)
        cursor.number(Document.COLUMN_SIZE)?.takeIf { it >= 0 }?.let { put("bytes", it) }
        put("modified", cursor.number(Document.COLUMN_LAST_MODIFIED) ?: 0)
        put("isVirtual", flags and Document.FLAG_VIRTUAL_DOCUMENT.toLong() != 0L)
      })
    }
  }

  // Files that are received

  /** Create a file that others do not see as a complete one yet. */
  fun beginExport(target: SaveTargetArgs, name: String): Pair<Uri, Int> {
    val uri = if (target.isDownloads) {
      createDownload(name)
    } else {
      // Without a known type, the provider does not add an extension of its own.
      createTemporary(target.folder(), UNKNOWN_TYPE)
        ?: throw UserException("Files in this folder cannot be renamed, so incomplete files would look complete. Choose another folder in the settings.")
    }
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
      put(MediaStore.Downloads.RELATIVE_PATH, DOWNLOADS)
      put(MediaStore.Downloads.IS_PENDING, 1)
    }
    return resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
      ?: throw UserException("Android did not create a file in the downloads.")
  }

  private fun create(folder: Uri, type: String, name: String): Uri = try {
    DocumentsContract.createDocument(resolver, folder, type, name)
  } catch (_: SecurityException) {
    throw UserException("The app has no access to the save folder any more. Choose it again in the settings.")
  } catch (_: IllegalArgumentException) {
    throw UserException("The save folder does not exist any more. Choose another one in the settings.")
  } ?: throw UserException("The save folder did not accept a new file.")

  /** Nothing if the provider could not give it the final name later. */
  private fun createTemporary(tree: Uri, type: String): Uri? {
    val uri = create(rootOf(tree), type, temporaryName())
    val flags = resolver.query(uri, arrayOf(Document.COLUMN_FLAGS), null, null, null)?.use {
      if (it.moveToFirst()) it.getInt(0) else 0
    } ?: 0
    if (flags and Document.FLAG_SUPPORTS_RENAME != 0) return uri
    discard(uri)
    return null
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
    return rename(target.folder(), uri, stem, extension)
  }

  private fun rename(tree: Uri, uri: Uri, stem: String, extension: String): Pair<Uri, String> {
    val names = namesIn(tree)
    val name = freeName(stem, extension) { it.lowercase() in names }
    val renamed = DocumentsContract.renameDocument(resolver, uri, name) ?: uri
    return Pair(renamed, displayName(renamed) ?: name)
  }

  private fun freeName(stem: String, extension: String, taken: (String) -> Boolean): String =
    (0..999).asSequence()
      .map { if (it == 0) "$stem$extension" else "$stem ($it)$extension" }
      .find { !taken(it) }
      ?: throw UserException("The save folder has too many entries with this name.")

  /** The names in a chosen folder in lower case, because some disks ignore the case. */
  private fun namesIn(tree: Uri): Set<String> {
    val names = HashSet<String>()
    val children = DocumentsContract.buildChildDocumentsUriUsingTree(tree, DocumentsContract.getTreeDocumentId(tree))
    resolver.query(children, arrayOf(Document.COLUMN_DISPLAY_NAME), null, null, null)?.use { cursor ->
      while (cursor.moveToNext()) cursor.getString(0)?.let { names.add(it.lowercase()) }
    }
    return names
  }

  fun takenNames(target: SaveTargetArgs, names: List<String>): List<String> {
    if (!target.isDownloads) {
      val existing = namesIn(target.folder())
      return names.filter { it.lowercase() in existing }
    }
    if (Build.VERSION.SDK_INT >= 30) {
      val folder = downloads()
      return names.filter { File(folder, it).exists() }
    }
    // Without paths, the app only learns about its own files.
    val existing = HashSet<String>()
    resolver.query(
      MediaStore.Downloads.EXTERNAL_CONTENT_URI, arrayOf(MediaStore.Downloads.DISPLAY_NAME),
      "${MediaStore.Downloads.RELATIVE_PATH} = ?", arrayOf("$DOWNLOADS/"), null
    )?.use { cursor ->
      while (cursor.moveToNext()) cursor.getString(0)?.let { existing.add(it.lowercase()) }
    }
    return names.filter { it.lowercase() in existing }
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

  // Folders that are received

  /**
   * Create an empty folder that gets its name later. Since Android 11, an app can use paths in the
   * downloads for what it has created there. All other places are only known by their documents.
   */
  fun beginFolder(target: SaveTargetArgs, name: String) = JSObject().apply {
    if (target.isDownloads) {
      if (Build.VERSION.SDK_INT < 30) {
        throw UserException("Android 10 cannot save folders in the downloads. Choose another folder in the settings and save again.")
      }
      val folder = File(downloads(), temporaryName())
      if (!folder.mkdirs()) throw UserException("Android did not create a folder in the downloads.")
      put("uri", Uri.fromFile(folder).toString())
      put("path", folder.path)
      put("atomic", true)
    } else {
      val tree = target.folder()
      val temporary = createTemporary(tree, Document.MIME_TYPE_DIR)
      val uri = temporary ?: run {
        val names = namesIn(tree)
        create(rootOf(tree), Document.MIME_TYPE_DIR, freeName(name, "") { it.lowercase() in names })
      }
      openFolders[uri.toString()] = OpenFolder(uri, temporary != null)
      put("uri", uri.toString())
      put("atomic", temporary != null)
    }
  }

  fun addDirectory(folder: String, path: String) {
    val open = openFolder(folder)
    open.directories[path] = createExactly(open, path, Document.MIME_TYPE_DIR)
  }

  fun addFile(folder: String, path: String): Pair<Uri, Int> {
    val uri = createExactly(openFolder(folder), path, UNKNOWN_TYPE)
    return Pair(uri, descriptor(uri, "w"))
  }

  private fun openFolder(folder: String) =
    openFolders[folder] ?: throw UserException("The folder is not being saved any more.")

  /** Providers may change a name, but then the folder would not be the one that was sent. */
  private fun createExactly(folder: OpenFolder, path: String, type: String): Uri {
    val name = path.substringAfterLast('/')
    val parent = folder.directories[path.substringBeforeLast('/', "")]
      ?: throw UserException("The folder is not complete.")
    val uri = create(parent, type, name)
    if (displayName(uri) != name) {
      throw UserException("The save folder cannot store the name “$name”. Choose another folder in the settings.")
    }
    return uri
  }

  fun finishFolder(target: SaveTargetArgs, uri: Uri, name: String): Pair<Uri, String> {
    if (target.isDownloads) {
      val parent = downloads()
      val free = freeName(name, "") { File(parent, it).exists() }
      val folder = File(parent, free)
      if (!File(uri.path!!).renameTo(folder)) {
        throw UserException("Android did not give the folder its name.")
      }
      return Pair(Uri.fromFile(folder), free)
    }
    val open = openFolder(uri.toString())
    val saved = if (open.atomic) rename(target.folder(), uri, name, "") else Pair(uri, displayName(uri) ?: name)
    openFolders.remove(uri.toString())
    return saved
  }

  fun discardFolder(uri: Uri) {
    openFolders.remove(uri.toString())
    if (uri.scheme != ContentResolver.SCHEME_FILE) return discard(uri)
    val folder = File(uri.path!!)
    if (folder.parentFile == downloads() && folder.name.startsWith(TEMPORARY)) folder.deleteRecursively()
  }

  private fun displayName(uri: Uri): String? =
    resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
      if (it.moveToFirst()) it.getString(0) else null
    }

  private fun rootOf(tree: Uri): Uri =
    DocumentsContract.buildDocumentUriUsingTree(tree, DocumentsContract.getTreeDocumentId(tree))

  fun folderName(tree: Uri): String? = displayName(rootOf(tree))

  /** What a file manager needs to show a folder. */
  fun folderDocument(uri: Uri): Uri = when {
    uri.scheme != ContentResolver.SCHEME_FILE ->
      if (DocumentsContract.isDocumentUri(context, uri)) uri else rootOf(uri)
    else -> {
      val path = File(uri.path!!).relativeTo(Environment.getExternalStorageDirectory()).path
      DocumentsContract.buildDocumentUri("com.android.externalstorage.documents", "primary:$path")
    }
  }

  fun folderExists(uri: Uri): Boolean = try {
    if (uri.scheme == ContentResolver.SCHEME_FILE) File(uri.path!!).isDirectory else displayName(uri) != null
  } catch (_: Exception) {
    false
  }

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

  private fun temporaryName() = "$TEMPORARY${UUID.randomUUID()}.part"

  private fun downloads() =
    File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS), FOLDER)

  private fun Cursor.text(column: String): String? =
    getColumnIndex(column).takeIf { it >= 0 && !isNull(it) }?.let(::getString)

  private fun Cursor.number(column: String): Long? =
    getColumnIndex(column).takeIf { it >= 0 && !isNull(it) }?.let(::getLong)

  companion object {
    const val FOLDER = "ONYX Transfer"
    private const val TEMPORARY = ".onyx-"
    private const val UNKNOWN_TYPE = "application/octet-stream"
    private const val LOADING_TIME = 30_000L
    private const val LOADING_INTERVAL = 500L
    private val DOWNLOADS = "${Environment.DIRECTORY_DOWNLOADS}/$FOLDER"
    private val NODE_COLUMNS = arrayOf(
      Document.COLUMN_DOCUMENT_ID, Document.COLUMN_DISPLAY_NAME, Document.COLUMN_MIME_TYPE,
      Document.COLUMN_SIZE, Document.COLUMN_LAST_MODIFIED, Document.COLUMN_FLAGS
    )
  }
}
