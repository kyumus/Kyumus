package io.github.kyumus

import android.app.Application
import android.content.ComponentName
import android.net.Uri
import android.os.Bundle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.ContextCompat
import androidx.lifecycle.AndroidViewModel
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import androidx.media3.session.MediaController
import androidx.media3.session.SessionToken
import io.github.kyumus.playback.PlaybackService
import uniffi.kyumus_ffi.Album
import uniffi.kyumus_ffi.AlbumDetail
import uniffi.kyumus_ffi.Track
import java.io.File

/** The views in the middle of now playing. */
enum class NowPlayingView { Cover, Lyrics, Spectrum }

/** What the screens know about playback, kept in step with the service. */
class PlayerModel(app: Application) : AndroidViewModel(app) {
    private var controller: MediaController? = null

    var current by mutableStateOf<MediaItem?>(null)
        private set
    var playing by mutableStateOf(false)
        private set
    var position by mutableLongStateOf(0L)
        private set
    var duration by mutableLongStateOf(0L)
        private set
    var shuffle by mutableStateOf(false)
        private set
    var repeat by mutableIntStateOf(Player.REPEAT_MODE_OFF)
        private set

    /** Now playing is open. */
    var expanded by mutableStateOf(false)

    /** The last view chosen in now playing, kept for the session. */
    var view by mutableStateOf(NowPlayingView.Cover)

    private val listener = object : Player.Listener {
        override fun onEvents(player: Player, events: Player.Events) = sync()
    }

    init {
        val token = SessionToken(app, ComponentName(app, PlaybackService::class.java))
        val future = MediaController.Builder(app, token).buildAsync()
        future.addListener({
            controller = future.get().also { it.addListener(listener) }
            sync()
        }, ContextCompat.getMainExecutor(app))
    }

    private fun sync() {
        val c = controller ?: return
        current = c.currentMediaItem
        playing = c.isPlaying
        duration = c.duration.coerceAtLeast(0L)
        position = c.currentPosition
        shuffle = c.shuffleModeEnabled
        repeat = c.repeatMode
    }

    /** Called a few times a second while something plays and is on screen. */
    fun tick() {
        position = controller?.currentPosition ?: 0L
    }

    fun playAlbum(d: AlbumDetail, start: Int = 0, shuffled: Boolean = false) {
        val c = controller ?: return
        val copy = d.copies.firstOrNull() ?: return
        c.setMediaItems(copy.tracks.map { it.toItem(d.album) }, if (shuffled) 0 else start, 0L)
        c.shuffleModeEnabled = shuffled
        c.prepare()
        c.play()
    }

    fun playPause() {
        val c = controller ?: return
        if (c.isPlaying) c.pause() else c.play()
    }

    fun next() = controller?.seekToNextMediaItem()
    fun previous() = controller?.seekToPrevious()
    fun seekTo(ms: Long) {
        controller?.seekTo(ms)
        position = ms
    }

    fun toggleShuffle() {
        controller?.let { it.shuffleModeEnabled = !it.shuffleModeEnabled }
    }

    /** Off → all → one → off, as on the desktop. */
    fun cycleRepeat() {
        val c = controller ?: return
        c.repeatMode = when (c.repeatMode) {
            Player.REPEAT_MODE_OFF -> Player.REPEAT_MODE_ALL
            Player.REPEAT_MODE_ALL -> Player.REPEAT_MODE_ONE
            else -> Player.REPEAT_MODE_OFF
        }
    }

    override fun onCleared() {
        controller?.release()
    }
}

/** Keys for what now playing needs beyond MediaMetadata's own fields. */
object Extra {
    const val PATH = "path"
    const val QUALITY = "quality"
    const val ALBUM_ID = "album"
    const val ACCENT = "accent"
    const val COVER = "cover"
}

private fun Track.toItem(album: Album): MediaItem {
    val extras = Bundle().apply {
        putString(Extra.PATH, path)
        putString(Extra.QUALITY, quality)
        putLong(Extra.ALBUM_ID, album.id)
        album.cover?.accent?.let { putInt(Extra.ACCENT, it.toInt()) }
        album.cover?.path?.let { putString(Extra.COVER, it) }
    }
    val metadata = MediaMetadata.Builder()
        .setTitle(title)
        .setArtist(artist)
        .setAlbumTitle(album.title)
        .setAlbumArtist(album.artist)
        .setTrackNumber(number?.toInt())
        .setDiscNumber(disc?.toInt())
        .setArtworkUri(album.cover?.path?.let { Uri.fromFile(File(it)) })
        .setIsPlayable(true)
        .setIsBrowsable(false)
        .setExtras(extras)
        .build()
    return MediaItem.Builder()
        .setMediaId(id.toString())
        .setMediaMetadata(metadata)
        .setRequestMetadata(MediaItem.RequestMetadata.Builder().setMediaUri(Uri.fromFile(File(path))).build())
        .build()
}
