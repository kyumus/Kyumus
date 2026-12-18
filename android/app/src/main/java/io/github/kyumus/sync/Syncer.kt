package io.github.kyumus.sync

import android.content.Context
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Environment
import android.os.StatFs
import android.provider.Settings
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.runInterruptible
import kotlinx.coroutines.withContext
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import uniffi.kyumus_ffi.KyumusException
import uniffi.kyumus_ffi.MusicLibrary
import uniffi.kyumus_ffi.PairedComputer
import uniffi.kyumus_ffi.PhoneSync
import uniffi.kyumus_ffi.SyncListener
import uniffi.kyumus_ffi.SyncProgress
import uniffi.kyumus_ffi.SyncResult
import java.io.File

/** Where syncing with the computer stands, for Settings. */
sealed interface SyncStatus {
    data object NotPaired : SyncStatus
    data object Pairing : SyncStatus
    data object Idle : SyncStatus
    data object NotOnWifi : SyncStatus
    /** Android 17 on: not allowed onto the local network yet. */
    data object NeedsPermission : SyncStatus
    data object Connecting : SyncStatus
    data class Syncing(val progress: SyncProgress?) : SyncStatus
    /** Connected and up to date, waiting for the computer to send more. */
    data object UpToDate : SyncStatus
    data class Failed(val message: String) : SyncStatus
}

/**
 * Syncs with the paired computer while Kyumus is open, or (with [background]
 * on) while music plays: a sync, then a wait on the same connection until
 * the computer has more, then again. Otherwise, with [background] on,
 * [SyncWorker] syncs once every so often on Wi-Fi. Plugged into the
 * computer, [CableService] syncs by cable instead ([cable]). Music arrives
 * in Music/Kyumus; [arrived] says when to rescan.
 */
class Syncer(private val context: Context, private val library: () -> MusicLibrary) {
    /** Where music from the computer goes. */
    val folder = File(Environment.getExternalStorageDirectory(), "${Environment.DIRECTORY_MUSIC}/Kyumus")

    private val sync: PhoneSync by lazy {
        PhoneSync(File(context.filesDir, "sync").path, folder.path, deviceName())
    }

    /** The cable's own, so the network's doesn't take its connection. */
    private val cableSync: PhoneSync by lazy {
        PhoneSync(File(context.filesDir, "sync").path, folder.path, deviceName())
    }

    /** Plugged into the computer, with Kyumus using the cable. */
    private val _byCable = MutableStateFlow(false)
    val byCable: StateFlow<Boolean> = _byCable

    /** The cable in use, so Forget can end its session. */
    @Volatile
    private var cableLink: AccessoryLink? = null
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var loop: Job? = null

    private val _computer = MutableStateFlow<PairedComputer?>(null)
    val computer: StateFlow<PairedComputer?> = _computer

    private val _status = MutableStateFlow<SyncStatus>(SyncStatus.Idle)
    val status: StateFlow<SyncStatus> = _status

    /** When music came or went: the library should rescan. */
    private val _arrived = MutableSharedFlow<Unit>(extraBufferCapacity = 1)
    val arrived: SharedFlow<Unit> = _arrived

    private val prefs = context.getSharedPreferences("sync", Context.MODE_PRIVATE)

    private val _lastSynced = MutableStateFlow(prefs.getLong("last-synced", 0L))
    val lastSynced: StateFlow<Long> = _lastSynced

    /** Held back on the computer at the last sync: no room here. */
    private val _waiting = MutableStateFlow(
        Waiting(prefs.getInt("waiting-albums", 0), prefs.getLong("waiting-bytes", 0L)),
    )
    val waiting: StateFlow<Waiting> = _waiting

    /** Rises when music from the computer comes or goes: space to read again. */
    private val _changes = MutableStateFlow(0)
    val changes: StateFlow<Int> = _changes

    /** Whether to sync while music plays, and now and then on Wi-Fi. */
    private val _background = MutableStateFlow(prefs.getBoolean("background", true))
    val background: StateFlow<Boolean> = _background

    /** One sync at a time: the live loop's or [syncOnce]'s. */
    private val syncing = Mutex()

    private val notices = TransferNotices(context)

    init {
        // Shows music arriving in a notification, from the app, the
        // background worker or the cable alike.
        scope.launch { status.collect { notices.update(it, _computer.value?.name) } }
        scope.launch {
            _computer.value = sync.computer()
            if (_computer.value == null) _status.value = SyncStatus.NotPaired else if (wanted()) start()
            schedule()
        }
    }

