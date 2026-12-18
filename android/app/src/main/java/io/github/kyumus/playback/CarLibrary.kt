@file:OptIn(UnstableApi::class)

package io.github.kyumus.playback

import android.content.Context
import android.os.Bundle
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.util.UnstableApi
import androidx.media3.session.MediaConstants
import androidx.media3.session.MediaSession.MediaItemsWithStartPosition
import io.github.kyumus.toItem
import uniffi.kyumus_ffi.Album
import uniffi.kyumus_ffi.AlbumScope
import uniffi.kyumus_ffi.AlbumSort
import uniffi.kyumus_ffi.MusicLibrary
import uniffi.kyumus_ffi.PlayableTrack
import uniffi.kyumus_ffi.SearchKind

/**
 * The library as Android Auto browses it: Recently played, Albums,
 * Playlists and Favourites (Auto shows them as tabs), plus search.
 *
 * Browse items are known by ID alone, as Auto hands them back:
 * - `album:<id>`, `playlist:<id>`, `artist:<id>` open a list;
 * - `t:<list>:<id>:<n>` is track [n] of that list (`album`, `playlist`,
 *   `fav`), and plays the whole list from there;
 * - `t:track:<id>:0` is a single track (a search result).
 *
 * Every call reads the library, so callers run them off the main thread.
 */
class CarLibrary(private val context: Context, private val library: () -> MusicLibrary) {
    fun root(): MediaItem = folder(ROOT, "Kyumus", MediaMetadata.MEDIA_TYPE_FOLDER_MIXED)

    fun children(id: String, page: Int, size: Int): List<MediaItem> {
        val all = when {
            id == ROOT -> listOf(
                folder(RECENT, "Recent", MediaMetadata.MEDIA_TYPE_FOLDER_ALBUMS, grid = true),
                folder(ALBUMS, "Albums", MediaMetadata.MEDIA_TYPE_FOLDER_ALBUMS, grid = true),
                folder(PLAYLISTS, "Playlists", MediaMetadata.MEDIA_TYPE_FOLDER_PLAYLISTS),
                folder(FAVOURITES, "Favourites", MediaMetadata.MEDIA_TYPE_PLAYLIST),
            )
            id == RECENT -> library().recentlyPlayed(50u).map(::albumItem)
            // A–Z by title; Auto pages through it.
            id == ALBUMS -> return library().albums(AlbumSort.TITLE, size.toUInt(), (page * size).toUInt()).map(::albumItem)
            id == PLAYLISTS -> library().playlists().map {
                folder("playlist:${it.id}", it.name, MediaMetadata.MEDIA_TYPE_PLAYLIST, subtitle = tracks(it.count.toInt()))
            }
            else -> {
                val (kind, n) = split(id) ?: return emptyList()
                when (kind) {
                    "album", "playlist", "fav" -> list(kind, n)?.let { tracksOf(kind, n, it) }.orEmpty()
                    "artist" -> library().albumsIn(AlbumScope.Artist(n), AlbumSort.YEAR).reversed().map(::albumItem)
                    else -> emptyList()
                }
            }
        }
        return all.drop(page * size).take(size)
    }

    /** One browse item by ID, as Auto may ask for it on its own. */
    fun item(id: String): MediaItem? = when (id) {
        ROOT -> root()
        else -> children(ROOT, 0, 10).firstOrNull { it.mediaId == id } ?: run {
            val (kind, n) = split(id) ?: return null
            when (kind) {
                "album" -> library().album(n)?.album?.let(::albumItem)
                "playlist" -> library().playlist(n)?.let { folder(id, it.name, MediaMetadata.MEDIA_TYPE_PLAYLIST) }
                else -> null
            }
        }
    }

    fun search(query: String): List<MediaItem> = library().search(query, 20u).mapNotNull { h ->
        when (h.kind) {
            SearchKind.ALBUM -> folder(
                "album:${h.id}", h.label, MediaMetadata.MEDIA_TYPE_ALBUM, subtitle = h.detail, art = h.cover?.path,
            )
            SearchKind.ARTIST -> folder("artist:${h.id}", h.label, MediaMetadata.MEDIA_TYPE_ARTIST, art = h.cover?.path, grid = true)
            SearchKind.TRACK -> library().playable(listOf(h.id)).firstOrNull()?.let { trackItem("t:track:${h.id}:0", it) }
        }
    }

    /**
     * What to play for browse item [id]: a track plays its whole album or
     * playlist from there; an album or playlist from its start.
     */
    fun resolve(id: String): MediaItemsWithStartPosition? {
        val parts = id.split(":")
        return when {
            parts.size == 4 && parts[0] == "t" -> {
                val n = parts[2].toLongOrNull() ?: return null
                val tracks = if (parts[1] == "track") library().playable(listOf(n)) else list(parts[1], n)
                tracks?.takeIf { it.isNotEmpty() }?.let { queue(it, parts[3].toIntOrNull() ?: 0) }
            }
            else -> split(id)?.let { (kind, n) -> list(kind, n)?.takeIf { it.isNotEmpty() }?.let { queue(it, 0) } }
        }
    }

