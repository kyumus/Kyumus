package io.github.kyumus

import android.app.Application
import uniffi.kyumus_ffi.MusicLibrary
import java.io.File

class KyumusApp : Application() {
    override fun onCreate() {
        super.onCreate()
        io.github.kyumus.playback.PlaybackSettings.load(this)
    }

    /** Syncing with the computer. */
    val syncer: io.github.kyumus.sync.Syncer by lazy { io.github.kyumus.sync.Syncer(this) { library } }

    /** The shared Rust library: the same index and grouping as the desktop. */
    val library: MusicLibrary by lazy {
        // Covers live with the data, not in the cache folder: Android may
        // clear that, and covers are only made during a scan.
        MusicLibrary.open(File(filesDir, "library").path, File(noBackupFilesDir, "covers").path)
    }
}