    fun setBackground(on: Boolean) {
        prefs.edit().putBoolean("background", on).apply()
        _background.value = on
        schedule()
        if (!on) hold(PLAYING, false)
    }

    private fun schedule() =
        SyncWorker.schedule(context, _background.value && _computer.value != null)

    private fun deviceName(): String =
        Settings.Global.getString(context.contentResolver, Settings.Global.DEVICE_NAME)?.takeIf { it.isNotBlank() }
            ?: "${Build.MANUFACTURER} ${Build.MODEL}"

    fun isPairingCode(text: String) = sync.isPairingCode(text)

    /** The paired computer, read now (for [CableService], which may start before [computer] is). */
    fun pairedComputer(): PairedComputer? = sync.computer()

    /** Whether the computer on the cable, which gave [serial], is the paired one. */
    fun isPairedComputer(serial: String?) = serial != null && sync.isPairedComputer(serial)

    /** Whether music can be written to Music/Kyumus ("All files access"). */
    fun canWrite() = Environment.isExternalStorageManager()

    /** Whether Kyumus may reach the computer on the home network. */
    fun hasLocalNetwork(): Boolean =
        Build.VERSION.SDK_INT < 37 ||
            context.checkSelfPermission(LOCAL_NETWORK) == PackageManager.PERMISSION_GRANTED

    /** Pairs with the computer whose code was scanned, then syncs. */
    fun pair(code: String) {
        stop()
        if (!hasLocalNetwork()) {
            _status.value = SyncStatus.NeedsPermission
            return
        }
        _status.value = SyncStatus.Pairing
        scope.launch {
            try {
                val c = withMulticast { sync.pair(code) }
                _computer.value = c
                _status.value = SyncStatus.Idle
                schedule()
                start()
            } catch (e: KyumusException) {
                _status.value = SyncStatus.Failed(e.message ?: "Pairing failed")
            }
        }
    }

    fun forget() {
        cableLink?.close()
        stop()
        scope.launch {
            sync.forget()
            _computer.value = null
            _status.value = SyncStatus.NotPaired
            schedule()
        }
    }

    /** What keeps the live loop going: Kyumus on screen, music playing. */
    private val holders = mutableSetOf<String>()

    private fun wanted() = synchronized(holders) { holders.isNotEmpty() }

    private fun hold(who: String, on: Boolean) {
        val any = synchronized(holders) {
            if (on) holders.add(who) else holders.remove(who)
            holders.isNotEmpty()
        }
        if (any) start() else stop()
    }

    /** Kyumus is on screen, or not. */
    fun foreground(on: Boolean) = hold(SCREEN, on)

    /** The playback service runs, or not: with [background] on, sync meanwhile. */
    fun playing(on: Boolean) = hold(PLAYING, on && _background.value)

    /**
     * One sync, from [SyncWorker], unless the live loop is running. Breaking
     * it off (the worker stopped) breaks the connection; what arrived stays,
     * and a part-received file resumes next time.
     */
    suspend fun syncOnce() {
        if (_computer.value == null) _computer.value = sync.computer()
        if (loop?.isActive == true || _computer.value == null ||
            !Environment.isExternalStorageManager() || !hasLocalNetwork() || !onLocalNetwork()
        ) {
            return
        }
        syncing.withLock {
            try {
                coroutineScope {
                    val job = async(Dispatchers.IO) { syncFinding() }
                    try {
                        job.await()
                    } catch (e: CancellationException) {
                        sync.cancel()
                        throw e
                    }
                }
                if (_status.value !is SyncStatus.Failed) _status.value = SyncStatus.Idle
            } catch (e: KyumusException) {
                _status.value = SyncStatus.Failed(e.message ?: "Sync failed")
            } finally {
                // No wait: the connection goes.
                sync.cancel()
            }
        }
    }

    /**
     * A sync. If the computer isn't where it was, Android's own discovery
     * looks for it, and with a new address it is tried once more.
     */
    private suspend fun syncFinding() {
        try {
            withMulticast { syncBlocking() }
        } catch (e: KyumusException) {
            val c = _computer.value ?: throw e
            val addrs = Discovery.find(context, c.id)
            if (addrs.isEmpty() || addrs.first() == c.addrs.firstOrNull()) throw e
            sync.found(addrs)
            _computer.value = sync.computer()
            withMulticast { syncBlocking() }
        }
    }

    /** A sync, noting when it ended and whether music came or went. */
    private fun syncBlocking() =
        synced(sync.sync(library(), freeBytes(), Listener()))

