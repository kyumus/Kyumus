package io.github.kyumus.playback

import android.content.Context
import io.github.kyumus.KyumusApp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import uniffi.kyumus_ffi.LyricsQuery
import uniffi.kyumus_ffi.OnlineLyrics
import uniffi.kyumus_ffi.cachedOnlineLyrics
import uniffi.kyumus_ffi.findOnlineLyrics
import uniffi.kyumus_ffi.localLyrics
import java.io.File
import java.util.concurrent.ConcurrentHashMap

/**
 * Search online for one track looks up the rest of its album too, in the
 * background, so the next tracks have their lyrics ready (on the phone,
 * and on a TV being cast to). Tracks with lyrics of their own, or an
 * answer from LRCLIB already cached, are skipped. One at a time; it stops
 * if LRCLIB can't be reached.
 */
object AlbumLyrics {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val running = ConcurrentHashMap.newKeySet<Long>()

    /** Looks up album [albumId]'s tracks, the copy holding [asked] (the track already searched for). */
    fun fetch(context: Context, albumId: Long, asked: String?) {
        if (!running.add(albumId)) return
        val app = context.applicationContext as KyumusApp
        val cache = File(app.cacheDir, "lyrics").path
        scope.launch {
            try {
                val d = app.library.album(albumId) ?: return@launch
                val copy = d.copies.firstOrNull { c -> c.tracks.any { it.path == asked } } ?: d.copies.firstOrNull() ?: return@launch
                for (t in copy.tracks) {
                    if (t.path == asked) continue
                    if (localLyrics(t.path)?.lines?.isNotEmpty() == true) continue
                    // As now playing asks: the track's artist and title, the album's title.
                    val query = LyricsQuery(artist = t.artist, title = t.title, album = d.album.title, durationMs = t.durationMs)
                    if (cachedOnlineLyrics(query, cache) != null) continue
                    when (val found = findOnlineLyrics(query, cache)) {
                        is OnlineLyrics.Found -> if (found.lyrics.lines.isNotEmpty()) LyricsFound.paths.tryEmit(t.path)
                        is OnlineLyrics.Failed -> return@launch
                        else -> Unit
                    }
                }
            } catch (_: Exception) {
                // The library couldn't be read (or Rust failed): no more
                // lookups this time, rather than closing Kyumus.
            } finally {
                running.remove(albumId)
            }
        }
    }
}
