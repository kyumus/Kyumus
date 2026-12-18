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
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import androidx.media3.session.MediaController
import androidx.media3.session.SessionToken
import io.github.kyumus.playback.PlaybackService
import uniffi.kyumus_ffi.Album
import uniffi.kyumus_ffi.AlbumDetail
import uniffi.kyumus_ffi.Cover
import uniffi.kyumus_ffi.PlayableTrack
import uniffi.kyumus_ffi.Track
import java.io.File

/** The views in the middle of now playing. */
enum class NowPlayingView { Cover, Lyrics, Spectrum }

/** One item in the queue. [index] is its place in the player's list. */
data class QueueEntry(val key: String, val index: Int, val item: MediaItem)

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

    /** The queue in the order it will play (the shuffled order when shuffling). */
    var queue by mutableStateOf(emptyList<QueueEntry>())
        private set

    /** The playing item's place in [queue]. */
    var queuePosition by mutableIntStateOf(-1)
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
        val t = c.currentTimeline
        val order = mutableListOf<Int>()
        if (!t.isEmpty) {
            var i = t.getFirstWindowIndex(shuffle)
            while (i != C.INDEX_UNSET && order.size < t.windowCount) {
                order += i
                i = t.getNextWindowIndex(i, Player.REPEAT_MODE_OFF, shuffle)
            }
        }
        queue = order.map { i ->
            val item = c.getMediaItemAt(i)
            QueueEntry(item.mediaMetadata.extras?.getString(Extra.ENTRY) ?: "$i", i, item)
        }
        queuePosition = order.indexOf(c.currentMediaItemIndex)
    }

    /** Called a few times a second while something plays and is on screen. */
    fun tick() {
        position = controller?.currentPosition ?: 0L
    }

    /** Plays copy [copy] of the album (0, the best, by default) from track [start]. */
    fun playAlbum(d: AlbumDetail, copy: Int = 0, start: Int = 0, shuffled: Boolean = false) {
        val c = controller ?: return
        val chosen = d.copies.getOrNull(copy) ?: return
        c.setMediaItems(chosen.tracks.map { it.toItem(d.album) }, if (shuffled) 0 else start, 0L)
        c.shuffleModeEnabled = shuffled
        c.prepare()
        c.play()
    }

    /**
     * Plays [tracks] (a playlist, the Tracks list, search results) from
     * [start], each with its own album's name and cover.
     */
    fun playTracks(tracks: List<PlayableTrack>, start: Int = 0, shuffled: Boolean = false) {
        val c = controller ?: return
        if (tracks.isEmpty()) return
        c.setMediaItems(
            tracks.map { it.track.toItem(it.albumId, it.album, it.albumArtist, it.cover) },
            if (shuffled) 0 else start,
            0L,
        )
        c.shuffleModeEnabled = shuffled
        c.prepare()
        c.play()
    }

    /** Puts [t] straight after the playing track; with nothing playing, plays it. */
    fun playNext(t: Track, album: Album) = insert(t, album, next = true)

    /** Puts [t] at the end of the queue; with nothing playing, plays it. */
    fun addToQueue(t: Track, album: Album) = insert(t, album, next = false)

    private fun insert(t: Track, album: Album, next: Boolean) {
        val c = controller ?: return
        val item = t.toItem(album)
        if (c.mediaItemCount == 0) {
            c.setMediaItem(item)
            c.prepare()
            c.play()
            return
        }
        // Next in list order; while shuffling, Media3 places it at random,
        // as the queue sheet says.
        c.addMediaItem(if (next) c.currentMediaItemIndex + 1 else c.mediaItemCount, item)
    }

    /** Plays the queue's item at player index [index] from the start. */
    fun playAt(index: Int) {
        val c = controller ?: return
        c.seekTo(index, 0L)
        c.play()
    }

    /** Moves the item at player index [from] to [to]. */
    fun move(from: Int, to: Int) {
        if (from != to) controller?.moveMediaItem(from, to)
    }

    fun remove(index: Int) {
        controller?.removeMediaItem(index)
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

    /** Tells apart two queue entries for the same track. */
    const val ENTRY = "entry"
}

internal fun Track.toItem(album: Album): MediaItem = toItem(album.id, album.title, album.artist, album.cover)

internal fun Track.toItem(albumId: Long, albumTitle: String, albumArtist: String, cover: Cover?): MediaItem {
    val extras = Bundle().apply {
        putString(Extra.PATH, path)
        putString(Extra.QUALITY, quality)
        putLong(Extra.ALBUM_ID, albumId)
        cover?.accent?.let { putInt(Extra.ACCENT, it.toInt()) }
        cover?.path?.let { putString(Extra.COVER, it) }
        putString(Extra.ENTRY, java.util.UUID.randomUUID().toString())
    }
    val metadata = MediaMetadata.Builder()
        .setTitle(title)
        .setArtist(artist)
        .setAlbumTitle(albumTitle)
        .setAlbumArtist(albumArtist)
        .setTrackNumber(number?.toInt())
        .setDiscNumber(disc?.toInt())
        .setDurationMs(durationMs.toLong())
        .setArtworkUri(cover?.path?.let { Uri.fromFile(File(it)) })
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
