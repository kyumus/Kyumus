package io.github.kyumus.sync

import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.hardware.usb.UsbAccessory
import android.hardware.usb.UsbManager
import android.os.Bundle
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.widget.Toast
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import androidx.core.content.IntentCompat
import io.github.kyumus.KyumusApp
import io.github.kyumus.MainActivity
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import uniffi.kyumus_ffi.CableLink
import java.io.Closeable
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.IOException
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread

/** What the desktop calls itself when it asks for accessory mode. */
private const val MANUFACTURER = "Kyumus"
private const val MODEL = "Kyumus Sync"

/**
 * The phone's end of the USB cable: Android's accessory file, handed to
 * Rust as a [CableLink]. A thread of its own reads it, so a read can give
 * up after a while: when the desktop app quits, nothing on the cable says
 * so, and a read of the file itself would wait until it is unplugged.
 */
class AccessoryLink(private val file: ParcelFileDescriptor) : CableLink, Closeable {
    private val input = FileInputStream(file.fileDescriptor)
    private val output = FileOutputStream(file.fileDescriptor)
    private val got = LinkedBlockingQueue<ByteArray>()

    /** Unplugged, or closed: no more sessions on it. */
    @Volatile
    var closed = false
        private set

    init {
        thread(name = "kyumus-cable", isDaemon = true) {
            // Android gives at most 16 KB a read, and wants room for it.
            val buf = ByteArray(16 * 1024)
            try {
                while (true) {
                    val n = input.read(buf)
                    if (n < 0) break
                    if (n > 0) got.put(buf.copyOf(n))
                }
            } catch (_: IOException) {
            }
            closed = true
            got.put(END)
        }
    }

    /** What came, or nothing: gone, or nothing for as long as a desktop stays quiet. */
    override fun read(max: UInt): ByteArray {
        val b = got.poll(IDLE_SECONDS, TimeUnit.SECONDS) ?: return ByteArray(0)
        if (b === END) {
            got.put(END)
            return ByteArray(0)
        }
        return b
    }

    override fun write(data: ByteArray): Boolean =
        try {
            output.write(data)
            true
        } catch (_: IOException) {
            closed = true
            false
        }

    override fun close() {
        closed = true
        runCatching { file.close() }
        got.offer(END)
    }

    private companion object {
        val END = ByteArray(0)

        /**
         * The desktop pings every 30 s while the phone waits: after two
         * missed, it has gone (or its Kyumus was restarted).
         */
        const val IDLE_SECONDS = 75L
    }
}

/**
 * Opened by Android when the desktop puts the phone in accessory mode
 * (the first time, after asking whether to open Kyumus). Nothing shows:
 * it hands the cable to [CableService] and closes.
 */
class CableActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        hand(intent)
        finish()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        hand(intent)
        finish()
    }

    private fun hand(intent: Intent?) {
        val acc = intent?.let { IntentCompat.getParcelableExtra(it, UsbManager.EXTRA_ACCESSORY, UsbAccessory::class.java) }
        if (acc != null) CableService.start(this, acc)
    }
}

/**
 * Syncs by cable while the phone is plugged into the paired computer: a
 * sync, then a wait on the cable until the computer has more, as on the
 * home network. A foreground service, so it carries on with Kyumus closed.
 */
class CableService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var job: Job? = null
    private var link: AccessoryLink? = null

    private val unplugged = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            link?.close()
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        ContextCompat.registerReceiver(
            this, unplugged, IntentFilter(UsbManager.ACTION_USB_ACCESSORY_DETACHED),
            ContextCompat.RECEIVER_NOT_EXPORTED,
        )
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val syncer = (application as KyumusApp).syncer
        // Promptly, as Android requires of a service started in the foreground.
        ServiceCompat.startForeground(
            this, NOTIFICATION, notification(syncer.pairedComputer()?.name),
            ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE,
        )
        if (job?.isActive == true) return START_NOT_STICKY
        val acc = intent?.let { IntentCompat.getParcelableExtra(it, UsbManager.EXTRA_ACCESSORY, UsbAccessory::class.java) }
        val why = when {
            acc == null -> ""
            syncer.pairedComputer() == null ->
                "To sync by cable, first pair Kyumus with the computer: Settings → Pair with a Computer"
            !syncer.isPairedComputer(acc.serial) ->
                "This computer isn't the one Kyumus syncs with"
            !syncer.canWrite() ->
                "To receive music, Kyumus needs All files access: see Settings"
            else -> null
        }
        val file = if (why == null) getSystemService(UsbManager::class.java)?.openAccessory(acc) else null
        if (file == null) {
            if (!why.isNullOrEmpty()) say(why)
            stop()
            return START_NOT_STICKY
        }
        val l = AccessoryLink(file).also { link = it }
        job = scope.launch {
            l.use { syncer.cable(it) }
            stop()
        }
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        unregisterReceiver(unplugged)
        link?.close()
        scope.cancel()
        super.onDestroy()
    }

    private fun stop() {
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    private fun say(text: String) = Handler(Looper.getMainLooper()).post {
        Toast.makeText(applicationContext, text, Toast.LENGTH_LONG).show()
    }

    private fun notification(computer: String?): Notification {
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL, "Sync by cable", NotificationManager.IMPORTANCE_LOW).apply {
                description = "While the phone is plugged into the computer Kyumus syncs with"
            },
        )
        val open = android.app.PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java),
            android.app.PendingIntent.FLAG_IMMUTABLE,
        )
        return Notification.Builder(this, CHANNEL)
            .setSmallIcon(android.R.drawable.stat_notify_sync)
            .setContentTitle(computer?.let { "Connected to $it by cable" } ?: "Connected by cable")
            .setContentText("Music sent from the computer arrives at once")
            .setContentIntent(open)
            .setOngoing(true)
            .build()
    }

    companion object {
        private const val CHANNEL = "cable"
        private const val NOTIFICATION = 2

        fun start(context: Context, accessory: UsbAccessory) {
            val i = Intent(context, CableService::class.java).putExtra(UsbManager.EXTRA_ACCESSORY, accessory)
            ContextCompat.startForegroundService(context, i)
        }

        /**
         * With Kyumus open: a cable plugged in earlier, while Kyumus wasn't
         * running or before it was allowed to, is taken up now.
         */
        fun resume(context: Context) {
            val usb = context.getSystemService(UsbManager::class.java) ?: return
            val acc = usb.accessoryList?.firstOrNull {
                it.manufacturer == MANUFACTURER && it.model == MODEL && usb.hasPermission(it)
            } ?: return
            start(context, acc)
        }
    }
}
