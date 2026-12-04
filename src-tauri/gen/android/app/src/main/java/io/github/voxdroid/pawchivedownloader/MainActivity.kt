package io.github.voxdroid.pawchivedownloader

import android.content.ActivityNotFoundException
import android.content.Intent
import android.content.res.Configuration
import android.net.Uri
import android.os.Bundle
import android.view.View
import android.webkit.WebView
import androidx.activity.enableEdgeToEdge
import androidx.appcompat.app.AlertDialog
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import kotlin.math.roundToInt

class MainActivity : TauriActivity() {
  private var webView: WebView? = null

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    // Android draws apps under the status and navigation bars (always since
    // Android 15). The page keeps clear of them and of the keyboard: the
    // web view is inset by the bars, the display cutout and the keyboard,
    // and the color behind the bars follows the theme (ShellPlugin.setBars).
    val content = findViewById<View>(android.R.id.content)
    ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
      val bars = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout()
      )
      val ime = insets.getInsets(WindowInsetsCompat.Type.ime())
      view.setPadding(bars.left, bars.top, bars.right, maxOf(bars.bottom, ime.bottom))
      WindowInsetsCompat.CONSUMED
    }
    if (savedInstanceState == null) checkWebView()
  }

  /**
   * The pages need a recent web view (CSS color-mix, structuredClone and
   * the like). It is updated from the Play Store, but a phone that never
   * updated it would show a broken app, so it is asked for here.
   */
  private fun checkWebView() {
    val pkg = WebView.getCurrentWebViewPackage() ?: return
    val version = pkg.versionName ?: return
    val major = version.substringBefore('.').toIntOrNull() ?: return
    if (major >= MIN_WEBVIEW) return
    val name = pkg.applicationInfo?.loadLabel(packageManager)?.toString() ?: pkg.packageName
    AlertDialog.Builder(this)
      .setTitle(getString(R.string.webview_title, name))
      .setMessage(getString(R.string.webview_body, name, MIN_WEBVIEW, version))
      .setPositiveButton(R.string.webview_update) { _, _ -> openStore(pkg.packageName) }
      .setNegativeButton(R.string.webview_later, null)
      .show()
  }

  private fun openStore(packageName: String) {
    val store = Intent(Intent.ACTION_VIEW, Uri.parse("market://details?id=$packageName"))
    val web = Intent(
      Intent.ACTION_VIEW,
      Uri.parse("https://play.google.com/store/apps/details?id=$packageName")
    )
    for (intent in listOf(store, web)) {
      try {
        startActivity(intent)
        return
      } catch (e: ActivityNotFoundException) {
        // The next way.
      }
    }
  }

  override fun onWebViewCreate(webView: WebView) {
    this.webView = webView
    // An app, not a web page: two fingers zoom pictures in the viewers
    // (ZoomImage), never the whole interface.
    webView.settings.setSupportZoom(false)
    webView.settings.builtInZoomControls = false
    webView.settings.displayZoomControls = false
  }

  /**
   * The activity stays when the system's text size changes (see the
   * manifest), so the page follows it here, as a new web view would.
   */
  override fun onConfigurationChanged(newConfig: Configuration) {
    super.onConfigurationChanged(newConfig)
    webView?.settings?.textZoom = (newConfig.fontScale * 100).roundToInt()
  }

  /**
   * Back on the first page sends the app to the background instead of
   * closing it: downloads go on. Android 12 and later do this by themselves
   * only for apps that leave back to the system, and this one handles it
   * (WryActivity), so without this the activity would finish.
   */
  @Deprecated("Called by the back handling of WryActivity")
  override fun onBackPressed() {
    moveTaskToBack(true)
  }

  companion object {
    /** The oldest web view (Chrome) version the pages work with. */
    const val MIN_WEBVIEW = 111
  }
}
