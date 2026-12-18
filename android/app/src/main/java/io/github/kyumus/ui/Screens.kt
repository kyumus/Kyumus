@file:OptIn(ExperimentalSharedTransitionApi::class, ExperimentalLayoutApi::class)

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
import android.text.format.Formatter
import androidx.compose.material3.TextButton
import androidx.compose.runtime.collectAsState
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
import kotlinx.coroutines.launch
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.wrapContentHeight
import androidx.compose.material.icons.automirrored.rounded.PlaylistAdd
import androidx.compose.material.icons.automirrored.rounded.PlaylistPlay
import androidx.compose.material.icons.rounded.Delete
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material.icons.rounded.Favorite
import androidx.compose.material.icons.rounded.FavoriteBorder
import androidx.compose.material.icons.automirrored.rounded.QueueMusic
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.IconButton
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.material.icons.automirrored.outlined.QueueMusic
import androidx.compose.material.icons.automirrored.rounded.QueueMusic
import androidx.compose.material.icons.outlined.LibraryMusic
import androidx.compose.material.icons.rounded.LibraryMusic
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationRail
import androidx.compose.material3.NavigationRailItem
import androidx.compose.ui.graphics.vector.ImageVector
import io.github.kyumus.Dest
import io.github.kyumus.Page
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