    private fun freeBytes() = StatFs(folder.parentFile!!.path).availableBytes.toULong()

    private fun synced(result: SyncResult) {
        val now = System.currentTimeMillis()
        _lastSynced.value = now
        val waiting = Waiting(result.waitingAlbums.toInt(), result.waitingBytes.toLong())
        _waiting.value = waiting
        prefs.edit().putLong("last-synced", now)
            .putInt("waiting-albums", waiting.albums).putLong("waiting-bytes", waiting.bytes).apply()
        if (result.added > 0u || result.removed > 0u) {
            _changes.value++
            _arrived.tryEmit(Unit)
        }
    }

    /** Whether the file at [path] is music from the computer. */
    fun isSynced(path: String) = path.startsWith(folder.path + "/")

    /**
     * Removes music from the computer, to make room: the tracks at [paths]
     * and their album's cover and lyrics. The computer stops sending it at
     * the next sync (soon, if connected). Returns the bytes freed.
     */
    suspend fun remove(paths: List<String>): Long {
        val r = withContext(Dispatchers.IO) { sync.remove(paths) }
        _changes.value++
        _arrived.tryEmit(Unit)
        soon()
        return r.freedBytes.toLong()
    }

    /** Music from the computer here, and the room left, in bytes. */
    suspend fun space(): Space = withContext(Dispatchers.IO) {
        Space(sync.syncedBytes().toLong(), freeBytes().toLong())
    }

    data class Waiting(val albums: Int, val bytes: Long)

    data class Space(val synced: Long, val free: Long)

    /**
     * Plugged into the paired computer: syncs by cable until it is
     * unplugged (or Kyumus on the computer stays away). Meanwhile the
     * network isn't used.
     */
    suspend fun cable(link: AccessoryLink) {
        if (_computer.value == null) _computer.value = sync.computer()
        _byCable.value = true
        cableLink = link
        stop()
        var pause = 2_000L
        try {
            while (currentCoroutineContext().isActive && !link.closed && sync.computer() != null) {
                _status.value = SyncStatus.Connecting
                try {
                    syncing.withLock { synced(cableSync.syncByCable(library(), freeBytes(), Listener(), link)) }
                    pause = 2_000L
                    _status.value = SyncStatus.UpToDate
                    // Until the computer has more, or the cable goes quiet
                    // (Kyumus there closed): then a new sync, which waits
                    // until it is back.
                    cableSync.waitForChanges()
                } catch (e: KyumusException) {
                    if (link.closed) break
                    _status.value = SyncStatus.Failed(e.message ?: "Sync failed")
                    delay(pause)
                    pause = (pause * 2).coerceAtMost(30_000L)
                }
            }
        } finally {
            cableSync.cancel()
            cableLink = null
            _byCable.value = false
            if (sync.computer() == null) {
                _status.value = SyncStatus.NotPaired
            } else if (_status.value !is SyncStatus.Failed) {
                _status.value = SyncStatus.Idle
            }
            if (wanted()) start()
        }
    }

    /** While Kyumus is on screen: sync, and keep listening for more. */
    fun start() {
        // Without "All files access" nothing can be written to Music. By
        // cable, the cable is used instead.
        if (loop?.isActive == true || _computer.value == null || !Environment.isExternalStorageManager() ||
            _byCable.value
        ) {
            return
        }
        if (!hasLocalNetwork()) {
            _status.value = SyncStatus.NeedsPermission
            return
        }
        loop = scope.launch { run() }
    }

    fun stop() {
        loop?.cancel()
        loop = null
        sync.cancel()
        // By cable, the status is the cable's.
        if (_computer.value != null && !_byCable.value && _status.value !is SyncStatus.Failed &&
            _status.value != SyncStatus.NeedsPermission
        ) {
            _status.value = SyncStatus.Idle
        }
    }

    private var soonJob: Job? = null

    /**
     * Something to send back (a play, a favourite): sync in half a minute,
     * so a few go together. Only while connected and waiting; otherwise
     * they go with the next sync anyway. By cable, which can't be broken
     * off, they go at the computer's next ping (every 30 s).
     */
    fun soon() {
        if (_byCable.value) {
            cableSync.syncAgain()
            return
        }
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
                syncing.withLock { syncFinding() }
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

    companion object {
        /** Android 17's permission for the local network. */
        const val LOCAL_NETWORK = "android.permission.ACCESS_LOCAL_NETWORK"
        private const val SCREEN = "screen"
        private const val PLAYING = "playing"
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
