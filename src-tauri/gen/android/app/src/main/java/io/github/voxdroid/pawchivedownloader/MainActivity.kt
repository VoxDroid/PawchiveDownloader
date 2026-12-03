package io.github.voxdroid.pawchivedownloader

import android.content.res.Configuration
import android.os.Bundle
import android.view.View
import android.webkit.WebView
import androidx.activity.enableEdgeToEdge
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
  }

  override fun onWebViewCreate(webView: WebView) {
    this.webView = webView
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
}
