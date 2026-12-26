package app.onyxtransfer.mobile

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import androidx.core.app.NotificationCompat

/** What the user reads about the work of the app while it is hidden. */
data class Content(val title: String, val text: String, val percent: Int?)

object Notifications {
  const val REQUESTS = "requests"
  const val TRANSFERS = "transfers"
  private var nextId = 100

  fun createChannels(context: Context) {
    context.getSystemService(NotificationManager::class.java).createNotificationChannels(
      listOf(
        NotificationChannel(REQUESTS, context.getString(R.string.channel_requests), NotificationManager.IMPORTANCE_HIGH),
        NotificationChannel(TRANSFERS, context.getString(R.string.channel_transfers), NotificationManager.IMPORTANCE_LOW)
      )
    )
  }

  fun builder(context: Context, channel: String, content: Content): NotificationCompat.Builder {
    val open = Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP)
    return NotificationCompat.Builder(context, channel)
      .setSmallIcon(R.drawable.ic_notification)
      .setColor(context.getColor(R.color.accent))
      .setContentTitle(content.title)
      .setContentText(content.text)
      .setContentIntent(PendingIntent.getActivity(context, 0, open, PendingIntent.FLAG_IMMUTABLE))
      // Names of files and devices stay private on a locked screen.
      .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
  }

  fun show(context: Context, content: Content) {
    val notification = builder(context, REQUESTS, content).setAutoCancel(true).build()
    context.getSystemService(NotificationManager::class.java).notify(nextId++, notification)
  }

  /** The app itself shows everything as soon as the user sees it. */
  fun clear(context: Context) {
    val manager = context.getSystemService(NotificationManager::class.java)
    manager.activeNotifications.filter { it.id >= 100 }.forEach { manager.cancel(it.id) }
  }
}

/**
 * Keeps the app alive while files are transferred. All functions run on the main thread. Android
 * can still end it, for example to save energy, and a transfer then continues where it stopped.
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
      notification(content ?: Content(getString(R.string.app_name), "", null)),
      ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE
    )
    if (content == null) stopSelf() else holdLocks()
    return START_NOT_STICKY
  }

  private fun notification(content: Content): Notification =
    Notifications.builder(this, Notifications.TRANSFERS, content)
      .setOngoing(true)
      .setOnlyAlertOnce(true)
      .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
      .apply { content.percent?.let { setProgress(100, it, false) } }
      .build()

  @Suppress("DEPRECATION")
  private fun holdLocks() {
    if (wakeLock != null) return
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

  override fun onDestroy() {
    if (running === this) running = null
    wakeLock?.takeIf { it.isHeld }?.release()
    wifiLock?.takeIf { it.isHeld }?.release()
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
        context.getSystemService(NotificationManager::class.java).notify(ID, service.notification(content))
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
