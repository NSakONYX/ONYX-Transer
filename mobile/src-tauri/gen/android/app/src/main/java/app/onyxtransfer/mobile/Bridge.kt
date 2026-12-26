package app.onyxtransfer.mobile

import androidx.annotation.Keep
import app.tauri.plugin.Invoke
import java.lang.reflect.InvocationTargetException
import java.util.concurrent.CompletableFuture

/**
 * Lets the core use the commands of the plugin while the app has no window, for example after the
 * user has removed it from the recent apps. Tauri itself needs an activity for every command.
 */
@Keep
class Bridge(private val plugin: SystemPlugin) {
  /** Give this object to `bridge.rs`. */
  external fun connect()

  /** Run a command on the thread of the core. The first character tells whether it succeeded. */
  fun call(command: String, data: String): String {
    val answer = CompletableFuture<String>()
    val respond = { outcome: Long, result: String ->
      answer.complete((if (outcome == RESOLVED) "+" else "-") + result)
      Unit
    }
    val invoke = Invoke(0, command, RESOLVED, REJECTED, respond, data, plugin.jsonMapper())
    try {
      plugin.handle!!.invoke(invoke)
    } catch (error: Exception) {
      val cause = (error as? InvocationTargetException)?.targetException ?: error
      invoke.reject(cause.message ?: "Android refused this action.")
    }
    return answer.get()
  }

  companion object {
    private const val RESOLVED = 0L
    private const val REJECTED = 1L
  }
}
