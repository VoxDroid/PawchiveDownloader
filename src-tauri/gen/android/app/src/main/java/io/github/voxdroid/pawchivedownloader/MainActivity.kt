package io.github.voxdroid.pawchivedownloader

import android.os.Build
import android.os.Bundle
import android.view.View
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat

class MainActivity : TauriActivity() {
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

  /**
   * Back on the first page sends the app to the background instead of
   * closing it, as Android 12 and later do for every app: downloads go on.
   */
  @Deprecated("Called by the back handling of WryActivity")
  override fun onBackPressed() {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
      @Suppress("DEPRECATION")
      super.onBackPressed()
    } else {
      moveTaskToBack(true)
    }
  }
}
