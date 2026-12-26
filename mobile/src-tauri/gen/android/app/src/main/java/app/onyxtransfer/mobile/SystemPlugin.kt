package app.onyxtransfer.mobile

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.app.DownloadManager
import android.app.NotificationManager
import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ComponentName
import android.content.ContentResolver
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.DocumentsContract
import android.provider.Settings
import android.util.Base64
import android.view.HapticFeedbackConstants
import androidx.activity.result.ActivityResult
import androidx.appcompat.app.AppCompatActivity
import androidx.core.content.IntentCompat
import androidx.core.view.WindowCompat
import app.tauri.PermissionState
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Channel
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.util.concurrent.Executors

@InvokeArg
class DataArgs {
  lateinit var data: String
}

@InvokeArg
class UriArgs {
  lateinit var uri: String
}

@InvokeArg
class UrisArgs {
  lateinit var uris: List<String>
}

@InvokeArg
class PickArgs {
  var media = false
}

@InvokeArg
class PickFolderArgs {
  /** The folder is sent. Otherwise, received files are saved in it. */
  var send = false
}

@InvokeArg
class NodeArgs {
  lateinit var tree: String
  var id: String? = null
}

@InvokeArg
class EntryArgs {
  lateinit var folder: String
  lateinit var path: String
}

@InvokeArg
class SaveTargetArgs {
  lateinit var kind: String
  var uri: String? = null
  var label: String? = null

  val isDownloads get() = kind == "downloads"

  fun folder(): Uri = Uri.parse(uri)
}

@InvokeArg
class ExportArgs {
  lateinit var target: SaveTargetArgs
  /** Subfolders below the target, separated by slashes. */
  var folder = ""
  lateinit var name: String
  var uri: String? = null

  fun place() = Place(target, folder)
}

@InvokeArg
class NamesArgs {
  lateinit var target: SaveTargetArgs
  var folder = ""
  lateinit var names: List<String>

  fun place() = Place(target, folder)
}

@InvokeArg
class TargetArgs {
  lateinit var target: SaveTargetArgs
}

@InvokeArg
class ActionArgs {
  lateinit var id: String
  lateinit var label: String
}

@InvokeArg
class ContentArgs {
  lateinit var title: String
  lateinit var text: String
  var percent: Int? = null
  var busy = false
  var actions: List<ActionArgs> = emptyList()

  fun content() = Content(title, text, percent, busy, actions.map { NoticeAction(it.id, it.label) })
}

@InvokeArg
class NoticeArgs {
  lateinit var key: String
  lateinit var kind: String
  lateinit var open: String
  lateinit var content: ContentArgs
}

@InvokeArg
class KeyArgs {
  lateinit var key: String
}

@InvokeArg
class PageArgs {
  lateinit var page: String
}

@InvokeArg
class HapticArgs {
  lateinit var kind: String
}

@InvokeArg
class ActivityArgs {
  var content: ContentArgs? = null
}

@InvokeArg
class AppearanceArgs {
  var light = false
}

@InvokeArg
class WatchArgs {
  lateinit var channel: Channel
}

/** What Android does for the core and for the user interface. `android.rs` calls it. */
@TauriPlugin(
  permissions = [Permission(strings = [Manifest.permission.POST_NOTIFICATIONS], alias = "notifications")]
)
class SystemPlugin(private var activity: Activity) : Plugin(activity) {
  private val context = activity.applicationContext
  private val documents = Documents(context)
  private val network = LocalNetwork(context) { report("network") }
  /** Documents can take long to open, for example from a cloud storage. */
  private val background = Executors.newCachedThreadPool()
  private var channel: Channel? = null
  /** The user is choosing something for the app, so the app is not really hidden. */
  private var choosing = false
  private var light = false

  init {
    current = this
    Notifications.createChannels(context)
    Bridge(this).connect()
  }

  private fun report(type: String, change: JSObject.() -> Unit = {}) {
    channel?.send(JSObject().apply {
      put("type", type)
      change()
    })
  }

  private fun fail(invoke: Invoke, error: Throwable) {
    val code = if (error is MissingException) "missing" else null
    invoke.reject(error.message ?: "Android refused this action.", code)
  }

