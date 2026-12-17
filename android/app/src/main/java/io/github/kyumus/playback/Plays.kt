package io.github.kyumus.playback

import androidx.media3.common.Player
import uniffi.kyumus_ffi.MusicLibrary
import uniffi.kyumus_ffi.countsAsPlayed
import java.util.concurrent.Executors

/**
 * Records plays, by the desktop's rule: once half a track has played (or
 * four minutes of a long one), once each time it starts. A track picked up
 * part-way past that point, as after a restore, doesn't count again.
 * Plays are kept as events, ready for sync to take back to the desktop.
 */
class PlayCounter(private val library: () -> MusicLibrary, private val recorded: () -> Unit = {}) {
    private val writer = Executors.newSingleThreadExecutor()

    /** The item that may still count. */
    private var armed: String? = null

    /** Call on a new item, and about once a second while playing. */
    fun check(player: Player) {
        val item = player.currentMediaItem ?: return
        val pos = player.currentPosition
        if (pos < 2_000) {
            armed = item.mediaId
            return
        }
        val duration = player.duration.takeIf { it > 0 } ?: return
        if (armed == item.mediaId && countsAsPlayed(pos.toULong(), duration.toULong())) {
            armed = null
            val path = item.localConfiguration?.uri?.path ?: return
            writer.execute {
                runCatching { library().recordPlay(path) }
                recorded()
            }
        }
    }

    fun close() = writer.shutdown()
}
