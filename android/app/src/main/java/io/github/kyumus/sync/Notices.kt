package io.github.kyumus.sync

import android.annotation.SuppressLint
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.os.SystemClock
import android.text.format.Formatter
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import io.github.kyumus.MainActivity
import uniffi.kyumus_ffi.SyncProgress

/**
 * The notification for music arriving from the computer: a progress bar
 * while files come, then what arrived, or that it stopped. One at a time,
 * each replacing the last. Quiet (no sound or pop-up), as the computer
 * starts these, not the phone.
 */
internal class TransferNotices(private val context: Context) {
    private val nm = NotificationManagerCompat.from(context)

    /** What's coming, while it comes. */
    private var coming: SyncProgress? = null
    private var shownAt = 0L
    private var shownPercent = -1

    init {
        context.getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(CHANNEL, "Music from the computer", NotificationManager.IMPORTANCE_LOW).apply {
                description = "Progress while music sent from the computer arrives"
            },
        )
    }

    fun update(status: SyncStatus, computer: String?) {
        val from = computer ?: "the computer"
        if (status is SyncStatus.Syncing) {
            val p = status.progress?.takeIf { it.filesTotal > 0u } ?: return
            val last = coming
            coming = p
            val percent = percent(p)
            // Android drops updates that come too often: a new file, or
            // a new percent at most twice a second.
            val now = SystemClock.elapsedRealtime()
            val newFile = last == null || last.filesDone != p.filesDone
            if (!newFile && (percent == shownPercent || now - shownAt < 500)) return
            shownAt = now
            shownPercent = percent
            val n = minOf(p.filesDone + 1u, p.filesTotal)
            post(
                builder("Receiving music · $n of ${p.filesTotal}")
                    .setContentText("From $from · ${size(p.bytesDone)} of ${size(p.bytesTotal)}")
                    .setProgress(100, percent, false)
                    .setOngoing(true)
                    .setOnlyAlertOnce(true),
            )
            return
        }
        val p = coming ?: return
        coming = null
        shownPercent = -1
        val whole = p.filesDone >= p.filesTotal
        val (title, text) = when {
            status is SyncStatus.Failed ->
                "Receiving music stopped" to
                    "${p.filesDone} of ${p.filesTotal} from $from arrived. ${status.message}. The rest comes next time."
            !whole ->
                "Receiving music stopped" to
                    "${p.filesDone} of ${p.filesTotal} from $from arrived. The rest comes next time."
            else ->
                "Music has arrived" to
                    "From $from · ${p.filesTotal} ${if (p.filesTotal == 1uL) "file" else "files"} · ${size(p.bytesTotal)}"
        }
        post(builder(title, done = true).setContentText(text).setAutoCancel(true))
    }

    private fun percent(p: SyncProgress): Int = when {
        p.bytesTotal > 0u -> (p.bytesDone.toDouble() * 100 / p.bytesTotal.toDouble()).toInt()
        else -> (p.filesDone.toDouble() * 100 / p.filesTotal.toDouble()).toInt()
    }.coerceIn(0, 100)

    private fun size(bytes: ULong) = Formatter.formatShortFileSize(context, bytes.toLong())

    private fun builder(title: String, done: Boolean = false) = NotificationCompat.Builder(context, CHANNEL)
        .setSmallIcon(if (done) android.R.drawable.stat_sys_download_done else android.R.drawable.stat_sys_download)
        .setContentTitle(title)
        .setCategory(NotificationCompat.CATEGORY_PROGRESS)
        .setContentIntent(
            PendingIntent.getActivity(
                context, 0,
                Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
                PendingIntent.FLAG_IMMUTABLE,
            ),
        )

    // Checked: without the permission, nothing shows.
    @SuppressLint("MissingPermission")
    private fun post(b: NotificationCompat.Builder) {
        if (nm.areNotificationsEnabled()) nm.notify(NOTIFICATION, b.build())
    }

    private companion object {
        const val CHANNEL = "transfers"
        const val NOTIFICATION = 3
    }
}
