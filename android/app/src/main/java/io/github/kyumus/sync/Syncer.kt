package io.github.kyumus.sync

import android.content.Context
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Environment
import android.os.StatFs
import android.provider.Settings
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.runInterruptible
import uniffi.kyumus_ffi.KyumusException
import uniffi.kyumus_ffi.MusicLibrary
import uniffi.kyumus_ffi.PairedComputer
import uniffi.kyumus_ffi.PhoneSync
import uniffi.kyumus_ffi.SyncListener
import uniffi.kyumus_ffi.SyncProgress
import java.io.File

/** Where syncing with the computer stands, for Settings. */
sealed interface SyncStatus {
    data object NotPaired : SyncStatus
    data object Pairing : SyncStatus
    data object Idle : SyncStatus
    data object NotOnWifi : SyncStatus
    data object Connecting : SyncStatus
    data class Syncing(val progress: SyncProgress?) : SyncStatus
    /** Connected and up to date, waiting for the computer to send more. */
    data object UpToDate : SyncStatus
    data class Failed(val message: String) : SyncStatus
}

/**
 * Syncs with the paired computer while Kyumus is open: a sync, then a wait
 * on the same connection until the computer has more, then again. Music
 * arrives in Music/Kyumus; [arrived] says when to rescan.
 */
class Syncer(private val context: Context, private val library: () -> MusicLibrary) {
    /** Where music from the computer goes. */
    val folder = File(Environment.getExternalStorageDirectory(), "${Environment.DIRECTORY_MUSIC}/Kyumus")

    private val sync: PhoneSync by lazy {
        PhoneSync(File(context.filesDir, "sync").path, folder.path, deviceName())
    }
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var loop: Job? = null

    private val _computer = MutableStateFlow<PairedComputer?>(null)
    val computer: StateFlow<PairedComputer?> = _computer

    private val _status = MutableStateFlow<SyncStatus>(SyncStatus.Idle)
    val status: StateFlow<SyncStatus> = _status

    /** When music came or went: the library should rescan. */
    private val _arrived = MutableSharedFlow<Unit>(extraBufferCapacity = 1)
    val arrived: SharedFlow<Unit> = _arrived

    private val _lastSynced = MutableStateFlow(0L)
    val lastSynced: StateFlow<Long> = _lastSynced

    init {
        scope.launch {
            _computer.value = sync.computer()
            if (_computer.value == null) _status.value = SyncStatus.NotPaired else if (wanted) start()
        }
    }

    private fun deviceName(): String =
        Settings.Global.getString(context.contentResolver, Settings.Global.DEVICE_NAME)?.takeIf { it.isNotBlank() }
            ?: "${Build.MANUFACTURER} ${Build.MODEL}"

    fun isPairingCode(text: String) = sync.isPairingCode(text)

    /** Pairs with the computer whose code was scanned, then syncs. */
    fun pair(code: String) {
        stop()
        _status.value = SyncStatus.Pairing
        scope.launch {
            try {
                val c = withMulticast { sync.pair(code) }
                _computer.value = c
                _status.value = SyncStatus.Idle
                start()
            } catch (e: KyumusException) {
                _status.value = SyncStatus.Failed(e.message ?: "Pairing failed")
            }
        }
    }

    fun forget() {
        stop()
        scope.launch {
            sync.forget()
            _computer.value = null
            _status.value = SyncStatus.NotPaired
        }
    }

    /** Whether Kyumus is on screen (and so syncing). */
    @Volatile private var wanted = false

    fun foreground(on: Boolean) {
        wanted = on
        if (on) start() else stop()
    }

    /** While Kyumus is on screen: sync, and keep listening for more. */
    fun start() {
        // Without "All files access" nothing can be written to Music.
        if (loop?.isActive == true || _computer.value == null || !Environment.isExternalStorageManager()) return
        loop = scope.launch { run() }
    }

    fun stop() {
        loop?.cancel()
        loop = null
        sync.cancel()
        if (_computer.value != null && _status.value !is SyncStatus.Failed) _status.value = SyncStatus.Idle
    }

    private var soonJob: Job? = null

    /**
     * Something to send back (a play, a favourite): sync in half a minute,
     * so a few go together. Only while connected and waiting; otherwise
     * they go with the next sync anyway.
     */
    fun soon() {
        if (soonJob?.isActive == true) return
        soonJob = scope.launch {
            delay(30_000)
            if (_status.value == SyncStatus.UpToDate) syncNow()
        }
    }

    /** Sync now: breaks off a wait (or a pause after a failure). */
    fun syncNow() {
        stop()
        start()
    }

    private suspend fun run() {
        var pause = 15_000L
        while (currentCoroutineContext().isActive) {
            if (!onLocalNetwork()) {
                _status.value = SyncStatus.NotOnWifi
                delay(15_000)
                continue
            }
            _status.value = SyncStatus.Connecting
            try {
                val result = withMulticast {
                    sync.sync(library(), StatFs(folder.parentFile!!.path).availableBytes.toULong(), Listener())
                }
                _lastSynced.value = System.currentTimeMillis()
                if (result.added > 0u || result.removed > 0u) _arrived.tryEmit(Unit)
                pause = 15_000L
                _status.value = SyncStatus.UpToDate
                // Until the computer has more (true), or the connection ends.
                val more = runInterruptible { sync.waitForChanges() }
                if (!more) {
                    _status.value = SyncStatus.Idle
                    delay(10_000)
                }
            } catch (e: KyumusException) {
                // Broken off by stop(): not a failure.
                if (!currentCoroutineContext().isActive) return
                _status.value = SyncStatus.Failed(e.message ?: "Sync failed")
                delay(pause)
                pause = (pause * 2).coerceAtMost(120_000L)
            }
        }
    }

    private inner class Listener : SyncListener {
        override fun progress(progress: SyncProgress) {
            _status.value = SyncStatus.Syncing(progress)
        }
    }

    private fun onLocalNetwork(): Boolean {
        val cm = context.getSystemService(ConnectivityManager::class.java) ?: return true
        val caps = cm.getNetworkCapabilities(cm.activeNetwork) ?: return false
        return caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) ||
            caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)
    }

    /** Android drops multicast (mDNS) unless an app holds this lock. */
    private inline fun <T> withMulticast(f: () -> T): T {
        val wifi = context.applicationContext.getSystemService(WifiManager::class.java)
        val lock = wifi?.createMulticastLock("kyumus-sync")?.apply { setReferenceCounted(false); acquire() }
        try {
            return f()
        } finally {
            lock?.release()
        }
    }
}
