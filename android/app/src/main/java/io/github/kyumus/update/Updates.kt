package io.github.kyumus.update

import android.annotation.SuppressLint
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInfo
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import io.github.kyumus.BuildConfig
import io.github.kyumus.MainActivity
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest

/** A version of Kyumus for Android, as kyumus.app describes it. */
data class Release(
    val version: String,
    val code: Long,
    val apk: String,
    val sha256: String,
    val size: Long,
    val notes: String,
)

sealed interface UpdateState {
    /** Not checked since Kyumus started. */
    data object Unchecked : UpdateState
    data object Checking : UpdateState
    data class Current(val checkedAt: Long) : UpdateState
    data class Available(val release: Release) : UpdateState
    data class Downloading(val release: Release, val done: Long) : UpdateState
    /** Handed to Android's installer, which asks before installing. */
    data class Installing(val release: Release) : UpdateState
    data class Failed(val release: Release?, val message: String) : UpdateState
}

/**
 * Kyumus installed from kyumus.app or GitHub doesn't update itself through
 * a store, so it asks kyumus.app, at most once a day when opened, for the
 * newest version: only that request, with nothing about the person or
 * their music. A newer one is offered in Settings (and a quiet
 * notification, once per version). Installing downloads the APK from
 * GitHub and checks its SHA-256, version and signing key before handing
 * it to Android's installer, which asks to confirm.
 */
object Updates {
    private const val CHANNEL = "updates"
    private const val NOTICE = 7001
    private const val DAY = 20 * 60 * 60 * 1000L // "daily", a little early

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val _state = MutableStateFlow<UpdateState>(UpdateState.Unchecked)
    val state: StateFlow<UpdateState> = _state.asStateFlow()
    private val _enabled = MutableStateFlow(true)
    val enabled: StateFlow<Boolean> = _enabled.asStateFlow()

    private fun prefs(context: Context) = context.getSharedPreferences("updates", Context.MODE_PRIVATE)

    fun load(context: Context) {
        _enabled.value = prefs(context).getBoolean("check", true)
    }

    fun setEnabled(context: Context, on: Boolean) {
        prefs(context).edit().putBoolean("check", on).apply()
        _enabled.value = on
    }

    /** Kyumus was opened: checks if it's on and a day has passed. */
    fun daily(context: Context) {
        load(context)
        val last = prefs(context).getLong("checked", 0)
        if (_enabled.value && System.currentTimeMillis() - last >= DAY) check(context, quiet = true)
    }

    /** Asks kyumus.app for the newest version. [quiet]: the daily check, which notifies. */
    fun check(context: Context, quiet: Boolean = false) {
        val s = _state.value
        if (s is UpdateState.Checking || s is UpdateState.Downloading || s is UpdateState.Installing) return
        val app = context.applicationContext
        // What a quiet check that fails goes back to: an update already
        // found stays on offer.
        val before = s.takeIf { it is UpdateState.Available || it is UpdateState.Current } ?: UpdateState.Unchecked
        _state.value = UpdateState.Checking
        scope.launch {
            _state.value = runCatching { fetch() }.fold(
                onSuccess = { r ->
                    prefs(app).edit().putLong("checked", System.currentTimeMillis()).apply()
                    if (r.code > BuildConfig.VERSION_CODE) {
                        if (quiet) notify(app, r)
                        UpdateState.Available(r)
                    } else {
                        UpdateState.Current(System.currentTimeMillis())
                    }
                },
                onFailure = {
                    // A failed daily check stays quiet; it tries again next time.
                    if (quiet) before else UpdateState.Failed(null, "Couldn't reach kyumus.app")
                },
            )
        }
    }

    private fun fetch(): Release {
        val c = URL(BuildConfig.UPDATE_FEED).openConnection() as HttpURLConnection
        c.connectTimeout = 10_000
        c.readTimeout = 10_000
        c.setRequestProperty("User-Agent", "Kyumus/${BuildConfig.VERSION_NAME} (Android)")
        try {
            check(c.responseCode == 200) { "HTTP ${c.responseCode}" }
            val j = JSONObject(c.inputStream.bufferedReader().use { it.readText() })
            return Release(
                version = j.getString("version"),
                code = j.getLong("code"),
                apk = j.getString("apk"),
                sha256 = j.getString("sha256").lowercase(),
                size = j.optLong("size", 0),
                notes = j.optString("notes"),
            )
        } finally {
            c.disconnect()
        }
    }

    /** Downloads [r], checks it, and hands it to Android's installer. */
    fun install(context: Context, r: Release) {
        val s = _state.value
        if (s is UpdateState.Downloading || s is UpdateState.Installing) return
        val app = context.applicationContext
        _state.value = UpdateState.Downloading(r, 0)
        scope.launch {
            val failure = runCatching {
                val apk = download(app, r)
                verify(app, apk, r)
                _state.value = UpdateState.Installing(r)
                commit(app, apk, r)
            }.exceptionOrNull()
            if (failure != null) _state.value = UpdateState.Failed(r, failure.message ?: "The update failed")
        }
    }

