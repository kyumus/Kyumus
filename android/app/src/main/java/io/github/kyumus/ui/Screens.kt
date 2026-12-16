package io.github.kyumus.ui

import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.provider.Settings
import android.util.LruCache
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.VerticalDivider
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.kyumus.LibraryModel
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import uniffi.kyumus_ffi.Album
import uniffi.kyumus_ffi.AlbumDetail
import uniffi.kyumus_ffi.Track

/** Covers match the desktop's 8 px radius. */
private val CoverShape = RoundedCornerShape(8.dp)

@Composable
fun KyumusRoot(model: LibraryModel) {
    Surface(Modifier.fillMaxSize()) {
        if (!model.hasAccess) {
            AccessScreen()
            return@Surface
        }
        BoxWithConstraints(Modifier.safeDrawingPadding()) {
            val wide = maxWidth >= 840.dp
            val open = model.openAlbum
            if (wide) {
                Row {
                    Albums(model, Modifier.weight(1f))
                    if (open != null) {
                        VerticalDivider()
                        AlbumPage(open, Modifier.width(420.dp))
                    }
                }
            } else if (open != null) {
                BackHandler { model.close() }
                AlbumPage(open, Modifier.fillMaxSize())
            } else {
                Albums(model, Modifier.fillMaxSize())
            }
        }
    }
}

@Composable
private fun AccessScreen() {
    val context = LocalContext.current
    Column(
        Modifier.fillMaxSize().safeDrawingPadding().padding(32.dp),
        verticalArrangement = Arrangement.Center,
    ) {
        Text("Kyumus plays the music on this phone", style = MaterialTheme.typography.headlineSmall)
        Spacer(Modifier.height(12.dp))
        Text(
            "To read your Music folder, with its covers and lyrics files, Kyumus needs " +
                "All files access. It reads only your music and never sends it anywhere.",
            style = MaterialTheme.typography.bodyLarge,
        )
        Spacer(Modifier.height(24.dp))
        Button(onClick = {
            context.startActivity(
                Intent(
                    Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION,
                    Uri.parse("package:${context.packageName}"),
                ),
            )
        }) { Text("Allow access") }
    }
}

@Composable
private fun Albums(model: LibraryModel, modifier: Modifier) {
    Column(modifier) {
        Row(Modifier.padding(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 8.dp)) {
            Text("Albums", style = MaterialTheme.typography.headlineMedium, modifier = Modifier.weight(1f))
        }
        if (model.scanning) LinearProgressIndicator(Modifier.fillMaxWidth())
        model.error?.let { Text("Scan failed: $it", Modifier.padding(16.dp), color = MaterialTheme.colorScheme.error) }
        if (model.albums.isEmpty() && !model.scanning) {
            Text(
                "No albums yet. Copy some music into the Music folder.",
                Modifier.padding(16.dp),
                style = MaterialTheme.typography.bodyLarge,
            )
        }
        LazyVerticalGrid(
            GridCells.Adaptive(152.dp),
            contentPadding = androidx.compose.foundation.layout.PaddingValues(12.dp),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            items(model.albums, key = { it.id }) { a -> AlbumTile(a) { model.open(a.id) } }
        }
    }
}

@Composable
private fun AlbumTile(a: Album, onClick: () -> Unit) {
    Column(Modifier.clip(CoverShape).clickable(onClick = onClick)) {
        Cover(a, Modifier.fillMaxWidth())
        Text(
            a.title,
            Modifier.padding(top = 6.dp),
            style = MaterialTheme.typography.titleSmall,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Text(
            a.artist,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
private fun AlbumPage(d: AlbumDetail, modifier: Modifier) {
    val best = d.copies.firstOrNull()
    LazyColumn(modifier, contentPadding = androidx.compose.foundation.layout.PaddingValues(16.dp)) {
        item {
            Cover(d.album, Modifier.fillMaxWidth())
            Spacer(Modifier.height(16.dp))
            Text(d.album.title, style = MaterialTheme.typography.headlineSmall)
            Text(d.album.artist, style = MaterialTheme.typography.titleMedium)
            val details = listOfNotNull(d.album.year?.toString(), best?.quality, d.genres.firstOrNull())
            Text(
                details.joinToString(" · "),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (d.copies.size > 1) {
                Text(
                    "${d.copies.size} copies; showing the best",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            Spacer(Modifier.height(12.dp))
        }
        items(best?.tracks ?: emptyList(), key = { it.id }) { t -> TrackRow(t) }
    }
}

@Composable
private fun TrackRow(t: Track) {
    Row(Modifier.fillMaxWidth().padding(vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(
            t.number?.toString() ?: "",
            Modifier.width(32.dp),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Text(t.title, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
        Text(
            duration(t.durationMs),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

private fun duration(ms: ULong): String {
    val s = (ms / 1000u).toLong()
    return "%d:%02d".format(s / 60, s % 60)
}

private val covers = LruCache<String, Bitmap>(64)

@Composable
private fun Cover(a: Album, modifier: Modifier) {
    val path = a.cover?.path
    val bitmap by produceState(covers.get(path ?: ""), path) {
        if (path != null && value == null) {
            value = withContext(Dispatchers.IO) { BitmapFactory.decodeFile(path) }?.also { covers.put(path, it) }
        }
    }
    val placeholder = a.cover?.accent?.let { Color(0xff000000 or it.toLong()) } ?: MaterialTheme.colorScheme.surfaceVariant
    Box(modifier.aspectRatio(1f).clip(CoverShape).background(placeholder)) {
        bitmap?.let { Image(it.asImageBitmap(), null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop) }
    }
}
