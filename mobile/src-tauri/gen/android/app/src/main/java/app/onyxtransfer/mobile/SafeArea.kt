package app.onyxtransfer.mobile

import android.webkit.WebView
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import java.util.Locale

/**
 * Tells the page how much of it is behind the system bars, a camera and the keyboard. Not all
 * versions of the WebView pass this on themselves.
 */
object SafeArea {
  private var webView: WebView? = null
  private var script = ""

  fun attach(webView: WebView) {
    this.webView = webView
    ViewCompat.setOnApplyWindowInsetsListener(webView) { view, insets ->
      val bars = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout()
      )
      val keyboard = insets.getInsets(WindowInsetsCompat.Type.ime()).bottom
      val density = view.resources.displayMetrics.density
      val values = mapOf(
        "top" to bars.top,
        "right" to bars.right,
        "bottom" to maxOf(bars.bottom, keyboard),
        "left" to bars.left
      )
      script = values.entries.joinToString("") { (side, pixels) ->
        val size = String.format(Locale.ROOT, "%.1f", pixels / density)
        "root.style.setProperty('--inset-$side','${size}px');"
      } + "root.dataset.keyboard='${keyboard > 0}';"
      apply()
      // The page handles all of it, so the WebView must not do the same again.
      WindowInsetsCompat.CONSUMED
    }
    ViewCompat.requestApplyInsets(webView)
  }

  /** A page that has just been loaded does not have the values yet. */
  fun apply() {
    if (script.isNotEmpty()) {
      // The first values arrive before there is any page.
      webView?.evaluateJavascript("{const root=document.documentElement;if(root){$script}}", null)
    }
  }
}