    private fun download(context: Context, r: Release): File {
        val https = r.apk.startsWith("https://")
        check(https || BuildConfig.DEBUG) { "The update's address isn't secure" }
        val dir = File(context.cacheDir, "updates").apply { mkdirs() }
        val file = File(dir, "Kyumus-${r.version}.apk")
        // Already here from a try Android interrupted (to ask about installing apps).
        if (file.length() == r.size && sha256(file) == r.sha256) return file
        dir.listFiles()?.forEach { it.delete() }
        val digest = MessageDigest.getInstance("SHA-256")
        val c = URL(r.apk).openConnection() as HttpURLConnection
        c.connectTimeout = 15_000
        c.readTimeout = 30_000
        try {
            check(c.responseCode == 200) { "The download failed (HTTP ${c.responseCode})" }
            var done = 0L
            var shown = 0L
            c.inputStream.use { input ->
                file.outputStream().use { out ->
                    val buf = ByteArray(64 * 1024)
                    while (true) {
                        val n = input.read(buf)
                        if (n < 0) break
                        out.write(buf, 0, n)
                        digest.update(buf, 0, n)
                        done += n
                        if (done - shown >= 256 * 1024) {
                            shown = done
                            _state.value = UpdateState.Downloading(r, done)
                        }
                    }
                }
            }
        } finally {
            c.disconnect()
        }
        val sum = digest.digest().joinToString("") { "%02x".format(it) }
        if (sum != r.sha256) {
            file.delete()
            error("The download was damaged (its checksum doesn't match)")
        }
        return file
    }

    private fun sha256(file: File): String {
        val digest = MessageDigest.getInstance("SHA-256")
        file.inputStream().use { input ->
            val buf = ByteArray(64 * 1024)
            while (true) {
                val n = input.read(buf)
                if (n < 0) break
                digest.update(buf, 0, n)
            }
        }
        return digest.digest().joinToString("") { "%02x".format(it) }
    }

    /** The same app, newer, signed with the same key as this one. */
    @Suppress("DEPRECATION")
    private fun verify(context: Context, apk: File, r: Release) {
        val pm = context.packageManager
        val flags = PackageManager.GET_SIGNING_CERTIFICATES
        val theirs = pm.getPackageArchiveInfo(apk.path, flags) ?: error("The download isn't an app")
        val ours = pm.getPackageInfo(context.packageName, flags)
        check(theirs.packageName == context.packageName) { "The download is a different app" }
        check(theirs.longVersionCode == r.code && r.code > ours.longVersionCode) { "The download isn't the newer version" }
        check(signers(theirs).isNotEmpty() && signers(theirs) == signers(ours)) {
            "The download isn't signed by Kyumus's key"
        }
    }

    private fun signers(p: PackageInfo): Set<String> = p.signingInfo?.apkContentsSigners.orEmpty()
        .map { MessageDigest.getInstance("SHA-256").digest(it.toByteArray()).joinToString("") { b -> "%02x".format(b) } }
        .toSet()

    private fun commit(context: Context, apk: File, r: Release) {
        val installer = context.packageManager.packageInstaller
        val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL).apply {
            setAppPackageName(context.packageName)
            setSize(apk.length())
        }
        val id = installer.createSession(params)
        installer.openSession(id).use { session ->
            session.openWrite("Kyumus-${r.version}.apk", 0, apk.length()).use { out ->
                apk.inputStream().use { it.copyTo(out) }
                session.fsync(out)
            }
            val result = Intent(context, InstallResult::class.java).setPackage(context.packageName)
            val pending = PendingIntent.getBroadcast(
                context, id, result,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_MUTABLE,
            )
            session.commit(pending.intentSender)
        }
    }

    internal fun finished(r: Release?, message: String?) {
        // Cancelled at Android's prompt: offer it again.
        _state.value = when {
            r == null -> UpdateState.Unchecked
            message == null -> UpdateState.Available(r)
            else -> UpdateState.Failed(r, message)
        }
    }

    internal fun installing(): Release? = (_state.value as? UpdateState.Installing)?.release

    @SuppressLint("MissingPermission")
    private fun notify(context: Context, r: Release) {
        val p = prefs(context)
        if (p.getLong("notified", 0) == r.code) return
        p.edit().putLong("notified", r.code).apply()
        context.getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(CHANNEL, "Updates", NotificationManager.IMPORTANCE_LOW).apply {
                description = "A new version of Kyumus is available"
            },
        )
        val open = Intent(context, MainActivity::class.java)
            .putExtra(MainActivity.OPEN, MainActivity.OPEN_SETTINGS)
            .addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP)
        val n = NotificationCompat.Builder(context, CHANNEL)
            .setSmallIcon(android.R.drawable.stat_sys_download_done)
            .setContentTitle("Kyumus ${r.version} is available")
            .setContentText("Open Settings to see what's new and install it.")
            .setContentIntent(PendingIntent.getActivity(context, NOTICE, open, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT))
            .setAutoCancel(true)
            .build()
        runCatching { NotificationManagerCompat.from(context).notify(NOTICE, n) }
    }

    /** After an update installs: the notice has done its job. */
    fun clearNotice(context: Context) {
        NotificationManagerCompat.from(context).cancel(NOTICE)
        File(context.cacheDir, "updates").deleteRecursively()
    }
}

/** Android's installer reporting back: asks the person, or says how it ended. */
class InstallResult : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val release = Updates.installing()
        when (intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
            PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                val confirm = if (Build.VERSION.SDK_INT >= 33) {
                    intent.getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java)
                } else {
                    @Suppress("DEPRECATION") intent.getParcelableExtra(Intent.EXTRA_INTENT)
                }
                confirm?.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)?.let(context::startActivity)
            }
            PackageInstaller.STATUS_SUCCESS -> Updates.finished(null, null)
            PackageInstaller.STATUS_FAILURE_ABORTED -> Updates.finished(release, null)
            else -> Updates.finished(
                release,
                intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE)?.let { "Android didn't install it: $it" }
                    ?: "Android didn't install it",
            )
        }
    }
}

/** Kyumus has just been updated: tidy up after the download. */
class Updated : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action == Intent.ACTION_MY_PACKAGE_REPLACED) Updates.clearNotice(context)
    }
}
