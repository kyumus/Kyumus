@file:OptIn(ExperimentalMaterial3Api::class)

package io.github.kyumus.ui

import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.material3.IconToggleButton
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.Image
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.QueueMusic
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Pause
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.Repeat
import androidx.compose.material.icons.rounded.RepeatOne
import androidx.compose.material.icons.rounded.Shuffle
import androidx.compose.material.icons.rounded.SkipNext
import androidx.compose.material.icons.rounded.SkipPrevious
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.foundation.text.TextAutoSize
import androidx.compose.material3.LocalTextStyle
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.ui.unit.sp
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.media3.common.MediaItem
import androidx.media3.common.Player
import io.github.kyumus.Extra
import io.github.kyumus.NowPlayingView
import io.github.kyumus.PlayerModel
import io.github.kyumus.playback.Output
import io.github.kyumus.playback.OutputInfo
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import uniffi.kyumus_ffi.Lyrics
import uniffi.kyumus_ffi.localLyrics
import uniffi.kyumus_ffi.LyricsQuery
import uniffi.kyumus_ffi.OnlineLyrics
import uniffi.kyumus_ffi.cachedOnlineLyrics
import uniffi.kyumus_ffi.findOnlineLyrics
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.TextButton
import androidx.compose.material3.FilledTonalButton
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextAlign
import java.io.File

private val MediaItem.accent: Int?
    get() = mediaMetadata.extras?.takeIf { it.containsKey(Extra.ACCENT) }?.getInt(Extra.ACCENT)
private val MediaItem.coverPath: String? get() = mediaMetadata.extras?.getString(Extra.COVER)
private val MediaItem.filePath: String? get() = mediaMetadata.extras?.getString(Extra.PATH)
private val MediaItem.quality: String? get() = mediaMetadata.extras?.getString(Extra.QUALITY)

