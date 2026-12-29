package io.github.voxdroid.pawchivedownloader

import android.Manifest
import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.ClipboardManager
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.verify.domain.DomainVerificationManager
import android.content.pm.verify.domain.DomainVerificationUserState
import android.graphics.Color
import android.media.MediaScannerConnection
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.DocumentsContract
import android.provider.Settings
import android.webkit.MimeTypeMap
import androidx.activity.result.ActivityResult
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import androidx.core.view.WindowCompat
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File
import java.util.Locale
import java.util.concurrent.Executors

@InvokeArg
class PathArgs {
  lateinit var path: String
}

@InvokeArg
class PathsArgs {
  lateinit var paths: Array<String>
}

@InvokeArg
class PictureArgs {
  lateinit var path: String
  var dest: String = ""
  var name: String = ""
  var side: Int = 480
  var video: Boolean = false
  var offset: Long = 0
  var length: Long = 0
}

@InvokeArg
class UriArgs {
  lateinit var uri: String
  var text: String? = null
  var most: Int = 0
}

@InvokeArg
class BarArgs {
  var dark: Boolean = true
  var color: String = "#0c0e13"
}

@InvokeArg
class ImmersiveArgs {
  var on: Boolean = false
}

@InvokeArg
class ServiceArgs {
  var active: Boolean = false
  var title: String = ""
  var text: String = ""
  var progress: Int = -1
  var wakeLock: Boolean = false
  var channel: String = "Downloads"
}

/**
 * The Android half of the app shell (the Rust half is `src/android.rs`).
 * Every command is called from Rust, never from the page.
 */
@TauriPlugin(
  permissions = [
    Permission(
      strings = [
        Manifest.permission.READ_EXTERNAL_STORAGE,
        Manifest.permission.WRITE_EXTERNAL_STORAGE
      ],
      alias = "storage"
    )
  ]
)
class ShellPlugin(private val first: Activity) : Plugin(first) {
  /**
   * The screen there is now. Android may make it anew while the app goes on
   * (a changed system look), but a plugin is made only once.
   */
  private val activity: Activity get() = MainActivity.current?.get() ?: first

  // ------------------------------------------------------------- storage