    /**
     * "Play … on Kyumus": the best album match, else the matching tracks.
     * An empty query (just "play music") plays the album played last.
     */
    fun playFromSearch(query: String): MediaItemsWithStartPosition? {
        if (query.isBlank()) return library().recentlyPlayed(1u).firstOrNull()?.let { resolve("album:${it.id}") }
        val hits = library().search(query, 10u)
        hits.firstOrNull { it.kind == SearchKind.ALBUM }?.let { return resolve("album:${it.id}") }
        val tracks = library().playable(hits.filter { it.kind == SearchKind.TRACK }.map { it.id })
        if (tracks.isNotEmpty()) return queue(tracks, 0)
        hits.firstOrNull { it.kind == SearchKind.ARTIST }?.let { a ->
            val albums = library().albumsIn(AlbumScope.Artist(a.id), AlbumSort.YEAR)
            val all = albums.flatMap { list("album", it.id).orEmpty() }
            if (all.isNotEmpty()) return queue(all, 0)
        }
        return null
    }

    /** The tracks of an album (its best copy), a playlist, or the favourites. */
    private fun list(kind: String, id: Long): List<PlayableTrack>? = when (kind) {
        "album" -> library().album(id)?.let { d ->
            d.copies.firstOrNull()?.tracks?.map { PlayableTrack(it, d.album.id, d.album.title, d.album.artist, d.album.cover) }
        }
        "playlist" -> library().playlist(id)?.tracks
        "fav" -> library().playable(library().favouriteIds())
        else -> null
    }

    private fun tracksOf(kind: String, id: Long, tracks: List<PlayableTrack>) =
        tracks.mapIndexed { i, t -> trackItem("t:$kind:$id:$i", t) }

    private fun queue(tracks: List<PlayableTrack>, start: Int) = MediaItemsWithStartPosition(
        tracks.map { it.track.toItem(it.albumId, it.album, it.albumArtist, it.cover) },
        start.coerceIn(0, tracks.lastIndex),
        0L,
    )

    private fun albumItem(a: Album) = folder(
        "album:${a.id}", a.title, MediaMetadata.MEDIA_TYPE_ALBUM,
        subtitle = listOfNotNull(a.artist, a.year?.toString()).joinToString(" · "), art = a.cover?.path,
    )

    private fun trackItem(id: String, t: PlayableTrack) = MediaItem.Builder()
        .setMediaId(id)
        .setMediaMetadata(
            MediaMetadata.Builder()
                .setTitle(t.track.title)
                .setArtist(t.track.artist)
                .setAlbumTitle(t.album)
                .setDurationMs(t.track.durationMs.toLong())
                .setArtworkUri(CoverProvider.uri(context, t.cover?.path))
                .setIsPlayable(true)
                .setIsBrowsable(false)
                .setMediaType(MediaMetadata.MEDIA_TYPE_MUSIC)
                .build(),
        )
        .build()

    private fun folder(
        id: String,
        title: String,
        type: Int,
        subtitle: String? = null,
        art: String? = null,
        grid: Boolean = false,
    ): MediaItem {
        val extras = Bundle()
        // Albums show as a grid of covers; tracks and playlists as a list.
        extras.putInt(
            MediaConstants.EXTRAS_KEY_CONTENT_STYLE_BROWSABLE,
            if (grid) MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_GRID_ITEM else MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_LIST_ITEM,
        )
        return MediaItem.Builder()
            .setMediaId(id)
            .setMediaMetadata(
                MediaMetadata.Builder()
                    .setTitle(title)
                    .setSubtitle(subtitle)
                    .setArtist(subtitle)
                    .setArtworkUri(CoverProvider.uri(context, art))
                    .setIsPlayable(false)
                    .setIsBrowsable(true)
                    .setMediaType(type)
                    .setExtras(extras)
                    .build(),
            )
            .build()
    }

    private fun tracks(n: Int) = if (n == 1) "1 track" else "$n tracks"

    private fun split(id: String): Pair<String, Long>? = when (id) {
        FAVOURITES -> "fav" to 0L
        else -> id.split(":").takeIf { it.size == 2 }?.let { (k, n) -> n.toLongOrNull()?.let { k to it } }
    }

    companion object {
        const val ROOT = "root"
        const val RECENT = "recent"
        const val ALBUMS = "albums"
        const val PLAYLISTS = "playlists"
        const val FAVOURITES = "favourites"
    }
}