/** Brief messages at the bottom of the screen ("Playing next: …"). */
val LocalSnackbar = staticCompositionLocalOf<SnackbarHostState?> { null }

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
        val snackbar = remember { SnackbarHostState() }
        SharedTransitionLayout {
          CompositionLocalProvider(
              LocalSharedScope provides this,
              LocalScrolls provides remember { Scrolls() },
              LocalSnackbar provides snackbar,
          ) {
          BoxWithConstraints(Modifier.fillMaxSize()) {
            // Window size classes: a bar below 600 dp, a rail above it, and
            // from 840 dp an album opens in a pane beside the list.
            val rail = maxWidth >= 600.dp
            val wide = maxWidth >= 840.dp
            // Now playing as a panel needs a tablet's height; a phone
            // turned sideways gets the full screen.
            val panel = wide && maxHeight >= 600.dp
            Column(Modifier.fillMaxSize()) {
                Row(Modifier.weight(1f)) {
                    if (rail) Rail(model)
                    Box(
                        Modifier.weight(1f).windowInsetsPadding(
                            // The top inset is left to each page, so album
                            // colours can reach under the status bar.
                            WindowInsets.safeDrawing.only(
                                when {
                                    !rail -> WindowInsetsSides.Horizontal
                                    player.current == null -> WindowInsetsSides.End + WindowInsetsSides.Bottom
                                    else -> WindowInsetsSides.End
                                },
                            ),
                        ),
                    ) {
                        // Switching destinations fades through, as Material's bar does.
                        AnimatedContent(
                            model.dest,
                            transitionSpec = { fadeIn(tween(210, delayMillis = 90)) togetherWith fadeOut(tween(90)) },
                        ) { d ->
                            if (wide) Panes(d, model, player) else Stack(d, model, player)
                        }
                        SnackbarHost(snackbar, Modifier.align(Alignment.BottomCenter))
                    }
                }
                // The mini player's cover grows into now playing's, except
                // beside the tablet's panel, where both stay on screen.
                // On a phone the album's colours reach the bottom edge, as
                // they reach the top: the bars below its page take them on.
                val page = if (rail) null else model.pages().lastOrNull() as? Page.AlbumPage
                EdgeTheme(page?.detail?.album?.cover?.accent?.toInt()) {
                    Column {
                        TransferStrip({ model.openSettings() }, bottomInset = rail && player.current == null)
                        MiniPlayer(player, coverShared = !panel, bottomInset = rail)
                        if (!rail) Bar(model)
                    }
                }
            }
            // Back from another destination's top level goes to Library.
            BackHandler(model.dest != Dest.Library && model.pages().isEmpty()) { model.home() }
            BackHandler(player.expanded) { player.expanded = false }
            // Phone: now playing fills the screen. Wide: a panel over the right.
            AnimatedVisibility(
                player.expanded,
                // A wide tablet's panel has room for the queue beside the view.
                if (panel) {
                    Modifier.align(Alignment.CenterEnd).fillMaxHeight()
                        .width(if (maxWidth >= 1100.dp) maxWidth * 0.65f else maxOf(maxWidth / 2, 480.dp))
                } else {
                    Modifier.fillMaxSize()
                },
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

private fun Dest.icon(selected: Boolean): ImageVector = when (this) {
    Dest.Library -> if (selected) Icons.Rounded.LibraryMusic else Icons.Outlined.LibraryMusic
    Dest.Playlists -> if (selected) Icons.AutoMirrored.Rounded.QueueMusic else Icons.AutoMirrored.Outlined.QueueMusic
    Dest.Search -> Icons.Rounded.Search
}

@Composable
private fun Bar(model: LibraryModel) {
    NavigationBar {
        Dest.entries.forEach { d ->
            val selected = model.dest == d
            NavigationBarItem(selected, onClick = { model.go(d) }, icon = { Icon(d.icon(selected), null) }, label = { Text(d.label) })
        }
    }
}

@Composable
private fun Rail(model: LibraryModel) {
    NavigationRail(Modifier.fillMaxHeight()) {
        Spacer(Modifier.height(12.dp))
        Dest.entries.forEach { d ->
            val selected = model.dest == d
            NavigationRailItem(selected, onClick = { model.go(d) }, icon = { Icon(d.icon(selected), null) }, label = { Text(d.label) })
        }
    }
}

/** A destination's top level: Library, Playlists or Search. */
@Composable
private fun Home(d: Dest, model: LibraryModel, player: PlayerModel, modifier: Modifier) {
    when (d) {
        Dest.Library -> LibraryHome(model, player, modifier)
        Dest.Playlists -> PlaylistsHome(model, modifier)
        Dest.Search -> SearchHome(model, player, modifier)
    }
}

@Composable
private fun PageView(p: Page, model: LibraryModel, player: PlayerModel, modifier: Modifier) {
    when (p) {
        is Page.AlbumPage -> AlbumPage(p.detail, model, player, modifier)
        is Page.Albums -> AlbumsPage(p, model, modifier)
        is Page.Person -> PersonPage(p, model, modifier)
        is Page.PlaylistPage -> PlaylistPage(p.detail, model, player, modifier)
        Page.Settings -> SettingsPage(model, modifier)
    }
}

/**
 * A destination on a phone or a narrow tablet: its top level, or the page
 * opened over it. Opening an album grows its cover from the grid into the
 * page while the rest fades through; the predictive Back gesture plays it
 * backwards under your finger, and lets go only if you do.
 */
@Composable
private fun Stack(d: Dest, model: LibraryModel, player: PlayerModel) {
    val top = model.pages(d).lastOrNull()
    val state = remember { SeekableTransitionState(top) }
    LaunchedEffect(top) {
        if (state.currentState != top || state.targetState != top) state.animateTo(top)
    }
    PredictiveBackHandler(enabled = top != null && model.dest == d) { progress ->
        val below = model.pages(d).dropLast(1).lastOrNull()
        try {
            progress.collect { e -> state.seekTo(e.progress, targetState = below) }
            state.animateTo(below)
            model.back()
        } catch (e: CancellationException) {
            state.animateTo(top)
        }
    }
    rememberTransition(state).AnimatedContent(
        transitionSpec = {
            // Material's fade-through; the cover moves on its own.
            fadeIn(tween(210, delayMillis = 90)) togetherWith fadeOut(tween(90))
        },
        contentKey = { it?.key ?: "home" },
    ) { page ->
        CompositionLocalProvider(LocalVisibilityScope provides this) {
            if (page == null) Home(d, model, player, Modifier.fillMaxSize()) else PageView(page, model, player, Modifier.fillMaxSize())
        }
    }
}

/**
 * A destination on a wide screen: lists and pages on the left, and an
 * album beside them on the right.
 */
@Composable
private fun Panes(d: Dest, model: LibraryModel, player: PlayerModel) {
    val pages = model.pages(d)
    val album = pages.lastOrNull() as? Page.AlbumPage
    val left = pages.lastOrNull { it !is Page.AlbumPage }
    BackHandler(pages.isNotEmpty() && model.dest == d) { model.back() }
    Row {
        AnimatedContent(
            left,
            Modifier.weight(1f),
            transitionSpec = { fadeIn(tween(210, delayMillis = 90)) togetherWith fadeOut(tween(90)) },
            contentKey = { it?.key ?: "home" },
        ) { page ->
            if (page == null) Home(d, model, player, Modifier.fillMaxSize()) else PageView(page, model, player, Modifier.fillMaxSize())
        }
        if (album != null) {
            VerticalDivider()
            AlbumPage(album.detail, model, player, Modifier.width(420.dp))
        }
    }
}

@Composable
private fun AccessScreen() {
    val context = LocalContext.current
    // On a tablet the words keep to a readable measure in the middle.
    Box(Modifier.fillMaxSize().safeDrawingPadding().padding(32.dp), contentAlignment = Alignment.Center) {
        Column(Modifier.widthIn(max = 560.dp)) {
            Text("Kyumus plays the music on this device", style = MaterialTheme.typography.headlineSmall)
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
}

@Composable
private fun AlbumPage(d: AlbumDetail, model: LibraryModel, player: PlayerModel, modifier: Modifier) {
    val playingId = player.current?.mediaId
    val snackbar = LocalSnackbar.current
    val scope = rememberCoroutineScope()
    // The copy shown: the one playing, if it is this album; else the best.
    var shown by remember(d.album.id) {
        mutableIntStateOf(d.copies.indexOfFirst { c -> c.tracks.any { it.id.toString() == playingId } }.coerceAtLeast(0))
    }
    var choosing by remember { mutableStateOf(false) }
    // The track whose "Add to playlist" sheet is open.
    var adding by remember { mutableStateOf<Track?>(null) }
    val copy = d.copies.getOrNull(shown)
    CoverTheme(d.album.cover?.accent?.toInt()) {
        if (choosing) CopiesSheet(d.copies, shown, onChoose = { shown = it; choosing = false }) { choosing = false }
        adding?.let { t ->
            AddToPlaylistSheet(t, model) { message ->
                adding = null
                if (message != null) scope.launch { snackbar?.showSnackbar(message) }
            }
        }
        BoxWithConstraints(modifier) {
            // With little height, a full-width cover would push the title
            // and Play off the screen.
            val coverMax = if (maxHeight < 600.dp) maxHeight * 0.45f else maxWidth
            CoverBackdrop(d.album.cover?.path)
            val top = WindowInsets.statusBars.asPaddingValues().calculateTopPadding()
            LazyColumn(
                Modifier.fillMaxSize(),
                // Kept while another destination is shown.
                state = LocalScrolls.current.list("album-${d.album.id}"),
                contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = top + 16.dp, bottom = 16.dp),
            ) {
                item {
                    CoverArt(d.album.cover?.path, d.album.cover?.accent?.toInt(), Modifier.widthIn(max = coverMax).fillMaxWidth().sharedCover("cover-${d.album.id}"))
                    Spacer(Modifier.height(16.dp))
                    Text(d.album.title, style = MaterialTheme.typography.headlineMedium)
                    ArtistLinks(d, model::openPerson)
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
                        Spacer(Modifier.weight(1f))
                        AlbumMenu(d, model)
                    }
                }
                val tracks = copy?.tracks ?: emptyList()
                // A track with no disc number goes with disc 1, as tags often
                // leave it out there; headers only when there are discs.
                val multiDisc = tracks.map { it.disc ?: 1u }.distinct().size > 1
                val classical = d.genres.any { g -> g.lowercase().let { "classical" in it || "classique" in it } }
                tracks.forEachIndexed { i, t ->
                    val disc = t.disc ?: 1u
                    val newDisc = multiDisc && (i == 0 || (tracks[i - 1].disc ?: 1u) != disc)
                    if (newDisc) {
                        item(key = "disc-$disc") {
                            Text(
                                "Disc $disc",
                                Modifier.padding(start = 4.dp, top = if (i == 0) 0.dp else 16.dp, bottom = 4.dp).semantics { heading() },
                                style = MaterialTheme.typography.titleSmall,
                                color = MaterialTheme.colorScheme.primary,
                            )
                        }
                    }
                    // A run of movements sits under its work's name, with the
                    // composer once there instead of under every movement.
                    val work = t.work
                    if (work != null && (newDisc || i == 0 || tracks[i - 1].work != work)) {
                        item(key = "work-$i") {
                            WorkHeading(work, t.composer?.takeIf { classical }, first = i == 0 || newDisc)
                        }
                    }
                    item(key = t.id) {
                        // As on the desktop: a guest artist, and on classical
                        // albums the composer, under the title.
                        val credit = listOfNotNull(
                            t.artist.takeIf { it.isNotBlank() && it != d.album.artist },
                            t.composer?.takeIf { classical && work == null },
                        ).joinToString(" · ")
                        val favourite = model.isFavourite(t)
                        TrackRow(
                            t,
                            credit,
                            playing = t.id.toString() == playingId,
                            favourite = favourite,
                            onFavourite = {
                                val now = model.toggleFavourite(t)
                                scope.launch {
                                    snackbar?.showSnackbar(if (now) "Added to favourites: ${t.title}" else "Removed from favourites: ${t.title}")
                                }
                            },
                            onAddToPlaylist = { adding = t },
                            onPlayNext = {
                                player.playNext(t, d.album)
                                scope.launch { snackbar?.showSnackbar("Playing next: ${t.title}") }
                            },
                            onAddToQueue = {
                                player.addToQueue(t, d.album)
                                scope.launch { snackbar?.showSnackbar("Added to queue: ${t.title}") }
                            },
                        ) { player.playAlbum(d, copy = shown, start = i) }
                    }
                }
            }
        }
    }
}

/**
 * An album's menu: for music from the computer, Remove from Phone (after
 * asking), which frees its space and stops the computer sending it.
 */
@Composable
private fun AlbumMenu(d: AlbumDetail, model: LibraryModel) {
    val context = LocalContext.current
    val syncer = remember { (context.applicationContext as io.github.kyumus.KyumusApp).syncer }
    val synced = remember(d) { d.copies.flatMap { it.tracks }.map { it.path }.filter(syncer::isSynced) }
    if (synced.isEmpty()) return
    val computer by syncer.computer.collectAsState()
    val snackbar = LocalSnackbar.current
    val scope = rememberCoroutineScope()
    var menu by remember { mutableStateOf(false) }
    var asking by remember { mutableStateOf(false) }
    Box {
        IconButton(onClick = { menu = true }) {
            Icon(Icons.Rounded.MoreVert, "More for ${d.album.title}")
        }
        DropdownMenu(menu, onDismissRequest = { menu = false }) {
            DropdownMenuItem(
                text = { Text("Remove from Phone") },
                leadingIcon = { Icon(Icons.Rounded.Delete, null) },
                onClick = { menu = false; asking = true },
            )
        }
    }
    if (asking) {
        // Its tracks; the cover and lyrics with them are a little more.
        val bytes = remember(synced) { synced.sumOf { java.io.File(it).length() } }
        val from = computer?.name ?: "the computer"
        AlertDialog(
            onDismissRequest = { asking = false },
            title = { Text("Remove ${d.album.title} from This Phone?") },
            text = {
                Text(
                    "This frees ${Formatter.formatShortFileSize(context, bytes)}. " +
                        "$from stops sending the album; send it again from there to have it back. " +
                        "If one of its tracks is in a playlist sent from $from, that track comes back with the playlist.",
                )
            },
            confirmButton = {
                TextButton(onClick = {
                    asking = false
                    scope.launch {
                        val freed = syncer.remove(synced)
                        model.back()
                        snackbar?.showSnackbar(
                            "Removed ${d.album.title} · ${Formatter.formatShortFileSize(context, freed)} freed",
                        )
                    }
                }) { Text("Remove") }
            },
            dismissButton = { TextButton(onClick = { asking = false }) { Text("Cancel") } },
        )
    }
}

/** The album artists, each opening their page, as the desktop's links do. */
@Composable
private fun ArtistLinks(d: AlbumDetail, onArtist: (Long) -> Unit) {
    val style = MaterialTheme.typography.titleMedium
    if (d.artists.isEmpty()) {
        // A compilation: "Various Artists" leads nowhere.
        Text(d.album.artist, style = style)
        return
    }
    FlowRow(verticalArrangement = Arrangement.Center) {
        d.artists.forEachIndexed { i, a ->
            if (i > 0) Text(" · ", style = style, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(
                a.name,
                Modifier
                    .clip(MaterialTheme.shapes.small)
                    .clickable(onClickLabel = "Go to ${a.name}", role = Role.Button) { onArtist(a.id) }
                    .heightIn(min = 32.dp)
                    .wrapContentHeight(Alignment.CenterVertically),
                style = style,
            )
        }
    }
}

@Composable
private fun WorkHeading(work: String, composer: String?, first: Boolean) {
    Column(
        Modifier.fillMaxWidth().padding(start = 36.dp, end = 4.dp, top = if (first) 4.dp else 16.dp, bottom = 2.dp)
            .semantics(mergeDescendants = true) { heading() },
    ) {
        Text(work, style = MaterialTheme.typography.titleSmall)
        if (composer != null) {
            Text(composer, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
private fun TrackRow(
    t: Track,
    credit: String,
    playing: Boolean,
    favourite: Boolean,
    onFavourite: () -> Unit,
    onAddToPlaylist: () -> Unit,
    onPlayNext: () -> Unit,
    onAddToQueue: () -> Unit,
    onClick: () -> Unit,
) {
    val colour = if (playing) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface
    Row(
        Modifier.fillMaxWidth().clip(MaterialTheme.shapes.small).clickable(onClick = onClick).heightIn(min = 48.dp)
            .padding(start = 4.dp, top = 4.dp, bottom = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            t.number?.toString() ?: "",
            Modifier.width(32.dp),
            style = MaterialTheme.typography.bodyMedium.merge(Tabular),
            color = if (playing) colour else MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Column(Modifier.weight(1f)) {
            Text(
                // Within a work, the movement; it is the title otherwise.
                t.movement,
                color = colour,
                fontWeight = if (playing) FontWeight.SemiBold else null,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (credit.isNotEmpty()) {
                Text(
                    credit,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        if (favourite) {
            Icon(
                Icons.Rounded.Favorite,
                "Favourite",
                Modifier.padding(start = 8.dp).size(16.dp),
                tint = MaterialTheme.colorScheme.primary,
            )
        }
        Text(
            formatDuration(t.durationMs),
            Modifier.padding(start = 8.dp),
            style = MaterialTheme.typography.bodyMedium.merge(Tabular),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        var menu by remember { mutableStateOf(false) }
        Box {
            IconButton(onClick = { menu = true }) {
                Icon(Icons.Rounded.MoreVert, "More for ${t.title}", tint = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            DropdownMenu(menu, onDismissRequest = { menu = false }) {
                DropdownMenuItem(
                    text = { Text("Play next") },
                    leadingIcon = { Icon(Icons.AutoMirrored.Rounded.PlaylistPlay, null) },
                    onClick = { menu = false; onPlayNext() },
                )
                DropdownMenuItem(
                    text = { Text("Add to queue") },
                    leadingIcon = { Icon(Icons.AutoMirrored.Rounded.QueueMusic, null) },
                    onClick = { menu = false; onAddToQueue() },
                )
                DropdownMenuItem(
                    text = { Text("Add to playlist") },
                    leadingIcon = { Icon(Icons.AutoMirrored.Rounded.PlaylistAdd, null) },
                    onClick = { menu = false; onAddToPlaylist() },
                )
                DropdownMenuItem(
                    text = { Text(if (favourite) "Remove from favourites" else "Favourite") },
                    leadingIcon = { Icon(if (favourite) Icons.Rounded.Favorite else Icons.Rounded.FavoriteBorder, null) },
                    onClick = { menu = false; onFavourite() },
                )
            }
        }
    }
}

internal fun formatDuration(ms: ULong): String {
    val s = (ms / 1000u).toLong()
    return "%d:%02d".format(s / 60, s % 60)
}