  /** Whether the app may write anywhere in shared storage. */
  private fun hasStorage(): Boolean =
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
      Environment.isExternalStorageManager()
    } else {
      ContextCompat.checkSelfPermission(
        activity, Manifest.permission.WRITE_EXTERNAL_STORAGE
      ) == PackageManager.PERMISSION_GRANTED
    }

  private fun resolveStorage(invoke: Invoke) {
    val ret = JSObject()
    ret.put("granted", hasStorage())
    invoke.resolve(ret)
  }

  @Command
  fun storageStatus(invoke: Invoke) = resolveStorage(invoke)

  /**
   * Android 11 and later: the "All files access" page of this app, answered
   * when the user comes back. Older versions: the storage permission, or the
   * app's page in the settings once Android no longer asks.
   */
  @Command
  fun requestStorage(invoke: Invoke) {
    if (hasStorage()) {
      resolveStorage(invoke)
      return
    }
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
      val forApp = Intent(
        Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION,
        Uri.parse("package:${activity.packageName}")
      )
      try {
        startActivityForResult(invoke, forApp, "storageResult")
      } catch (e: ActivityNotFoundException) {
        // Some systems only have the list of all apps.
        startActivityForResult(
          invoke, Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION), "storageResult"
        )
      }
    } else {
      requestPermissionForAlias("storage", invoke, "storagePermissionResult")
    }
  }

  @ActivityCallback
  fun storageResult(invoke: Invoke, result: ActivityResult) = resolveStorage(invoke)

  /**
   * After "Don't ask again" Android says no at once, without asking: then the
   * access can only be given on the app's page in the settings. The page sees
   * it when the app comes back to the front.
   */
  @PermissionCallback
  fun storagePermissionResult(invoke: Invoke) {
    val asksAgain = ActivityCompat.shouldShowRequestPermissionRationale(
      activity, Manifest.permission.WRITE_EXTERNAL_STORAGE
    )
    if (!hasStorage() && !asksAgain) openAppSettings()
    resolveStorage(invoke)
  }

  private fun openAppSettings() {
    val intent = Intent(
      Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
      Uri.parse("package:${activity.packageName}")
    )
    try {
      activity.startActivity(intent)
    } catch (e: ActivityNotFoundException) {
      // The answer says no all the same.
    }
  }

  // -------------------------------------------------------- download service

  @Command
  fun updateService(invoke: Invoke) {
    val args = invoke.parseArgs(ServiceArgs::class.java)
    DownloadService.update(activity.applicationContext, args)
    invoke.resolve()
  }

  // ------------------------------------------------------ files and folders

  /** Opens a downloaded file in the app Android picks for its type. */
  @Command
  fun openFile(invoke: Invoke) {
    val args = invoke.parseArgs(PathArgs::class.java)
    val file = File(args.path)
    if (!file.isFile) {
      invoke.reject("missing")
      return
    }
    Thread {
      try {
        val uri = shareableUri(file)
        val intent = Intent(Intent.ACTION_VIEW)
          .setDataAndType(uri, mimeOf(file))
          .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
        activity.runOnUiThread {
          try {
            activity.startActivity(intent)
            invoke.resolve()
          } catch (e: ActivityNotFoundException) {
            invoke.reject("no-app")
          }
        }
      } catch (e: Exception) {
        invoke.reject(e.message ?: e.toString())
      }
    }.start()
  }

  /**
   * A content address another app may read. Files in shared storage or on a
   * memory card are handed out as they are; the app's own files (such as a
   * crash report) are copied to the cache first. Nothing else is, and never
   * one of the app's files that a link in shared storage leads to.
   */
  private fun shareableUri(file: File): Uri {
    val authority = "${activity.packageName}.fileprovider"
    val canonical = file.canonicalFile
    if (onStorage(canonical) != null) {
      return FileProvider.getUriForFile(activity, authority, canonical)
    }
    val own = File(activity.applicationInfo.dataDir).canonicalPath + File.separator
    val asked = file.absolutePath
    if (!canonical.path.startsWith(own) ||
      asked.startsWith("/storage/") || asked.startsWith("/sdcard/")
    ) {
      throw SecurityException("not-in-storage")
    }
    val dir = File(activity.cacheDir, "open")
    dir.mkdirs()
    dir.listFiles()?.forEach { it.delete() }
    val copy = File(dir, canonical.name)
    canonical.copyTo(copy, overwrite = true)
    return FileProvider.getUriForFile(activity, authority, copy)
  }

  private fun mimeOf(file: File): String =
    MimeTypeMap.getSingleton()
      .getMimeTypeFromExtension(file.extension.lowercase(Locale.ROOT))
      ?: "*/*"

  /**
   * Which storage a canonical path is on, and the rest of it: "primary" for
   * the device's own, the card's id for a memory card (/storage/1A2B-3C4D).
   * The documents app knows them by these names. Null for anywhere else,
   * such as the app's private files.
   */
  private fun onStorage(canonical: File): Pair<String, String>? {
    val own = Environment.getExternalStorageDirectory().canonicalFile.path
    if (canonical.path == own) return "primary" to ""
    if (canonical.path.startsWith(own + File.separator)) {
      return "primary" to canonical.path.substring(own.length + 1)
    }
    // "", "storage", the card, the rest.
    val parts = canonical.path.split('/', limit = 4)
    if (parts.size < 3 || parts[1] != "storage") return null
    val card = parts[2]
    // (Not other users' storage, nor the way to one's own.)
    if (card.isEmpty() || card == "emulated" || card == "self") return null
    return card to parts.getOrElse(3) { "" }
  }

  /**
   * Opens a folder of shared storage or of a memory card in the system's
   * file manager. Android has no common way to do that; the system's
   * documents app ("Files") opens a folder of its own storage provider, and
   * older ones only its top. Other file managers (Samsung's My Files) may
   * take the folder too.
   *
   * No read permission is passed on: the app has none to give for the
   * provider's addresses (it reads the folder by its path), and asking for
   * one throws a SecurityException when the app that takes the intent is
   * not the documents app.
   */
  @Command
  fun openFolder(invoke: Invoke) {
    val args = invoke.parseArgs(PathArgs::class.java)
    val folder = File(args.path).canonicalFile
    val where = onStorage(folder)
    if (where == null) {
      // (All that is left of a memory card that was taken out is where it was.)
      invoke.reject(if (folder.path == "/storage") "missing" else "not-in-storage")
      return
    }
    val (volume, relative) = where
    val folderIntent = Intent(Intent.ACTION_VIEW).setDataAndType(
      DocumentsContract.buildDocumentUri(STORAGE_PROVIDER, "$volume:$relative"),
      DocumentsContract.Document.MIME_TYPE_DIR
    )
    val rootIntent = Intent(Intent.ACTION_VIEW).setDataAndType(
      DocumentsContract.buildRootUri(STORAGE_PROVIDER, volume),
      DocumentsContract.Root.MIME_TYPE_ITEM
    )
    val tries = listOfNotNull(
      documentsApp(folderIntent)?.let { Intent(folderIntent).setPackage(it) },
      documentsApp(rootIntent)?.let { Intent(rootIntent).setPackage(it) },
      folderIntent,
    )
    for (intent in tries) {
      try {
        activity.startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        invoke.resolve()
        return
      } catch (e: ActivityNotFoundException) {
        // The next way.
      } catch (e: SecurityException) {
        // The next way.
      }
    }
    invoke.reject("no-app")
  }

  /** The system's documents app, when it takes this intent. */
  private fun documentsApp(intent: Intent): String? =
    activity.packageManager.queryIntentActivities(intent, 0)
      .map { it.activityInfo.packageName }
      .firstOrNull { it.endsWith(".documentsui") }

  /** Reads a text file the system file picker handed out. */
  @Command
  fun readUri(invoke: Invoke) {
    val args = invoke.parseArgs(UriArgs::class.java)
    Thread {
      try {
        val resolver = activity.contentResolver
        val bytes = resolver.openInputStream(Uri.parse(args.uri))?.use { input ->
          val out = java.io.ByteArrayOutputStream()
          val buffer = ByteArray(64 * 1024)
          var total = 0
          while (true) {
            val n = input.read(buffer)
            if (n < 0) break
            total += n
            if (total > args.most) throw IllegalStateException("too-large")
            out.write(buffer, 0, n)
          }
          out.toByteArray()
        } ?: throw IllegalStateException("missing")
        val ret = JSObject()
        ret.put("text", String(bytes, Charsets.UTF_8))
        invoke.resolve(ret)
      } catch (e: Exception) {
        invoke.reject(e.message ?: e.toString())
      }
    }.start()
  }

  /** Writes a text file to where the save dialog pointed. */
  @Command
  fun writeUri(invoke: Invoke) {
    val args = invoke.parseArgs(UriArgs::class.java)
    Thread {
      try {
        // "wt" empties a file that is being replaced.
        activity.contentResolver.openOutputStream(Uri.parse(args.uri), "wt")?.use {
          it.write((args.text ?: "").toByteArray(Charsets.UTF_8))
        } ?: throw IllegalStateException("missing")
        invoke.resolve()
      } catch (e: Exception) {
        invoke.reject(e.message ?: e.toString())
      }
    }.start()
  }

  // --------------------------------------------------------------- pictures

  /** Small copies for the Library (see Pictures). */
  private val pictures = Executors.newFixedThreadPool(3)

  private fun work(invoke: Invoke, make: () -> Unit) = pictures.execute {
    try {
      make()
    } catch (e: Exception) {
      invoke.reject(e.message ?: e.toString())
    } catch (e: OutOfMemoryError) {
      invoke.reject("out of memory")
    }
  }

  @Command
  fun thumbnail(invoke: Invoke) {
    val args = invoke.parseArgs(PictureArgs::class.java)
    work(invoke) {
      val part = if (args.length > 0) Pictures.Part(args.offset, args.length) else null
      Pictures.thumbnail(File(args.path), File(args.dest), args.side, args.video, part)
      invoke.resolve()
    }
  }

  /**
   * Tells Android of new files, also those in folders: before that no gallery
   * and no file picker shows them.
   */
  @Command
  fun scan(invoke: Invoke) {
    val args = invoke.parseArgs(PathsArgs::class.java)
    work(invoke) {
      val files = args.paths.flatMap { path -> File(path).walk().filter { it.isFile }.map { it.path } }
      // (In parts: a very long list is more than one message can hold.)
      files.filterNot { it.endsWith(".part") }.chunked(200).forEach {
        MediaScannerConnection.scanFile(activity.applicationContext, it.toTypedArray(), null, null)
      }
      invoke.resolve()
    }
  }

  /** Answers with the path of a copy, or none when the picture will do. */
  @Command
  fun viewCopy(invoke: Invoke) {
    val args = invoke.parseArgs(PictureArgs::class.java)
    work(invoke) {
      val ret = JSObject()
      Pictures.view(File(args.path), activity.cacheDir, args.name)?.let { ret.put("path", it.path) }
      invoke.resolve(ret)
    }
  }

  // ----------------------------------------------------------------- system

  @Command
  fun locale(invoke: Invoke) {
    val ret = JSObject()
    ret.put("locale", Locale.getDefault().toLanguageTag())
    invoke.resolve(ret)
  }

  /**
   * Since Android 12 links of a site that has not verified the app open in
   * the browser unless the user adds them on this page of the app.
   */
  @Command
  fun openLinkSettings(invoke: Invoke) {
    val packageUri = Uri.parse("package:${activity.packageName}")
    val intent = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
      Intent(Settings.ACTION_APP_OPEN_BY_DEFAULT_SETTINGS, packageUri)
    } else {
      Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, packageUri)
    }
    try {
      activity.startActivity(intent)
    } catch (e: ActivityNotFoundException) {
      activity.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, packageUri))
    }
    invoke.resolve()
  }

  /**
   * Whether links of the supported sites open this app. Before Android 12
   * they always offer it; since then the user adds the sites, and any one
   * of them counts (few people use all fourteen addresses).
   */
  @Command
  fun linkStatus(invoke: Invoke) {
    val ret = JSObject()
    ret.put("granted", linksOpenHere())
    invoke.resolve(ret)
  }

  private fun linksOpenHere(): Boolean {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return true
    val manager = activity.getSystemService(DomainVerificationManager::class.java) ?: return false
    val state = try {
      manager.getDomainVerificationUserState(activity.packageName)
    } catch (e: PackageManager.NameNotFoundException) {
      null
    } ?: return false
    if (!state.isLinkHandlingAllowed) return false
    val hosts = state.hostToStateMap
    return hosts.values.any { it != DomainVerificationUserState.DOMAIN_STATE_NONE }
  }

  /**
   * The notification settings of the app: once the permission prompt was
   * declined twice, Android no longer shows it.
   */
  @Command
  fun openNotificationSettings(invoke: Invoke) {
    val intent = Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
      .putExtra(Settings.EXTRA_APP_PACKAGE, activity.packageName)
    try {
      activity.startActivity(intent)
    } catch (e: ActivityNotFoundException) {
      activity.startActivity(
        Intent(
          Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
          Uri.parse("package:${activity.packageName}")
        )
      )
    }
    invoke.resolve()
  }

  /** The color behind the system bars and the brightness of their icons. */
  @Command
  fun setBars(invoke: Invoke) {
    val args = invoke.parseArgs(BarArgs::class.java)
    val color = try {
      Color.parseColor(args.color)
    } catch (e: IllegalArgumentException) {
      invoke.reject("invalid-color")
      return
    }
    activity.runOnUiThread {
      val window = activity.window
      window.decorView.setBackgroundColor(color)
      val controller = WindowCompat.getInsetsController(window, window.decorView)
      controller.isAppearanceLightStatusBars = !args.dark
      controller.isAppearanceLightNavigationBars = !args.dark
      invoke.resolve()
    }
  }

  /** The text copied last, for "Paste": web views do not give it to a page. */
  @Command
  fun clipboard(invoke: Invoke) {
    activity.runOnUiThread {
      val board = activity.getSystemService(ClipboardManager::class.java)
      val text = board?.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)
        // (Not coerceToText: that reads a whole file another app copied.)
        ?.text
      val ret = JSObject()
      ret.put("text", text?.toString() ?: "")
      invoke.resolve(ret)
    }
  }

  /** The whole screen for a picture; a swipe from the edge shows the bars. */
  @Command
  fun setImmersive(invoke: Invoke) {
    val on = invoke.parseArgs(ImmersiveArgs::class.java).on
    activity.runOnUiThread {
      (activity as? MainActivity)?.fillScreen(on)
      invoke.resolve()
    }
  }

  companion object {
    const val STORAGE_PROVIDER = "com.android.externalstorage.documents"
  }
}
