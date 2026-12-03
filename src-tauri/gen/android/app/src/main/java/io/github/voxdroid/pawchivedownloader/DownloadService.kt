package io.github.voxdroid.pawchivedownloader

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat

/**
 * Keeps the app running while downloads run in the background, with a
 * notification that shows their progress. Started and updated by the Rust
 * side through `ShellPlugin.updateService`, about once a second at most and
 * only when something changed.
 *
 * The service always calls startForeground as soon as it starts, even when
 * it is no longer wanted by then (Android stops an app whose foreground
 * service does not), and stops itself right after in that case.
 */
class DownloadService : Service() {

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    val state = synchronized(lock) {
      running = true
      starting = false
      wanted
    }
    val type = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
      ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC
    } else {
      0
    }
    try {
      ServiceCompat.startForeground(this, NOTIFICATION_ID, build(this, state), type)
    } catch (e: Exception) {
      // Not allowed now (Android 12 and later refuse it from the background
      // in some cases, Android 15 after six hours a day): stop, and the next
      // update tries again.
      Log.w(TAG, "Could not start the download service", e)
      stopSelf()
      return START_NOT_STICKY
    }
    if (state == null || !state.active) {
      ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
      stopSelf()
    }
    // If Android ends the app, the queue resumes when it is opened again.
    return START_NOT_STICKY
  }

  /** Android 15 and later: the daily time for data sync services is used up. */
  override fun onTimeout(startId: Int, fgsType: Int) {
    Log.w(TAG, "The download service ran out of time for today")
    stopSelf()
  }

  /**
   * Swiped away from the recent apps: the app ends with its window (Tauri
   * exits once no window is left), and with it the downloads, which resume
   * when it is opened again. The service goes too, or Android would start
   * it again in an empty process (stopWithTask in the manifest does the
   * same; this covers devices that ignore it).
   */
  override fun onTaskRemoved(rootIntent: Intent?) {
    ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
    stopSelf()
    super.onTaskRemoved(rootIntent)
  }

  override fun onDestroy() {
    synchronized(lock) {
      running = false
      starting = false
    }
    setWakeLock(this, false)
    super.onDestroy()
  }

  companion object {
    private const val TAG = "PawchiveDownloader"
    private const val CHANNEL_ID = "downloads"
    private const val NOTIFICATION_ID = 4101
    /** Renewed with every update; lapses by itself should updates stop. */
    private const val WAKE_LOCK_MS = 10 * 60 * 1000L

    private val lock = Any()
    private var wanted: ServiceArgs? = null
    private var running = false
    private var starting = false
    private var wakeLock: PowerManager.WakeLock? = null

    fun update(context: Context, args: ServiceArgs) {
      ensureChannel(context, args.channel)
      val (start, notify) = synchronized(lock) {
        wanted = args
        when {
          !args.active -> Pair(false, false)
          running -> Pair(false, true)
          starting -> Pair(false, false)
          else -> {
            starting = true
            Pair(true, false)
          }
        }
      }
      if (!args.active) {
        setWakeLock(context, false)
        // A service that has not started yet stops itself when it does.
        if (synchronized(lock) { running }) {
          context.stopService(Intent(context, DownloadService::class.java))
        }
        return
      }
      setWakeLock(context, args.wakeLock)
      if (start) {
        try {
          ContextCompat.startForegroundService(
            context, Intent(context, DownloadService::class.java)
          )
        } catch (e: Exception) {
          // The app is in the background and may not start one now; the
          // next update tries again.
          synchronized(lock) { starting = false }
          Log.w(TAG, "Could not start the download service", e)
        }
      } else if (notify) {
        try {
          NotificationManagerCompat.from(context).notify(NOTIFICATION_ID, build(context, args))
        } catch (e: SecurityException) {
          // Notifications are not allowed; the service runs anyway.
        }
      }
    }

    private fun ensureChannel(context: Context, name: String) {
      if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
      val manager = context.getSystemService(NotificationManager::class.java) ?: return
      val channel = NotificationChannel(CHANNEL_ID, name, NotificationManager.IMPORTANCE_LOW)
      channel.setShowBadge(false)
      // Creating it again only updates the name (the language may change).
      manager.createNotificationChannel(channel)
    }

    private fun build(context: Context, args: ServiceArgs?): Notification {
      val open = context.packageManager.getLaunchIntentForPackage(context.packageName)
        ?: Intent(context, MainActivity::class.java)
      open.addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP)
      val tap = PendingIntent.getActivity(
        context, 0, open, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
      )
      val progress = args?.progress ?: -1
      val builder = NotificationCompat.Builder(context, CHANNEL_ID)
        .setSmallIcon(R.drawable.ic_stat_download)
        .setContentTitle(args?.title?.takeIf { it.isNotEmpty() } ?: context.getString(R.string.app_name))
        .setContentIntent(tap)
        .setOngoing(true)
        .setOnlyAlertOnce(true)
        .setSilent(true)
        .setShowWhen(false)
        .setCategory(NotificationCompat.CATEGORY_PROGRESS)
        .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
        .setProgress(100, progress.coerceIn(0, 100), progress < 0)
      args?.text?.takeIf { it.isNotEmpty() }?.let { builder.setContentText(it) }
      return builder.build()
    }

    private fun setWakeLock(context: Context, on: Boolean) {
      synchronized(lock) {
        if (on) {
          val held = wakeLock ?: (context.getSystemService(Context.POWER_SERVICE) as PowerManager)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "PawchiveDownloader:downloads")
            .also {
              it.setReferenceCounted(false)
              wakeLock = it
            }
          held.acquire(WAKE_LOCK_MS)
        } else {
          wakeLock?.let { if (it.isHeld) it.release() }
        }
      }
    }
  }
}
