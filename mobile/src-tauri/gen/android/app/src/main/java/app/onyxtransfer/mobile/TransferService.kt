package app.onyxtransfer.mobile

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import androidx.core.app.NotificationCompat

/** A button of a notification. The core knows what its identifier means. */
data class NoticeAction(val id: String, val label: String)

/** What the user reads about the work of the app while it is hidden. */
data class Content(
  val title: String,
  val text: String,
  val percent: Int? = null,
  /** The phone has to stay awake for this. */
  val busy: Boolean = false,
  val actions: List<NoticeAction> = emptyList(),
)

object Notifications {
  private const val REQUESTS = "requests"
  private const val RESULTS = "results"
  private const val PROBLEMS = "problems"
  const val TRANSFERS = "transfers"
  const val RECEIVER = "receiver"
  /** The notices have different tags instead of numbers. */
  private const val NOTICE = 2
  /** The other device does not wait longer for an answer. */
  private const val REQUEST_TIME = 60_000L
  const val EXTRA_OPEN = "open"
  const val EXTRA_ACTION = "action"

  fun createChannels(context: Context) {
    val channel = { id: String, name: Int, importance: Int -> NotificationChannel(id, context.getString(name), importance) }
    context.getSystemService(NotificationManager::class.java).createNotificationChannels(
      listOf(
        channel(REQUESTS, R.string.channel_requests, NotificationManager.IMPORTANCE_HIGH),
        channel(RESULTS, R.string.channel_results, NotificationManager.IMPORTANCE_DEFAULT),
        channel(PROBLEMS, R.string.channel_problems, NotificationManager.IMPORTANCE_DEFAULT),
        channel(TRANSFERS, R.string.channel_transfers, NotificationManager.IMPORTANCE_LOW),
        channel(RECEIVER, R.string.channel_receiver, NotificationManager.IMPORTANCE_LOW)
      )
    )
  }

  fun builder(context: Context, channel: String, content: Content, open: String?): NotificationCompat.Builder {
    val intent = Intent(context, MainActivity::class.java)
      .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
    if (open != null) intent.putExtra(EXTRA_OPEN, open)
    val flags = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
    val builder = NotificationCompat.Builder(context, channel)
      .setSmallIcon(R.drawable.ic_notification)
      .setColor(context.getColor(R.color.accent))
      .setContentTitle(content.title)
      .setContentText(content.text)
      .setContentIntent(PendingIntent.getActivity(context, open.hashCode(), intent, flags))
      // Names of files and devices stay private on a locked screen.
      .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
    for (action in content.actions) {
      val press = Intent(context, NoticeActionReceiver::class.java).putExtra(EXTRA_ACTION, action.id)
      builder.addAction(0, action.label, PendingIntent.getBroadcast(context, action.id.hashCode(), press, flags))
    }
    return builder
  }

  fun show(context: Context, key: String, kind: String, content: Content, open: String) {
    val channel = when (kind) {
      "request" -> REQUESTS
      "completed" -> RESULTS
      else -> PROBLEMS
    }
    val notification = builder(context, channel, content, open)
      .setAutoCancel(true)
      .setOnlyAlertOnce(true)
      .apply { if (kind == "request") setTimeoutAfter(REQUEST_TIME) }
      .build()
    context.getSystemService(NotificationManager::class.java).notify(key, NOTICE, notification)
  }

  fun withdraw(context: Context, key: String) {
    context.getSystemService(NotificationManager::class.java).cancel(key, NOTICE)
  }

  /** The app itself shows everything as soon as the user sees it. */
  fun clear(context: Context) {
    val manager = context.getSystemService(NotificationManager::class.java)
    manager.activeNotifications.filter { it.id == NOTICE }.forEach { manager.cancel(it.tag, it.id) }
  }
}

/** Takes the buttons of the notifications. Other apps cannot reach it. */
class NoticeActionReceiver : BroadcastReceiver() {
  override fun onReceive(context: Context, intent: Intent) {
    intent.getStringExtra(Notifications.EXTRA_ACTION)?.let { SystemPlugin.act(it) }
  }
}

/**
 * Keeps the app alive while files are transferred, and while the user wants it to receive files in
 * the background. All functions run on the main thread. Android can still end it, for example to
 * save energy, and a transfer then continues where it stopped.
 */
class TransferService : Service() {
  private var wakeLock: PowerManager.WakeLock? = null
  private var wifiLock: WifiManager.WifiLock? = null

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    running = this
    val content = current
    // Android requires the notification even if the work has ended in the meantime.
    startForeground(
      ID,
      notification(content ?: Content(getString(R.string.app_name), "")),
      ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE
    )
    if (content == null) stopSelf() else keepAwake(content.busy)
    // After its end, only the user starts it again.
    return START_NOT_STICKY
  }

  private fun notification(content: Content): Notification {
    val channel = if (content.busy) Notifications.TRANSFERS else Notifications.RECEIVER
    return Notifications.builder(this, channel, content, null)
      .setOngoing(true)
      .setOnlyAlertOnce(true)
      // Together with other notifications, Android would hide the progress and the buttons.
      .setGroup(Notifications.TRANSFERS)
      .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
      .apply { content.percent?.let { setProgress(100, it, false) } }
      .build()
  }

  private fun show(content: Content) {
    getSystemService(NotificationManager::class.java).notify(ID, notification(content))
    keepAwake(content.busy)
  }

  /** A receiver that only waits does not need this: the network wakes the phone up. */
  @Suppress("DEPRECATION")
  private fun keepAwake(needed: Boolean) {
    if (needed == (wakeLock != null)) return
    if (!needed) return releaseLocks()
    wakeLock = getSystemService(PowerManager::class.java)
      .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "onyx:transfer")
      .apply { acquire(MAX_WAKE_TIME) }
    val mode = if (Build.VERSION.SDK_INT >= 34) {
      WifiManager.WIFI_MODE_FULL_LOW_LATENCY
    } else {
      WifiManager.WIFI_MODE_FULL_HIGH_PERF
    }
    wifiLock = getSystemService(WifiManager::class.java)
      .createWifiLock(mode, "onyx:transfer")
      .apply { acquire() }
  }

  private fun releaseLocks() {
    wakeLock?.takeIf { it.isHeld }?.release()
    wifiLock?.takeIf { it.isHeld }?.release()
    wakeLock = null
    wifiLock = null
  }

  override fun onDestroy() {
    if (running === this) running = null
    releaseLocks()
  }

  companion object {
    private const val ID = 1
    private const val MAX_WAKE_TIME = 6 * 60 * 60 * 1000L
    private var current: Content? = null
    private var running: TransferService? = null

    /** Show the work, or end the service without any. */
    fun update(context: Context, content: Content?) {
      val started = current != null
      current = content
      val service = running
      if (content == null) {
        // A service that has not started yet ends itself. New work needs a new one.
        running = null
        service?.stopSelf()
      } else if (service != null) {
        service.show(content)
      } else if (!started) {
        try {
          context.startForegroundService(Intent(context, TransferService::class.java))
        } catch (error: IllegalStateException) {
          // Android does not allow a hidden app to start this. The next attempt may work.
          current = null
          throw error
        }
      }
    }
  }
}
