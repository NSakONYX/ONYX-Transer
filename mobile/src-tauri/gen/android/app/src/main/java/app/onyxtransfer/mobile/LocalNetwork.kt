package app.onyxtransfer.mobile

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.wifi.WifiInfo
import android.net.wifi.WifiManager
import app.tauri.plugin.JSObject

/**
 * Keeps the connections of the app in the local network. Android would otherwise use the mobile
 * network for everything as soon as the Wi-Fi has no internet.
 */
class LocalNetwork(context: Context, private val changed: () -> Unit) {
  private val connectivity = context.getSystemService(ConnectivityManager::class.java)
  private val networks = LinkedHashSet<Network>()
  private val multicast = context.getSystemService(WifiManager::class.java)
    .createMulticastLock("onyx:discovery").apply { setReferenceCounted(false) }

  private val callback = object : ConnectivityManager.NetworkCallback() {
    override fun onAvailable(network: Network) = update { networks.add(network) }

    override fun onLost(network: Network) = update { networks.remove(network) }

    override fun onLinkPropertiesChanged(network: Network, properties: LinkProperties) = changed()
  }

  fun start() {
    val request = NetworkRequest.Builder()
      .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
      .addTransportType(NetworkCapabilities.TRANSPORT_ETHERNET)
      .removeCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
      .build()
    connectivity.registerNetworkCallback(request, callback)
  }

  @Synchronized
  private fun update(change: () -> Unit) {
    change()
    connectivity.bindProcessToNetwork(networks.lastOrNull())
    changed()
  }

  /** What Android tells about the network that the app uses. Unknown values are missing. */
  @Synchronized
  fun describe(): JSObject {
    val answer = JSObject()
    val capabilities = networks.lastOrNull()?.let(connectivity::getNetworkCapabilities) ?: return answer
    if (!capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) {
      if (capabilities.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)) answer.put("kind", "ethernet")
      return answer
    }
    answer.put("kind", "wifi")
    val wifi = capabilities.transportInfo as? WifiInfo ?: return answer
    if (wifi.frequency > 0) answer.put("megahertz", wifi.frequency)
    if (wifi.txLinkSpeedMbps > 0) answer.put("send_mbps", wifi.txLinkSpeedMbps)
    if (wifi.rxLinkSpeedMbps > 0) answer.put("receive_mbps", wifi.rxLinkSpeedMbps)
    return answer
  }

  /** Receive announcements of other devices. This costs energy, so it ends with their use. */
  fun listen(enabled: Boolean) {
    if (enabled) multicast.acquire() else if (multicast.isHeld) multicast.release()
  }
}
