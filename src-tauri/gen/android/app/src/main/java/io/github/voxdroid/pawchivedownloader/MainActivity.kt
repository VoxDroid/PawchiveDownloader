package io.github.voxdroid.pawchivedownloader

import android.content.ActivityNotFoundException
import android.content.Intent
import android.content.res.Configuration
import android.graphics.Color
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.View
import android.webkit.WebView
import androidx.annotation.RequiresApi
import androidx.activity.OnBackPressedCallback
import androidx.activity.SystemBarStyle
import androidx.activity.enableEdgeToEdge
import androidx.appcompat.app.AlertDialog
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import java.lang.ref.WeakReference
import kotlin.math.roundToInt

class MainActivity : TauriActivity() {
  private var webView: WebView? = null

  private val handler = Handler(Looper.getMainLooper())

  /**
   * Back asks the page first (window.pdlBack, BrowsePage.svelte): it knows
   * the posts and creators opened in it, which are no entries in the web
   * view's history, and the web view skips entries made without a touch.
   * Then the history, which closes dialogs and leaves a tab. On the first
   * page the app goes to the background instead of closing: downloads go on.
   */
  private val pageBack = object : OnBackPressedCallback(true) {
    override fun handleOnBackPressed() {
      val view = webView
      if (view == null) {
        moveTaskToBack(true)
        return
      }
      view.evaluateJavascript("window.pdlBack?.() === true") { taken ->
        if (taken == "true") return@evaluateJavascript
        if (view.canGoBack()) view.goBack() else moveTaskToBack(true)
      }
    }
  }

