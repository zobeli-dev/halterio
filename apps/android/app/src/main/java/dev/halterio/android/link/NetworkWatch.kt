package dev.halterio.android.link

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network

/** Whether what the system reports is another network than before. */
internal class NetworkChanges {
    private var current: String? = null
    private var wasOffline = false

    /** [network] names the one in use, null when there is none. The first one isn't a change; the same one again after none is. */
    fun isChange(network: String?): Boolean {
        if (network == null) {
            wasOffline = true
            return false
        }
        val change = wasOffline || (current != null && current != network)
        current = network
        wasOffline = false
        return change
    }
}

/** Calls back, on a system thread, when the phone moves to another network or gets one back. */
class NetworkWatch(context: Context, private val onChange: () -> Unit) : AutoCloseable {
    private val manager = context.getSystemService(ConnectivityManager::class.java)
    private val changes = NetworkChanges()

    // Called one at a time, always on the same thread.
    private val callback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            if (changes.isChange(network.toString())) onChange()
        }

        override fun onLost(network: Network) {
            changes.isChange(null)
        }
    }

    // Registering can fail (too many callbacks); reconnecting then waits for its timeouts.
    private val registered = runCatching { manager.registerDefaultNetworkCallback(callback) }.isSuccess

    override fun close() {
        if (registered) runCatching { manager.unregisterNetworkCallback(callback) }
    }
}