  /** Run something that must not block the user interface. */
  private fun work(invoke: Invoke, action: () -> JSObject?) {
    background.execute {
      try {
        invoke.resolve(action())
      } catch (error: Exception) {
        fail(invoke, error)
      }
    }
  }

  @Command
  fun info(invoke: Invoke) {
    val name = Settings.Global.getString(context.contentResolver, Settings.Global.DEVICE_NAME)
    invoke.resolve(JSObject().apply {
      // This directory is private and never part of a backup.
      put("dataDirectory", context.noBackupFilesDir.resolve("onyx").path)
      put("deviceName", name?.takeIf { it.isNotBlank() } ?: Build.MODEL)
      put("system", "Android ${Build.VERSION.RELEASE}")
    })
  }

  @Command
  fun watch(invoke: Invoke) {
    channel = invoke.parseArgs(WatchArgs::class.java).channel
    network.start()
    network.listen(true)
    take(activity.intent)
    invoke.resolve()
  }

  @Command
  fun pageReady(invoke: Invoke) {
    SafeArea.apply()
    invoke.resolve()
  }

  @Command
  fun setAppearance(invoke: Invoke) {
    light = invoke.parseArgs(AppearanceArgs::class.java).light
    activity.runOnUiThread(::colorBars)
    invoke.resolve()
  }

  /** The symbols in the system bars have to stand out from the page behind them. */
  private fun colorBars() {
    val window = activity.window
    WindowCompat.getInsetsController(window, window.decorView).apply {
      isAppearanceLightStatusBars = light
      isAppearanceLightNavigationBars = light
    }
  }

  override fun onResume(activity: AppCompatActivity) {
    choosing = false
    if (this.activity !== activity) {
      // The user had removed the app from the recent apps while it was working.
      this.activity = activity
      take(activity.intent)
    }
    colorBars()
    Notifications.clear(context)
    network.listen(true)
    report("visible") { put("visible", true) }
  }

  override fun onStop(activity: AppCompatActivity) {
    if (!choosing) {
      network.listen(false)
      report("visible") { put("visible", false) }
    }
  }

  override fun onDestroy(activity: AppCompatActivity) {
    // The answer of the other app cannot arrive any more.
    if (choosing && this.activity === activity) {
      choosing = false
      onStop(activity)
    }
  }

  // Sharing

  override fun onNewIntent(intent: Intent) = take(intent)

  /**
   * Take what another app shares, or what a notification leads to. The user still has to choose a
   * device and to confirm.
   */
  private fun take(intent: Intent) {
    intent.getStringExtra(Notifications.EXTRA_OPEN)?.let { target ->
      intent.removeExtra(Notifications.EXTRA_OPEN)
      report("open") { put("target", target) }
    }
    val shared = when (intent.action) {
      Intent.ACTION_SEND ->
        listOfNotNull(IntentCompat.getParcelableExtra(intent, Intent.EXTRA_STREAM, Uri::class.java))
      Intent.ACTION_SEND_MULTIPLE ->
        IntentCompat.getParcelableArrayListExtra(intent, Intent.EXTRA_STREAM, Uri::class.java).orEmpty()
      else -> return
    }
    // Android repeats the intent when the user returns through the recent apps.
    val repeated = intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0
    intent.action = Intent.ACTION_MAIN
    intent.removeExtra(Intent.EXTRA_STREAM)
    if (repeated) return
    background.execute {
      val described = documents.describe(shared)
      report("shared") {
        put("documents", described)
        put("denied", shared.distinct().size - described.length())
      }
    }
  }

  // Selecting

  private fun choose(invoke: Invoke, intent: Intent, callback: String) {
    choosing = true
    try {
      startActivityForResult(invoke, intent, callback)
    } catch (_: ActivityNotFoundException) {
      choosing = false
      invoke.reject("This phone has no app for choosing files.")
    }
  }

  @Command
  fun pickFiles(invoke: Invoke) {
    val media = invoke.parseArgs(PickArgs::class.java).media
    val intent = Intent(Intent.ACTION_OPEN_DOCUMENT)
      .addCategory(Intent.CATEGORY_OPENABLE)
      .setType("*/*")
      .putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
    if (media) {
      intent.putExtra(Intent.EXTRA_MIME_TYPES, arrayOf("image/*", "video/*"))
    }
    choose(invoke, intent, "filesPicked")
  }

