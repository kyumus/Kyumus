@file:OptIn(ExperimentalSharedTransitionApi::class)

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
import io.github.kyumus.PlayerModel
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.Shuffle
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.text.font.FontWeight
import kotlinx.coroutines.delay
import androidx.compose.material.icons.rounded.ArrowDropDown
import androidx.compose.material3.AssistChip
import androidx.compose.material3.AssistChipDefaults
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.activity.compose.PredictiveBackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.ExperimentalSharedTransitionApi
import androidx.compose.animation.SharedTransitionLayout
import androidx.compose.animation.core.SeekableTransitionState
import androidx.compose.animation.core.rememberTransition
import androidx.compose.animation.core.tween
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import uniffi.kyumus_ffi.Album
import uniffi.kyumus_ffi.AlbumDetail
import uniffi.kyumus_ffi.Track

/** Covers match the desktop's 8 px radius, at every size. */
internal val CoverShape = RoundedCornerShape(8.dp)

@Composable
fun KyumusRoot(model: LibraryModel, player: PlayerModel) {
    Surface(Modifier.fillMaxSize()) {
        if (!model.hasAccess) {
            AccessScreen()
            return@Surface
        }
        // Keep the position moving while something plays.
        LaunchedEffect(player.playing) {
            while (player.playing) {
                player.tick()
                delay(250)
            }
        }
        // Where the grid was, kept while an album is open.
        val grid = rememberLazyGridState()
        SharedTransitionLayout {
          CompositionLocalProvider(LocalSharedScope provides this) {
          BoxWithConstraints(Modifier.fillMaxSize()) {
            val wide = maxWidth >= 840.dp
            // Now playing as a panel needs a tablet's height; a phone
            // turned sideways gets the full screen.
            val panel = wide && maxHeight >= 600.dp
            val open = model.openAlbum
            Column(Modifier.fillMaxSize()) {
                Box(
                    Modifier.weight(1f).windowInsetsPadding(
                        // The top inset is left to each page, so album
                        // colours can reach under the status bar.
                        WindowInsets.safeDrawing.only(
                            if (player.current == null) {
                                WindowInsetsSides.Horizontal + WindowInsetsSides.Bottom
                            } else {
                                WindowInsetsSides.Horizontal
                            },
                        ),
                    ),
                ) {
                    if (wide) {
                        Row {
                            Albums(model, grid, Modifier.weight(1f))
                            if (open != null) {
                                VerticalDivider()
                                AlbumPage(open, player, Modifier.width(420.dp))
                            }
                        }
                    } else {
                        PhoneLibrary(model, player, grid)
                    }
                }
                // The mini player's cover grows into now playing's, except
                // beside the tablet's panel, where both stay on screen.
                MiniPlayer(player, coverShared = !panel)
            }
            BackHandler(player.expanded) { player.expanded = false }
            // Phone: now playing fills the screen. Wide: a panel over the right.
            AnimatedVisibility(
                player.expanded,
                if (panel) Modifier.align(Alignment.CenterEnd).fillMaxHeight().width(maxOf(maxWidth / 2, 480.dp)) else Modifier.fillMaxSize(),
                enter = if (panel) slideInHorizontally { it } + fadeIn() else slideInVertically { it / 8 } + fadeIn(),
                exit = if (panel) slideOutHorizontally { it } + fadeOut() else slideOutVertically { it / 8 } + fadeOut(),
            ) {
              CompositionLocalProvider(LocalVisibilityScope provides this) {
                NowPlaying(
                    player,
                    if (panel) Modifier.fillMaxSize().shadow(16.dp, RoundedCornerShape(topStart = 28.dp, bottomStart = 28.dp))
                        .clip(RoundedCornerShape(topStart = 28.dp, bottomStart = 28.dp)) else Modifier.fillMaxSize(),
                    coverShared = !panel,
                )
              }
            }
          }
          }
        }
    }
}

/**
 * The phone's library: the grid, or one album over it. Opening an album
 * grows its cover from the grid into the page while the rest fades
 * through; the predictive Back gesture plays it backwards under your
 * finger, and lets go only if you do.
 */
