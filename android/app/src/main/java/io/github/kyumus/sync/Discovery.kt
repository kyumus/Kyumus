package io.github.kyumus.sync

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.os.Build
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.withTimeoutOrNull
import java.net.Inet6Address
import java.net.InetAddress
import java.util.concurrent.Executors

/**
 * Finds the computer on the home network with Android's own mDNS
 * (NsdManager). Kyumus's Rust side also looks, but some phones don't pass
 * an app's own multicast replies along; Android's service always sees them.
 */
object Discovery {
    private const val SERVICE = "_kyumus._tcp"

    /** The computer with device ID [id], as "host:port" addresses; empty if not found in time. */
    suspend fun find(context: Context, id: String, timeoutMs: Long = 5_000): List<String> {
        val nsd = context.getSystemService(NsdManager::class.java) ?: return emptyList()
        val found = Channel<List<String>>(Channel.UNLIMITED)
        val executor = Executors.newSingleThreadExecutor()
        val callbacks = mutableListOf<NsdManager.ServiceInfoCallback>()

        fun resolved(info: NsdServiceInfo) {
            val txtId = info.attributes["id"]?.let { String(it) }
            if (txtId != id) return
            val hosts: List<InetAddress> = if (Build.VERSION.SDK_INT >= 34) info.hostAddresses else listOfNotNull(info.host)
            found.trySend(
                hosts.filterNot { it is Inet6Address && it.isLinkLocalAddress }
                    .map { if (it is Inet6Address) "[${it.hostAddress}]:${info.port}" else "${it.hostAddress}:${info.port}" },
            )
        }

        val discovery = object : NsdManager.DiscoveryListener {
            override fun onServiceFound(service: NsdServiceInfo) {
                if (Build.VERSION.SDK_INT >= 34) {
                    val cb = object : NsdManager.ServiceInfoCallback {
                        override fun onServiceUpdated(info: NsdServiceInfo) = resolved(info)
                        override fun onServiceInfoCallbackRegistrationFailed(code: Int) {}
                        override fun onServiceLost() {}
                        override fun onServiceInfoCallbackUnregistered() {}
                    }
                    synchronized(callbacks) { callbacks.add(cb) }
                    nsd.registerServiceInfoCallback(service, executor, cb)
                } else {
                    @Suppress("DEPRECATION")
                    nsd.resolveService(
                        service,
                        object : NsdManager.ResolveListener {
                            override fun onServiceResolved(info: NsdServiceInfo) = resolved(info)
                            override fun onResolveFailed(info: NsdServiceInfo, code: Int) {}
                        },
                    )
                }
            }

            override fun onServiceLost(service: NsdServiceInfo) {}
            override fun onDiscoveryStarted(type: String) {}
            override fun onDiscoveryStopped(type: String) {}
            override fun onStartDiscoveryFailed(type: String, code: Int) {
                found.trySend(emptyList())
            }
            override fun onStopDiscoveryFailed(type: String, code: Int) {}
        }

        nsd.discoverServices(SERVICE, NsdManager.PROTOCOL_DNS_SD, discovery)
        try {
            return withTimeoutOrNull(timeoutMs) {
                var addrs: List<String>
                do {
                    addrs = found.receive()
                } while (addrs.isEmpty())
                addrs
            } ?: emptyList()
        } finally {
            runCatching { nsd.stopServiceDiscovery(discovery) }
            if (Build.VERSION.SDK_INT >= 34) {
                synchronized(callbacks) { callbacks.forEach { runCatching { nsd.unregisterServiceInfoCallback(it) } } }
            }
            executor.shutdown()
        }
    }
}
