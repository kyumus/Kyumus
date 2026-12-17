package io.github.kyumus.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.QueueMusic
import androidx.compose.material.icons.rounded.AutoAwesome
import androidx.compose.material.icons.rounded.Favorite
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.Shuffle
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.unit.dp
import io.github.kyumus.LibraryModel
import io.github.kyumus.PlayerModel
import uniffi.kyumus_ffi.PlaylistDetail

@Composable
internal fun PlaylistsHome(model: LibraryModel, modifier: Modifier) {
    Column(modifier.statusBarsPadding()) {
        TopTitle("Playlists")
        val lists = model.playlists ?: return@Column
        LazyColumn(Modifier.fillMaxSize(), state = LocalScrolls.current.list("playlists")) {
            // Favourites always leads, as a playlist of its own.
            item(key = "favourites") {
                val n = model.favourites.size
                ListRow(
                    {
                        Box(
                            Modifier.size(48.dp).clip(CoverShape).background(MaterialTheme.colorScheme.primaryContainer),
                            contentAlignment = Alignment.Center,
                        ) { Icon(Icons.Rounded.Favorite, null, tint = MaterialTheme.colorScheme.onPrimaryContainer) }
                    },
                    "Favourites",
                    if (n == 1) "1 track" else "$n tracks",
                ) { model.openFavourites() }
            }
            if (lists.isEmpty()) {
                item {
                    Empty("No playlists yet. Add a track to a new one from its menu, or bring the desktop's over with sync.")
                }
            }
            items(lists, key = { it.id }) { p ->
                val count = if (p.count == 1u) "1 track" else "${p.count} tracks"
                ListRow(
                    {
                        Box(
                            Modifier.size(48.dp).clip(CoverShape).background(MaterialTheme.colorScheme.secondaryContainer),
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(
                                if (p.smart) Icons.Rounded.AutoAwesome else Icons.AutoMirrored.Rounded.QueueMusic,
                                null,
                                tint = MaterialTheme.colorScheme.onSecondaryContainer,
                            )
                        }
                    },
                    p.name,
                    if (p.smart) "Smart · $count" else count,
                ) { model.openPlaylist(p.id) }
            }
        }
    }
}

@Composable
internal fun PlaylistPage(d: PlaylistDetail, model: LibraryModel, player: PlayerModel, modifier: Modifier) {
    val minutes = (d.tracks.sumOf { it.track.durationMs.toLong() } / 60_000).toInt()
    val detail = buildList {
        add(if (d.tracks.size == 1) "1 track" else "${d.tracks.size} tracks")
        add(if (minutes >= 60) "%d h %02d min".format(minutes / 60, minutes % 60) else "$minutes min")
        // Files that have moved or gone: the desktop keeps them, so say so.
        if (d.missing > 0u) add("${d.missing} missing")
    }.joinToString(" · ")
    val playing = player.current?.mediaId
    Column(modifier.statusBarsPadding()) {
        PageBar(d.name, detail) { model.back() }
        LazyColumn(Modifier.fillMaxSize(), state = LocalScrolls.current.list("playlist-${d.id}"), contentPadding = PaddingValues(bottom = 8.dp)) {
            if (d.tracks.isNotEmpty()) {
                item {
                    Row(Modifier.padding(horizontal = 16.dp, vertical = 12.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        Button(onClick = { player.playTracks(d.tracks) }) {
                            Icon(Icons.Rounded.PlayArrow, null, Modifier.size(ButtonDefaults.IconSize))
                            Spacer(Modifier.width(ButtonDefaults.IconSpacing))
                            Text("Play")
                        }
                        FilledTonalButton(onClick = { player.playTracks(d.tracks, shuffled = true) }) {
                            Icon(Icons.Rounded.Shuffle, null, Modifier.size(ButtonDefaults.IconSize))
                            Spacer(Modifier.width(ButtonDefaults.IconSpacing))
                            Text("Shuffle")
                        }
                    }
                }
            } else {
                item { Empty("Nothing in this playlist is in the library.") }
            }
            itemsIndexed(d.tracks) { i, t ->
                ListRow(
                    { Thumb(t.cover, 44.dp) },
                    t.track.title,
                    joinDetail(t.track.artist, t.album),
                    highlighted = t.track.id.toString() == playing,
                    end = formatDuration(t.track.durationMs),
                ) { player.playTracks(d.tracks, i) }
            }
        }
    }
}