@Composable
private fun PhoneLibrary(model: LibraryModel, player: PlayerModel, grid: LazyGridState) {
    val state = remember { SeekableTransitionState<AlbumDetail?>(null) }
    val open = model.openAlbum
    LaunchedEffect(open) {
        if (state.currentState != open || state.targetState != open) state.animateTo(open)
    }
    PredictiveBackHandler(enabled = open != null) { progress ->
        try {
            progress.collect { e -> state.seekTo(e.progress, targetState = null) }
            state.animateTo(null)
            model.close()
        } catch (e: CancellationException) {
            state.animateTo(open)
        }
    }
    rememberTransition(state).AnimatedContent(
        transitionSpec = {
            // Material's fade-through; the cover moves on its own.
            fadeIn(tween(210, delayMillis = 90)) togetherWith fadeOut(tween(90))
        },
        contentKey = { it?.album?.id },
    ) { detail ->
        CompositionLocalProvider(LocalVisibilityScope provides this) {
            if (detail == null) {
                Albums(model, grid, Modifier.fillMaxSize())
            } else {
                AlbumPage(detail, player, Modifier.fillMaxSize())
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
private fun Albums(model: LibraryModel, grid: LazyGridState, modifier: Modifier) {
    Column(modifier.statusBarsPadding()) {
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
            state = grid,
            contentPadding = PaddingValues(12.dp),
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
        CoverArt(a.cover?.path, a.cover?.accent?.toInt(), Modifier.fillMaxWidth().sharedCover("cover-${a.id}"))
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
private fun AlbumPage(d: AlbumDetail, player: PlayerModel, modifier: Modifier) {
    val playingId = player.current?.mediaId
    // The copy shown: the one playing, if it is this album; else the best.
    var shown by remember(d.album.id) {
        mutableIntStateOf(d.copies.indexOfFirst { c -> c.tracks.any { it.id.toString() == playingId } }.coerceAtLeast(0))
    }
    var choosing by remember { mutableStateOf(false) }
    val copy = d.copies.getOrNull(shown)
    CoverTheme(d.album.cover?.accent?.toInt()) {
        if (choosing) CopiesSheet(d.copies, shown, onChoose = { shown = it; choosing = false }) { choosing = false }
        BoxWithConstraints(modifier) {
            // With little height, a full-width cover would push the title
            // and Play off the screen.
            val coverMax = if (maxHeight < 600.dp) maxHeight * 0.45f else maxWidth
            CoverBackdrop(d.album.cover?.path)
            val top = WindowInsets.statusBars.asPaddingValues().calculateTopPadding()
            LazyColumn(
                Modifier.fillMaxSize(),
                contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = top + 16.dp, bottom = 16.dp),
            ) {
                item {
                    CoverArt(d.album.cover?.path, d.album.cover?.accent?.toInt(), Modifier.widthIn(max = coverMax).fillMaxWidth().sharedCover("cover-${d.album.id}"))
                    Spacer(Modifier.height(16.dp))
                    Text(d.album.title, style = MaterialTheme.typography.headlineMedium)
                    Text(d.album.artist, style = MaterialTheme.typography.titleMedium)
                    // With several copies, the quality is on the copies chip.
                    val details = listOfNotNull(
                        d.album.year?.toString(),
                        copy?.quality?.takeIf { d.copies.size == 1 },
                        d.genres.firstOrNull(),
                    )
                    Text(
                        details.joinToString(" · "),
                        style = MaterialTheme.typography.bodyMedium.merge(Tabular),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    if (d.copies.size > 1 && copy != null) {
                        AssistChip(
                            onClick = { choosing = true },
                            label = { Text("${copy.quality} · ${d.copies.size} copies", style = MaterialTheme.typography.labelLarge.merge(Tabular)) },
                            trailingIcon = { Icon(Icons.Rounded.ArrowDropDown, null, Modifier.size(AssistChipDefaults.IconSize)) },
                            modifier = Modifier.padding(top = 8.dp).semantics { contentDescription = "Copy: ${copy.quality}, ${d.copies.size} copies. Choose a copy" },
                        )
                    }
                    Row(Modifier.padding(vertical = 16.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        Button(onClick = { player.playAlbum(d, copy = shown) }) {
                            Icon(Icons.Rounded.PlayArrow, null, Modifier.size(ButtonDefaults.IconSize))
                            Spacer(Modifier.width(ButtonDefaults.IconSpacing))
                            Text("Play")
                        }
                        FilledTonalButton(onClick = { player.playAlbum(d, copy = shown, shuffled = true) }) {
                            Icon(Icons.Rounded.Shuffle, null, Modifier.size(ButtonDefaults.IconSize))
                            Spacer(Modifier.width(ButtonDefaults.IconSpacing))
                            Text("Shuffle")
                        }
                    }
                }
                itemsIndexed(copy?.tracks ?: emptyList(), key = { _, t -> t.id }) { i, t ->
                    TrackRow(t, playing = t.id.toString() == playingId) { player.playAlbum(d, copy = shown, start = i) }
                }
            }
        }
    }
}

@Composable
private fun TrackRow(t: Track, playing: Boolean, onClick: () -> Unit) {
    val colour = if (playing) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface
    Row(
        Modifier.fillMaxWidth().clip(MaterialTheme.shapes.small).clickable(onClick = onClick).heightIn(min = 48.dp)
            .padding(vertical = 10.dp, horizontal = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            t.number?.toString() ?: "",
            Modifier.width(32.dp),
            style = MaterialTheme.typography.bodyMedium.merge(Tabular),
            color = if (playing) colour else MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Text(
            t.title,
            Modifier.weight(1f),
            color = colour,
            fontWeight = if (playing) FontWeight.SemiBold else null,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Text(
            duration(t.durationMs),
            style = MaterialTheme.typography.bodyMedium.merge(Tabular),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

private fun duration(ms: ULong): String {
    val s = (ms / 1000u).toLong()
    return "%d:%02d".format(s / 60, s % 60)
}