  override fun onCreate(savedInstanceState: Bundle?) {
    current = WeakReference(this)
    // Light icons, as the start is dark whatever the phone's mode: until the
    // page is there and sets its own (ShellPlugin.setBars).
    val bars = SystemBarStyle.dark(Color.TRANSPARENT)
    enableEdgeToEdge(bars, bars)
    onBackPressedDispatcher.addCallback(pageBack)
    // (Before Tauri reads it.)
    keepSharedTextWhole(intent)
    super.onCreate(savedInstanceState)
    // Android draws apps under the status and navigation bars (always since
    // Android 15). The page keeps clear of them and of the keyboard: the
    // web view is inset by the bars, the display cutout and the keyboard,
    // and the color behind the bars follows the theme (ShellPlugin.setBars).
    val content = findViewById<View>(android.R.id.content)
    ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
      val cutout = insets.getInsets(WindowInsetsCompat.Type.displayCutout())
      val bars = if (immersive) Insets.NONE else {
        Insets.max(insets.getInsets(WindowInsetsCompat.Type.systemBars()), cutout)
      }
      tellCutout(if (immersive) cutout else Insets.NONE)
      val ime = insets.getInsets(WindowInsetsCompat.Type.ime())
      view.setPadding(bars.left, bars.top, bars.right, maxOf(bars.bottom, ime.bottom))
      WindowInsetsCompat.CONSUMED
    }
    if (savedInstanceState == null) checkWebView()
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && webViewMajor() >= MIN_WEBVIEW) {
      holdSplash()
    }
  }

  override fun onNewIntent(intent: Intent) {
    keepSharedTextWhole(intent)
    super.onNewIntent(intent)
  }

  /**
   * Tauri takes shared text that begins with a link for one address, which
   * drops its line breaks and glues the lines together. With a dash in front
   * no text reads as an address, so it arrives whole; only the links in it
   * are used (OpenedLinks in android.rs). The text comes from another app:
   * one that cannot be read is left alone.
   */
  private fun keepSharedTextWhole(intent: Intent?) {
    if (intent?.action != Intent.ACTION_SEND || intent.type != "text/plain") return
    try {
      // (Styled text, too, which Tauri alone would not see.)
      val text = intent.getCharSequenceExtra(Intent.EXTRA_TEXT) ?: return
      intent.putExtra(Intent.EXTRA_TEXT, "- $text")
    } catch (e: RuntimeException) {
      // Extras that do not unpack.
    }
  }

  /**
   * Android 12 and later: the splash screen stays over the app until the
   * page has its first real screen and the web view has drawn it, then
   * fades. Without this the splash gave way to an empty window while the
   * web view started, then to the page's own loading screen. The page says
   * it is ready with data-ready on its root (App.svelte); after
   * SPLASH_MAX_MS the splash goes in any case.
   */
  @RequiresApi(Build.VERSION_CODES.S)
  private fun holdSplash() {
    val started = SystemClock.uptimeMillis()
    splashScreen.setOnExitAnimationListener { splash ->
      var gone = false
      fun leave() {
        if (gone) return
        gone = true
        splash.animate()
          .alpha(0f)
          .setDuration(SPLASH_FADE_MS)
          .withEndAction { splash.remove() }
          .start()
      }
      fun check() {
        if (gone) return
        val view = webView
        if (view == null || SystemClock.uptimeMillis() - started > SPLASH_MAX_MS) {
          leave()
          return
        }
        view.evaluateJavascript("document.documentElement?.dataset.ready === '1'") { result ->
          if (result == "true") {
            view.postVisualStateCallback(
              0,
              object : WebView.VisualStateCallback() {
                override fun onComplete(requestId: Long) = leave()
              }
            )
          } else {
            handler.postDelayed({ check() }, SPLASH_POLL_MS)
          }
        }
      }
      // Whatever happens to the page, the splash does not stay.
      handler.postDelayed({ leave() }, SPLASH_MAX_MS)
      check()
    }
  }

  /** A picture has the whole screen: no bars, and it goes under the camera. */
  private var immersive = false

  fun fillScreen(on: Boolean) {
    immersive = on
    val bars = WindowCompat.getInsetsController(window, window.decorView)
    bars.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
    val all = WindowInsetsCompat.Type.systemBars()
    if (on) bars.hide(all) else bars.show(all)
    ViewCompat.requestApplyInsets(findViewById(android.R.id.content))
  }

  /** Where the camera is, for the controls over the picture (viewer.css). */
  private fun tellCutout(cutout: Insets) {
    val density = resources.displayMetrics.density
    val sides = listOf(
      "top" to cutout.top, "right" to cutout.right,
      "bottom" to cutout.bottom, "left" to cutout.left
    ).joinToString(";") { (side, size) ->
      "s.setProperty('--cut-$side','${(size / density).roundToInt()}px')"
    }
    webView?.evaluateJavascript("{const s=document.documentElement.style;$sides}", null)
  }

  private fun webViewMajor(): Int =
    WebView.getCurrentWebViewPackage()?.versionName?.substringBefore('.')?.toIntOrNull() ?: 0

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
    // (Older ones cannot even read the app's scripts: nothing to go on to.)
    val hopeless = major < READS_SCRIPTS
    AlertDialog.Builder(this)
      .setCancelable(!hopeless)
      .setTitle(getString(R.string.webview_title, name))
      .setMessage(
        getString(
          if (hopeless) R.string.webview_too_old else R.string.webview_body,
          name, MIN_WEBVIEW, version
        )
      )
      .setPositiveButton(R.string.webview_update) { _, _ ->
        openStore(pkg.packageName)
        if (hopeless) finish()
      }
      .setNegativeButton(if (hopeless) android.R.string.cancel else R.string.webview_later) { _, _ ->
        if (hopeless) finish()
      }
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

  override fun onWebViewHistoryChanged(webView: WebView) {
    super.onWebViewHistoryChanged(webView)
    askPageFirst()
  }

  override fun onResume() {
    super.onResume()
    askPageFirst()
  }

  /**
   * The callback added last is asked first. Tauri's own (AppPlugin) comes with
   * the web view and is added again each time the app is opened, so this one
   * has to follow it.
   */
  private fun askPageFirst() {
    pageBack.remove()
    onBackPressedDispatcher.addCallback(pageBack)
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

  companion object {
    /** The oldest web view (Chrome) version the pages work with. */
    const val MIN_WEBVIEW = 111

    /** The oldest one that runs the app at all. */
    const val READS_SCRIPTS = 92

    /** The screen on show, for the plugin (ShellPlugin). */
    var current: WeakReference<MainActivity>? = null
      private set

    /** The longest the splash screen waits for the page. */
    const val SPLASH_MAX_MS = 5000L
    const val SPLASH_POLL_MS = 50L
    const val SPLASH_FADE_MS = 180L
  }
}