  @ActivityCallback
  fun filesPicked(invoke: Invoke, result: ActivityResult) {
    val data = result.data
    val clip = data?.clipData
    val uris = if (clip != null) {
      (0 until clip.itemCount).mapNotNull { clip.getItemAt(it).uri }
    } else {
      listOfNotNull(data?.data)
    }
    work(invoke) {
      documents.keepAccess(uris)
      JSObject().put("documents", documents.describe(uris))
    }
  }

  @Command
  fun pickFolder(invoke: Invoke) = choose(invoke, Intent(Intent.ACTION_OPEN_DOCUMENT_TREE), "folderPicked")

  @ActivityCallback
  fun folderPicked(invoke: Invoke, result: ActivityResult) {
    val send = invoke.parseArgs(PickFolderArgs::class.java).send
    val tree = result.data?.data
    work(invoke) {
      JSObject().apply {
        if (tree != null) {
          // What is sent is only read.
          if (send) documents.keepAccess(listOf(tree)) else documents.keepFolder(tree)
          put("uri", tree.toString())
          documents.folderName(tree)?.let { put("label", it) }
        }
      }
    }
  }

  // Files

  private fun openedFile(uri: Uri, descriptor: Int) = JSObject().apply {
    put("uri", uri.toString())
    put("descriptor", descriptor)
  }

  @Command
  fun openDocument(invoke: Invoke) {
    val uri = Uri.parse(invoke.parseArgs(UriArgs::class.java).uri)
    work(invoke) { openedFile(uri, documents.open(uri)) }
  }

  @Command
  fun releaseDocument(invoke: Invoke) {
    val uri = Uri.parse(invoke.parseArgs(UriArgs::class.java).uri)
    work(invoke) {
      documents.release(uri)
      null
    }
  }

  @Command
  fun beginExport(invoke: Invoke) {
    val args = invoke.parseArgs(ExportArgs::class.java)
    work(invoke) {
      val (uri, descriptor) = documents.beginExport(args.place(), args.name)
      openedFile(uri, descriptor)
    }
  }

  @Command
  fun finishExport(invoke: Invoke) {
    val args = invoke.parseArgs(ExportArgs::class.java)
    work(invoke) {
      val (uri, name) = documents.finishExport(args.place(), Uri.parse(args.uri), args.name)
      JSObject().apply {
        put("uri", uri.toString())
        put("name", name)
      }
    }
  }

  @Command
  fun discardExport(invoke: Invoke) {
    val uri = Uri.parse(invoke.parseArgs(UriArgs::class.java).uri)
    work(invoke) {
      documents.discard(uri)
      null
    }
  }

  // Folders

  @Command
  fun listFolder(invoke: Invoke) {
    val args = invoke.parseArgs(NodeArgs::class.java)
    work(invoke) { JSObject().put("nodes", documents.list(Uri.parse(args.tree), args.id)) }
  }

  @Command
  fun openNode(invoke: Invoke) {
    val args = invoke.parseArgs(NodeArgs::class.java)
    val tree = Uri.parse(args.tree)
    work(invoke) { openedFile(tree, documents.openNode(tree, args.id!!)) }
  }

  @Command
  fun beginFolder(invoke: Invoke) {
    val args = invoke.parseArgs(ExportArgs::class.java)
    work(invoke) { documents.beginFolder(args.place(), args.name) }
  }

  @Command
  fun addDirectory(invoke: Invoke) {
    val args = invoke.parseArgs(EntryArgs::class.java)
    work(invoke) {
      documents.addDirectory(args.folder, args.path)
      null
    }
  }

  @Command
  fun addFile(invoke: Invoke) {
    val args = invoke.parseArgs(EntryArgs::class.java)
    work(invoke) {
      val (uri, descriptor) = documents.addFile(args.folder, args.path)
      openedFile(uri, descriptor)
    }
  }