/** The bar above the bottom edge while something plays. Library colours. */
@Composable
fun MiniPlayer(
    player: PlayerModel,
    modifier: Modifier = Modifier,
    coverShared: Boolean = true,
    // False when the navigation bar sits below and takes the inset itself.
    bottomInset: Boolean = true,
) {
    val item = player.current ?: return
    var drag by remember { mutableFloatStateOf(0f) }
    Surface(
        modifier
            .fillMaxWidth()
            .clickable { player.expanded = true }
            .pointerInput(Unit) {
                detectVerticalDragGestures(
                    onDragStart = { drag = 0f },
                    onDragEnd = { if (drag < -40f) player.expanded = true },
                ) { _, dy -> drag += dy }
            },
        color = MaterialTheme.colorScheme.surfaceContainer,
    ) {
        Column(if (bottomInset) Modifier.navigationBarsPadding() else Modifier) {
            LinearProgressIndicator(
                progress = { if (player.duration > 0) player.position.toFloat() / player.duration else 0f },
                Modifier.fillMaxWidth().height(2.dp),
                drawStopIndicator = {},
                gapSize = 0.dp,
            )
            Row(Modifier.padding(horizontal = 12.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                // Hidden while now playing is open, so the one cover can
                // grow out of here and return.
                Box(Modifier.size(48.dp)) {
                    androidx.compose.animation.AnimatedVisibility(!player.expanded || !coverShared, enter = fadeIn(), exit = fadeOut()) {
                        CompositionLocalProvider(LocalVisibilityScope provides this) {
                            CoverArt(item.coverPath, item.accent, Modifier.size(48.dp).sharedCover("now-playing", coverShared))
                        }
                    }
                }
                Column(Modifier.weight(1f).padding(horizontal = 12.dp)) {
                    Text(
                        item.mediaMetadata.title?.toString() ?: "",
                        style = MaterialTheme.typography.titleSmall,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        item.mediaMetadata.artist?.toString() ?: "",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                IconButton(onClick = player::playPause) {
                    Icon(
                        if (player.playing) Icons.Rounded.Pause else Icons.Rounded.PlayArrow,
                        if (player.playing) "Pause" else "Play",
                    )
                }
            }
        }
    }
}

@Composable
fun NowPlaying(player: PlayerModel, modifier: Modifier = Modifier, coverShared: Boolean = true) {
    val item = player.current ?: return
    var queueOpen by remember { mutableStateOf(false) }
    // On a tablet the queue is part of now playing (unless hidden), not a sheet.
    var queueShown by rememberSaveable { mutableStateOf(true) }
    CoverTheme(item.accent) {
        Box(modifier) {
            CoverBackdrop(item.coverPath)
            BoxWithConstraints(Modifier.fillMaxSize().safeDrawingPadding().padding(horizontal = 24.dp)) {
                // A phone turned sideways: the view on the left, the rest on the right.
                val sideways = maxWidth > maxHeight && maxHeight < 600.dp
                // A tablet: the queue beside the view (landscape), or under
                // the controls (portrait).
                val queueBeside = maxWidth >= 720.dp && maxHeight >= 600.dp && maxWidth > maxHeight
                val queueBelow = !queueBeside && maxWidth >= 600.dp && maxHeight >= 1000.dp
                val inline = queueBeside || queueBelow
                if (queueOpen && !inline) QueueSheet(player) { queueOpen = false }
                Column(Modifier.fillMaxSize()) {
                    Row(Modifier.fillMaxWidth().padding(top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                        IconButton(onClick = { player.expanded = false }) {
                            Icon(Icons.Rounded.KeyboardArrowDown, "Close now playing")
                        }
                        Views(player, Modifier.weight(1f).padding(horizontal = 4.dp))
                        // Cast to the TV (with Google Play services; else nothing shows).
                        CastButton()
                        if (inline) {
                            IconToggleButton(queueShown, onCheckedChange = { queueShown = it }) {
                                Icon(Icons.AutoMirrored.Rounded.QueueMusic, if (queueShown) "Hide queue" else "Show queue")
                            }
                        } else {
                            IconButton(onClick = { queueOpen = true }) {
                                Icon(Icons.AutoMirrored.Rounded.QueueMusic, "Queue")
                            }
                        }
                    }
                    if (queueBeside && queueShown) {
                        Row(Modifier.weight(1f)) {
                            Column(Modifier.weight(1f)) {
                                CentreViews(player, item, coverShared, Modifier.weight(1f).fillMaxWidth().padding(vertical = 16.dp))
                                Details(player, item)
                            }
                            Spacer(Modifier.width(24.dp))
                            QueueList(
                                player,
                                Modifier.width(360.dp).fillMaxHeight().padding(top = 16.dp),
                                rows = Color.Transparent,
                                inset = 0.dp,
                            )
                        }
                    } else if (queueBelow && queueShown) {
                        CentreViews(player, item, coverShared, Modifier.weight(1.4f).fillMaxWidth().padding(vertical = 16.dp))
                        Details(player, item)
                        QueueList(player, Modifier.weight(1f).fillMaxWidth(), rows = Color.Transparent, inset = 0.dp)
                    } else if (sideways) {
                        Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                            CentreViews(player, item, coverShared, Modifier.weight(1f).fillMaxHeight().padding(vertical = 12.dp))
                            Spacer(Modifier.width(32.dp))
                            Column(Modifier.weight(1f)) { Details(player, item) }
                        }
                    } else {
                        CentreViews(player, item, coverShared, Modifier.weight(1f).fillMaxWidth().padding(vertical = 16.dp))
                        Details(player, item)
                    }
                }
            }
        }
    }
}

/** Title, artist, signal path, seek bar and buttons. */
@Composable
private fun Details(player: PlayerModel, item: MediaItem) {
    Text(
        item.mediaMetadata.title?.toString() ?: "",
        style = MaterialTheme.typography.headlineSmall,
        fontWeight = FontWeight.Bold,
        maxLines = 2,
        overflow = TextOverflow.Ellipsis,
    )
    Text(
        item.mediaMetadata.artist?.toString() ?: "",
        style = MaterialTheme.typography.titleMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
    )
    Spacer(Modifier.height(6.dp))
    SignalPathLine(item.quality)
    Spacer(Modifier.height(12.dp))
    Seek(player)
    Transport(player)
    Spacer(Modifier.height(16.dp))
}

@Composable
private fun Views(player: PlayerModel, modifier: Modifier = Modifier) {
    SingleChoiceSegmentedButtonRow(modifier) {
        NowPlayingView.entries.forEachIndexed { i, v ->
            SegmentedButton(
                selected = player.view == v,
                onClick = { player.view = v },
                shape = SegmentedButtonDefaults.itemShape(i, NowPlayingView.entries.size),
                icon = {},
                // Narrow phones (about 411 dp) leave each tab ~86 dp: less
                // padding, and the label shrinks a step rather than clip.
                contentPadding = PaddingValues(horizontal = 6.dp),
            ) {
                Text(
                    v.name,
                    maxLines = 1,
                    autoSize = TextAutoSize.StepBased(minFontSize = 8.sp, maxFontSize = LocalTextStyle.current.fontSize),
                )
            }
        }
    }
}

@Composable
private fun CentreViews(player: PlayerModel, item: MediaItem, coverShared: Boolean, modifier: Modifier) {
    val pager = rememberPagerState(player.view.ordinal) { NowPlayingView.entries.size }
    // The segmented buttons and swiping move together.
    LaunchedEffect(player.view) { if (pager.currentPage != player.view.ordinal) pager.animateScrollToPage(player.view.ordinal) }
    LaunchedEffect(pager.settledPage) { player.view = NowPlayingView.entries[pager.settledPage] }
    HorizontalPager(pager, modifier) { page ->
        when (NowPlayingView.entries[page]) {
            NowPlayingView.Cover -> BoxWithConstraints(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                val side = if (maxWidth < maxHeight) maxWidth else maxHeight
                CoverArt(item.coverPath, item.accent, Modifier.size(side).sharedCover("now-playing", coverShared))
            }
            NowPlayingView.Lyrics -> LyricsView(item, player.position, player::seekTo)
            NowPlayingView.Spectrum -> SpectrumView(player.playing, Modifier.fillMaxSize())
        }
    }
}

/** Where a track's lyrics stand. */
private sealed interface LyricsState {
    data object Loading : LyricsState
    data class Shown(val lyrics: Lyrics, val online: Boolean) : LyricsState
    /** None with the track, and not looked up online (recently). */
    data object Missing : LyricsState
    data object Searching : LyricsState
    data object NotFound : LyricsState
    data object Instrumental : LyricsState
    data class Failed(val message: String) : LyricsState
}

private fun OnlineLyrics.state(): LyricsState = when (this) {
    is OnlineLyrics.Found -> if (lyrics.lines.isEmpty()) LyricsState.NotFound else LyricsState.Shown(lyrics, online = true)
    OnlineLyrics.Instrumental -> LyricsState.Instrumental
    OnlineLyrics.NotFound -> LyricsState.NotFound
    is OnlineLyrics.Failed -> LyricsState.Failed(message)
}

/**
 * The track's own lyrics (tags or an .lrc beside it); else an earlier
 * online answer. Looking a track up online happens only when asked, as on
 * the desktop, since it sends the track's details to lrclib.net.
 */
@Composable
private fun LyricsView(item: MediaItem, position: Long, seek: (Long) -> Unit) {
    val context = LocalContext.current
    val cacheDir = remember { File(context.cacheDir, "lyrics").path }
    val m = item.mediaMetadata
    val query = LyricsQuery(
        artist = m.artist?.toString().orEmpty(),
        title = m.title?.toString().orEmpty(),
        album = m.albumTitle?.toString().orEmpty(),
        durationMs = (m.durationMs ?: 0L).toULong(),
    )
    val path = item.filePath
    var state by remember(path) { mutableStateOf<LyricsState>(LyricsState.Loading) }
    var asks by remember(path) { mutableIntStateOf(0) }
    LaunchedEffect(path, asks) {
        if (asks == 0) {
            state = withContext(Dispatchers.IO) {
                path?.let { localLyrics(it) }?.takeIf { it.lines.isNotEmpty() }?.let { LyricsState.Shown(it, online = false) }
                    ?: cachedOnlineLyrics(query, cacheDir)?.state()
                    ?: LyricsState.Missing
            }
        } else {
            state = LyricsState.Searching
            state = withContext(Dispatchers.IO) { findOnlineLyrics(query, cacheDir) }.state()
            if (state is LyricsState.Shown) path?.let { io.github.kyumus.playback.LyricsFound.paths.tryEmit(it) }
            // The rest of the album too, so its next tracks are ready.
            item.mediaMetadata.extras?.takeIf { it.containsKey(Extra.ALBUM_ID) }?.getLong(Extra.ALBUM_ID)?.let {
                io.github.kyumus.playback.AlbumLyrics.fetch(context, it, path)
            }
        }
    }
    when (val st = state) {
        is LyricsState.Shown -> LyricLines(st.lyrics, st.online, position, seek)
        LyricsState.Loading -> Unit
        LyricsState.Searching -> LyricsMessage("Searching LRCLIB…") { CircularProgressIndicator(Modifier.size(32.dp)) }
        LyricsState.Missing -> LyricsMessage(
            "No lyrics for this track",
            note = "Search online sends the artist, title, album and length of this album's tracks to lrclib.net, " +
                "so the next ones are ready too.",
        ) { FilledTonalButton(onClick = { asks++ }) { Text("Search online") } }
        LyricsState.NotFound -> LyricsMessage("LRCLIB has no lyrics for this track") {
            TextButton(onClick = { asks++ }) { Text("Search again") }
        }
        LyricsState.Instrumental -> LyricsMessage("Instrumental", note = "As LRCLIB knows it.")
        is LyricsState.Failed -> LyricsMessage("Couldn’t reach LRCLIB", note = st.message) {
            FilledTonalButton(onClick = { asks++ }) { Text("Try again") }
        }
    }
}

@Composable
private fun LyricsMessage(title: String, note: String? = null, action: (@Composable () -> Unit)? = null) {
    Column(
        Modifier.fillMaxSize().padding(horizontal = 24.dp),
        verticalArrangement = Arrangement.Center,
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Text(
            title,
            style = MaterialTheme.typography.bodyLarge,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
        )
        if (action != null) {
            Spacer(Modifier.height(16.dp))
            action()
        }
        if (note != null) {
            Spacer(Modifier.height(12.dp))
            Text(
                note,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
            )
        }
    }
}

@Composable
private fun LyricLines(l: Lyrics, online: Boolean, position: Long, seek: (Long) -> Unit) {
    val current = if (l.synced) l.lines.indexOfLast { it.atMs != null && it.atMs!!.toLong() <= position } else -1
    val list = rememberLazyListState()
    LaunchedEffect(current) { if (current >= 0) list.animateScrollToItem(current) }
    BoxWithConstraints(Modifier.fillMaxSize()) {
        // The current line sits in the upper third.
        LazyColumn(
            Modifier.fadingEdges(),
            state = list,
            contentPadding = androidx.compose.foundation.layout.PaddingValues(top = maxHeight / 3, bottom = maxHeight * 2 / 3),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            itemsIndexed(l.lines) { i, line ->
                val at = line.atMs
                Text(
                    line.text.ifBlank { "♪" },
                    Modifier.fillMaxWidth().let { if (at != null) it.clickable { seek(at.toLong()) } else it },
                    style = MaterialTheme.typography.headlineSmall,
                    fontWeight = FontWeight.Bold,
                    color = MaterialTheme.colorScheme.onSurface.copy(alpha = if (!l.synced || i == current) 1f else 0.4f),
                )
            }
            if (online) {
                item {
                    Text(
                        "Lyrics from LRCLIB",
                        Modifier.padding(top = 12.dp),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }
    }
}

@Composable
private fun SignalPathLine(quality: String?) {
    val out by Output.state.collectAsState()
    var open by remember { mutableStateOf(false) }
    Row(
        Modifier.clip(MaterialTheme.shapes.small).clickable { open = true }.padding(vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            signalPath(quality, out),
            style = MaterialTheme.typography.bodySmall.merge(Tabular),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
    if (open) {
        ModalBottomSheet(onDismissRequest = { open = false }) {
            Column(Modifier.padding(start = 24.dp, end = 24.dp, bottom = 32.dp)) {
                Text("Signal path", style = MaterialTheme.typography.titleLarge)
                Spacer(Modifier.height(12.dp))
                pathSteps(quality, out).forEachIndexed { i, (step, detail) ->
                    if (i > 0) HorizontalDivider()
                    Row(Modifier.padding(vertical = 12.dp)) {
                        Text(step, Modifier.width(120.dp), style = MaterialTheme.typography.labelLarge)
                        Text(detail, style = MaterialTheme.typography.bodyMedium.merge(Tabular))
                    }
                }
            }
        }
    }
}

private fun khz(rate: Int): String {
    val k = rate / 1000.0
    return if (rate % 1000 == 0) "${rate / 1000} kHz" else "%.1f kHz".format(k)
}

private fun signalPath(quality: String?, o: OutputInfo): String = if (o.castTo != null) {
    listOfNotNull(quality, "Cast to ${o.castTo}").joinToString(" · ")
} else listOfNotNull(
    quality,
    // One decimal: the line is short of room; the sheet has the full value.
    o.levelledDb?.let { "Levelled ${io.github.kyumus.playback.formatDb(it, 1)}" },
    o.mixerRate.takeIf { it > 0 }?.let { "Android mixer ${khz(it)}" },
    o.device,
).joinToString(" · ")

private fun pathSteps(quality: String?, o: OutputInfo): List<Pair<String, String>> {
    // Casting: the TV fetches the file and decodes it; Kyumus's levelling
    // and effects don't apply.
    if (o.castTo != null) {
        return listOf(
            "File" to (quality ?: "Unknown"),
            "Sent" to "Unchanged, over the home network",
            "Decoder" to "The TV's own; Kyumus's levelling and effects are off",
            "Output" to "Cast to ${o.castTo}",
        )
    }
    val decoder = when {
        o.decoder == null -> "Starting"
        o.decoder.startsWith("symphonia") -> "Kyumus (Symphonia), exact"
        else -> "Android (${o.decoder})"
    }
    val handed = if (o.sampleRate > 0) {
        "${khz(o.sampleRate)}, " + when {
            !o.float -> "16-bit"
            // Levelling and the effects change the samples: no longer the file's.
            o.levelledDb != null || o.effects.isNotEmpty() -> "32-bit float"
            else -> "32-bit float, unchanged"
        }
    } else {
        "Starting"
    }
    val mixer = when {
        o.mixerRate <= 0 -> "Unknown rate"
        o.sampleRate > 0 && o.sampleRate != o.mixerRate -> "Resampled to ${khz(o.mixerRate)}, mixed with other sounds"
        // The DAC runs at the track's rate, but Android still mixes, so
        // the bits are not guaranteed to reach it unchanged.
        o.nativeRate -> "${khz(o.mixerRate)}, the track's own rate; mixed, so not bit-perfect"
        else -> "${khz(o.mixerRate)}, mixed with other sounds"
    }
    return listOf(
        "File" to (quality ?: "Unknown"),
        "Decoder" to decoder,
        *listOfNotNull(o.levelling?.let { "Levelling" to it }).toTypedArray(),
        *o.effects.toTypedArray(),
        "To Android" to handed,
        "Android mixer" to mixer,
        "Output" to (o.device ?: "Android output"),
    )
}

@Composable
private fun Seek(player: PlayerModel) {
    var dragging by remember { mutableStateOf<Float?>(null) }
    val duration = player.duration.coerceAtLeast(1L)
    val shown = dragging ?: (player.position.toFloat() / duration)
    Slider(
        value = shown.coerceIn(0f, 1f),
        onValueChange = { dragging = it },
        onValueChangeFinished = {
            dragging?.let { player.seekTo((it * duration).toLong()) }
            dragging = null
        },
    )
    Row(Modifier.fillMaxWidth()) {
        val style = MaterialTheme.typography.labelMedium.merge(Tabular)
        val colour = MaterialTheme.colorScheme.onSurfaceVariant
        Text(clock((shown * duration).toLong()), style = style, color = colour)
        Spacer(Modifier.weight(1f))
        Text("-" + clock(duration - (shown * duration).toLong()), style = style, color = colour)
    }
}

private fun clock(ms: Long): String {
    val s = ms.coerceAtLeast(0L) / 1000
    return "%d:%02d".format(s / 60, s % 60)
}

@Composable
private fun Transport(player: PlayerModel) {
    val accent = MaterialTheme.colorScheme.primary
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    Row(
        Modifier.fillMaxWidth().padding(top = 8.dp),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        IconButton(onClick = player::toggleShuffle) {
            Icon(Icons.Rounded.Shuffle, "Shuffle", tint = if (player.shuffle) accent else quiet)
        }
        IconButton(onClick = { player.previous() }, Modifier.size(56.dp)) {
            Icon(Icons.Rounded.SkipPrevious, "Previous", Modifier.size(36.dp))
        }
        FilledIconButton(
            onClick = player::playPause,
            Modifier.size(80.dp),
            shape = MaterialTheme.shapes.extraLarge,
            colors = IconButtonDefaults.filledIconButtonColors(),
        ) {
            Icon(
                if (player.playing) Icons.Rounded.Pause else Icons.Rounded.PlayArrow,
                if (player.playing) "Pause" else "Play",
                Modifier.size(40.dp),
            )
        }
        IconButton(onClick = { player.next() }, Modifier.size(56.dp)) {
            Icon(Icons.Rounded.SkipNext, "Next", Modifier.size(36.dp))
        }
        IconButton(onClick = player::cycleRepeat) {
            Icon(
                if (player.repeat == Player.REPEAT_MODE_ONE) Icons.Rounded.RepeatOne else Icons.Rounded.Repeat,
                when (player.repeat) {
                    Player.REPEAT_MODE_ALL -> "Repeat: all"
                    Player.REPEAT_MODE_ONE -> "Repeat: this track"
                    else -> "Repeat: off"
                },
                tint = if (player.repeat == Player.REPEAT_MODE_OFF) quiet else accent,
            )
        }
    }
}

/** Lines fade out at the top and bottom instead of being cut off. */
private fun Modifier.fadingEdges() = graphicsLayer(compositingStrategy = CompositingStrategy.Offscreen)
    .drawWithContent {
        drawContent()
        drawRect(
            Brush.verticalGradient(
                0f to Color.Transparent, 0.12f to Color.Black, 0.88f to Color.Black, 1f to Color.Transparent,
            ),
            blendMode = BlendMode.DstIn,
        )
    }

/** A cover at any size: 8 dp corners, the accent colour until it loads. */
@Composable
fun CoverArt(path: String?, accent: Int?, modifier: Modifier = Modifier) {
    val image = rememberCoverImage(path)
    val placeholder = accent?.let { Color(0xff000000.toInt() or it) }
        ?: MaterialTheme.colorScheme.surfaceVariant
    Box(modifier.aspectRatio(1f).clip(CoverShape).background(placeholder)) {
        if (image != null) Image(image, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
    }
}