  @Command
  fun finishFolder(invoke: Invoke) {
    val args = invoke.parseArgs(ExportArgs::class.java)
    work(invoke) {
      val (uri, name) = documents.finishFolder(args.place(), Uri.parse(args.uri), args.name)
      JSObject().apply {
        put("uri", uri.toString())
        put("name", name)
      }
    }
  }

  @Command
  fun discardFolder(invoke: Invoke) {
    val uri = Uri.parse(invoke.parseArgs(UriArgs::class.java).uri)
    work(invoke) {
      documents.discardFolder(uri)
      null
    }
  }

  @Command
  fun takenNames(invoke: Invoke) {
    val args = invoke.parseArgs(NamesArgs::class.java)
    work(invoke) { JSObject().put("names", JSArray(documents.takenNames(args.place(), args.names))) }
  }

  // Other apps

  private fun present(invoke: Invoke, intent: Intent, missing: String) {
    try {
      activity.startActivity(intent)
      invoke.resolve()
    } catch (_: ActivityNotFoundException) {
      invoke.reject(missing)
    } catch (_: SecurityException) {
      invoke.reject("The app has no access to this file any more.")
    }
  }

  @Command
  fun openFile(invoke: Invoke) {
    val uri = Uri.parse(invoke.parseArgs(UriArgs::class.java).uri)
    val type = context.contentResolver.getType(uri)
      ?: return invoke.reject("This file has been moved or deleted.")
    val intent = Intent(Intent.ACTION_VIEW)
      .setDataAndType(uri, type)
      .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    present(invoke, intent, "No app on this phone can open this file.")
  }

  @Command
  fun shareFiles(invoke: Invoke) {
    val uris = invoke.parseArgs(UrisArgs::class.java).uris.map(Uri::parse)
    val first = uris.firstOrNull() ?: return invoke.reject("There is nothing to share.")
    val resolver = context.contentResolver
    val types = uris.map { resolver.getType(it) }.distinct()
    if (types.contains(null)) return invoke.reject("A file has been moved or deleted.")
    val intent = if (uris.size == 1) {
      Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_STREAM, first)
    } else {
      Intent(Intent.ACTION_SEND_MULTIPLE).putParcelableArrayListExtra(Intent.EXTRA_STREAM, ArrayList(uris))
    }
    intent.type = types.singleOrNull() ?: "*/*"
    // The other app gets access only to what is in the clip.
    intent.clipData = ClipData.newRawUri(null, first).apply {
      uris.drop(1).forEach { addItem(ClipData.Item(it)) }
    }
    intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    val chooser = Intent.createChooser(intent, null)
      .putExtra(Intent.EXTRA_EXCLUDE_COMPONENTS, arrayOf(ComponentName(context, MainActivity::class.java)))
    present(invoke, chooser, "No app on this phone can take these files.")
  }

  @Command
  fun showSaved(invoke: Invoke) {
    val target = invoke.parseArgs(TargetArgs::class.java).target
    val intent = if (target.isDownloads) downloads() else folderIntent(target.folder())
    present(invoke, intent, "No app on this phone can show this folder.")
  }

  private fun downloads() = Intent(DownloadManager.ACTION_VIEW_DOWNLOADS)

  private fun folderIntent(uri: Uri): Intent {
    val document = documents.folderDocument(uri)
    val intent = Intent(Intent.ACTION_VIEW).setDataAndType(document, DocumentsContract.Document.MIME_TYPE_DIR)
    // The app only knows the path of a folder in the downloads and cannot grant access to it.
    if (uri.scheme == ContentResolver.SCHEME_CONTENT) intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    return intent
  }

  /** Show a received folder in a file manager. */
  @Command
  fun showFolder(invoke: Invoke) {
    val uri = Uri.parse(invoke.parseArgs(UriArgs::class.java).uri)
    if (!documents.folderExists(uri)) return invoke.reject("This folder has been moved or deleted.")
    try {
      activity.startActivity(folderIntent(uri))
      invoke.resolve()
    } catch (_: Exception) {
      present(invoke, downloads(), "No app on this phone can show this folder.")
    }
  }

  // Identity

  @Command
  fun seal(invoke: Invoke) {
    val secret = Base64.decode(invoke.parseArgs(DataArgs::class.java).data, Base64.NO_WRAP)
    work(invoke) {
      JSObject().put("data", Base64.encodeToString(KeyVault.seal(secret), Base64.NO_WRAP))
    }
  }

  @Command
  fun unseal(invoke: Invoke) {
    val sealed = Base64.decode(invoke.parseArgs(DataArgs::class.java).data, Base64.NO_WRAP)
    work(invoke) {
      JSObject().put("data", Base64.encodeToString(KeyVault.unseal(sealed), Base64.NO_WRAP))
    }
  }

  // Background work and notifications

  @Command
  fun setActivity(invoke: Invoke) {
    val content = invoke.parseArgs(ActivityArgs::class.java).content?.content()
    context.mainExecutor.execute {
      try {
        TransferService.update(context, content)
        invoke.resolve()
      } catch (error: Exception) {
        fail(invoke, error)
      }
    }
  }

  @Command
  fun notify(invoke: Invoke) {
    val args = invoke.parseArgs(NoticeArgs::class.java)
    Notifications.show(context, args.key, args.kind, args.content.content(), args.open)
    invoke.resolve()
  }

  @Command
  fun withdraw(invoke: Invoke) {
    Notifications.withdraw(context, invoke.parseArgs(KeyArgs::class.java).key)
    invoke.resolve()
  }

  @Command
  fun conditions(invoke: Invoke) {
    val power = context.getSystemService(PowerManager::class.java)
    val heat = power.currentThermalStatus
    invoke.resolve(JSObject().apply {
      put("heat", when {
        heat >= PowerManager.THERMAL_STATUS_CRITICAL -> "critical"
        heat >= PowerManager.THERMAL_STATUS_SEVERE -> "hot"
        else -> "normal"
      })
      put("savesPower", power.isPowerSaveMode)
    })
  }

  @Command
  fun network(invoke: Invoke) = invoke.resolve(network.describe())

  /** What decides whether the app works in the background. */
  @Command
  fun background(invoke: Invoke) {
    val power = context.getSystemService(PowerManager::class.java)
    val notifications = context.getSystemService(NotificationManager::class.java)
    invoke.resolve(JSObject().apply {
      put("notifications", notifications.areNotificationsEnabled())
      put("unrestricted", power.isIgnoringBatteryOptimizations(context.packageName))
    })
  }

  @Command
  fun openSystemSettings(invoke: Invoke) {
    val intent = when (invoke.parseArgs(PageArgs::class.java).page) {
      // The user decides there. The app does not ask for an exception itself.
      "battery" -> Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)
      // Android does not ask again for a permission that was refused twice.
      "app" -> Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null))
      else -> Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName)
    }
    present(invoke, intent, "This phone does not have this page.")
  }

  /** Android itself respects whether the user wants to feel anything. */
  @Command
  fun haptic(invoke: Invoke) {
    val kind = invoke.parseArgs(HapticArgs::class.java).kind
    activity.runOnUiThread {
      activity.window.decorView.performHapticFeedback(when {
        Build.VERSION.SDK_INT < 30 -> HapticFeedbackConstants.KEYBOARD_TAP
        kind == "reject" -> HapticFeedbackConstants.REJECT
        else -> HapticFeedbackConstants.CONFIRM
      })
    }
    invoke.resolve()
  }

  @SuppressLint("InlinedApi")
  @Command
  fun requestNotifications(invoke: Invoke) {
    if (Build.VERSION.SDK_INT < 33 || getPermissionState("notifications") != PermissionState.PROMPT) {
      return notificationsAnswered(invoke)
    }
    requestPermissionForAlias("notifications", invoke, "notificationsAnswered")
  }

  @PermissionCallback
  fun notificationsAnswered(invoke: Invoke) {
    val granted = Build.VERSION.SDK_INT < 33 || getPermissionState("notifications") == PermissionState.GRANTED
    invoke.resolve(JSObject().put("granted", granted))
  }

  companion object {
    private var current: SystemPlugin? = null

    /** A button of a notification was pressed. */
    fun act(id: String) {
      current?.report("action") { put("id", id) }
    }
  }
}
