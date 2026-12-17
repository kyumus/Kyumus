package io.github.kyumus.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.Sort
import androidx.compose.material.icons.rounded.Check
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import io.github.kyumus.AlbumOrder
import io.github.kyumus.TrackOrder
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material.icons.rounded.MusicNote
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.snapshots.SnapshotStateList
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import io.github.kyumus.LibraryModel
import io.github.kyumus.Page
import io.github.kyumus.PlayerModel
import io.github.kyumus.Shelf
import kotlinx.coroutines.launch
import uniffi.kyumus_ffi.Album
import uniffi.kyumus_ffi.Category
import uniffi.kyumus_ffi.Cover
import uniffi.kyumus_ffi.ScanPhase
import uniffi.kyumus_ffi.ScanProgress

/**
 * Where each list and grid was scrolled to, kept while a page opens over
 * it (the page replaces it on a phone, so it leaves the composition).
 */
class Scrolls {
    private val grids = mutableMapOf<String, LazyGridState>()
    private val lists = mutableMapOf<String, LazyListState>()
    fun grid(key: String) = grids.getOrPut(key) { LazyGridState() }
    fun list(key: String) = lists.getOrPut(key) { LazyListState() }

    /** Which rows of a page are expanded (a composer's works). */
    private val expanded = mutableMapOf<String, SnapshotStateList<Int>>()
    fun expanded(key: String) = expanded.getOrPut(key) { mutableStateListOf() }
}

val LocalScrolls = staticCompositionLocalOf { Scrolls() }

/** A destination's title, as large as the album page's. */
@Composable
internal fun TopTitle(title: String, actions: @Composable () -> Unit = {}) {
    Row(
        Modifier.fillMaxWidth().padding(start = 16.dp, end = 4.dp, top = 12.dp, bottom = 8.dp).heightIn(min = 48.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(title, Modifier.weight(1f), style = MaterialTheme.typography.headlineMedium)
        actions()
    }
}

/** The bar of a page opened over a destination: Back, title and a detail line. */
@Composable
internal fun PageBar(title: String, detail: String?, onBack: () -> Unit) {
    Row(Modifier.fillMaxWidth().padding(start = 4.dp, end = 16.dp, top = 4.dp, bottom = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, "Back") }
        Column(Modifier.padding(start = 4.dp)) {
            Text(title, style = MaterialTheme.typography.titleLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (detail != null) {
                Text(detail, style = MaterialTheme.typography.bodyMedium.merge(Tabular), color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}

/** Library: the chips, and the albums, artists, composers, genres, tags or tracks. */
@Composable
internal fun LibraryHome(model: LibraryModel, player: PlayerModel, modifier: Modifier) {
    LaunchedEffect(Unit) { model.ensureShelf() }
    val scrolls = LocalScrolls.current
    val scope = rememberCoroutineScope()
    Column(modifier.statusBarsPadding()) {
        TopTitle("Library") {
            when (model.shelf) {
                Shelf.Albums -> SortMenu("Sort albums", AlbumOrder.entries, model.albumOrder, { it.label }) { o ->
                    // A new order starts at the top. Requested rather than
                    // scrolled, so the grid doesn't follow the old first
                    // album to its new place when the order arrives.
                    scope.launch {
                        model.sortAlbums(o).join()
                        scrolls.grid("albums").requestScrollToItem(0)
                    }
                }
                Shelf.Tracks -> SortMenu("Sort tracks", TrackOrder.entries, model.trackOrder, { it.label }) { o ->
                    model.sortTracks(o)
                    scrolls.list("tracks").requestScrollToItem(0)
                }
                // Artists, composers, genres and tags are always A–Z.
                else -> {}
            }
            var menu by remember { mutableStateOf(false) }
            Box {
                IconButton(onClick = { menu = true }) { Icon(Icons.Rounded.MoreVert, "More") }
                DropdownMenu(menu, onDismissRequest = { menu = false }) {
                    DropdownMenuItem(
                        text = { Text("Settings") },
                        onClick = { menu = false; model.openSettings() },
                    )
                    DropdownMenuItem(
                        text = { Text("Rescan the Music folder") },
                        enabled = !model.scanning,
                        onClick = { menu = false; model.scan() },
                    )
                }
            }
        }
        LazyRow(
            Modifier.fillMaxWidth(),
            state = scrolls.list("chips"),
            contentPadding = PaddingValues(horizontal = 16.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            items(Shelf.entries) { s ->
                FilterChip(selected = model.shelf == s, onClick = { model.choose(s) }, label = { Text(s.label) })
            }
        }
        // Only scans long enough to notice show, as on the desktop, so the
        // quick check at every launch doesn't flash a bar.
        var showScan by remember { mutableStateOf(false) }
        LaunchedEffect(model.scanning) {
            showScan = false
            if (model.scanning) {
                kotlinx.coroutines.delay(500)
                showScan = true
            }
        }
        if (model.scanning && showScan) ScanBar(model.progress)
        model.error?.let { Text("Scan failed: $it", Modifier.padding(16.dp), color = MaterialTheme.colorScheme.error) }
        when (val s = model.shelf) {
            Shelf.Albums -> {
                if (model.albums.isEmpty() && !model.scanning) Empty("No albums yet. Copy some music into the Music folder.")
                AlbumGrid(model.albums, scrolls.grid("albums")) { model.open(it.id) }
            }
            Shelf.Tracks -> TrackList(model, player)
            else -> CategoryList(s, model.categories[s], scrolls.list(s.name)) { model.openCategory(s, it) }
        }
    }
}

/** The sort button, and its menu with the current order ticked. */
@Composable
private fun <T> SortMenu(label: String, orders: List<T>, current: T, name: (T) -> String, onSort: (T) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        IconButton(onClick = { open = true }) { Icon(Icons.AutoMirrored.Rounded.Sort, label) }
        DropdownMenu(open, onDismissRequest = { open = false }) {
            Text(
                label,
                Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                style = MaterialTheme.typography.labelLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            orders.forEach { o ->
                val selected = o == current
                DropdownMenuItem(
                    text = { Text(name(o)) },
                    onClick = {
                        open = false
                        if (!selected) onSort(o)
                    },
                    trailingIcon = if (selected) {
                        { Icon(Icons.Rounded.Check, null) }
                    } else {
                        null
                    },
                    modifier = Modifier.semantics { this.selected = selected },
                )
            }
        }
    }
}

/** Under the chips while a scan runs: the desktop's wording, and a bar. */
@Composable
private fun ScanBar(p: ScanProgress?) {
    val what = when (p?.phase) {
        null, ScanPhase.WALKING -> "Finding music"
        ScanPhase.READING -> "Reading tags"
        ScanPhase.WRITING -> "Updating library"
        ScanPhase.ARTWORK -> "Caching covers"
    }
    val numbers = java.text.NumberFormat.getIntegerInstance()
    val total = p?.total ?: 0uL
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp).padding(top = 8.dp)) {
        Text(
            if (total > 0uL) "$what · ${numbers.format(p!!.done.toLong())} of ${numbers.format(total.toLong())}" else what,
            style = MaterialTheme.typography.bodySmall.merge(Tabular),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        if (total > 0uL) {
            LinearProgressIndicator(
                progress = { (p!!.done.toFloat() / total.toFloat()).coerceIn(0f, 1f) },
                Modifier.fillMaxWidth().padding(vertical = 4.dp),
            )
        } else {
            LinearProgressIndicator(Modifier.fillMaxWidth().padding(vertical = 4.dp))
        }
    }
}

@Composable
internal fun Empty(text: String) {
    Text(
        text,
        Modifier.padding(horizontal = 16.dp, vertical = 24.dp),
        style = MaterialTheme.typography.bodyLarge,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

@Composable
internal fun AlbumGrid(
    albums: List<Album>,
    state: LazyGridState,
    showYear: Boolean = false,
    onOpen: (Album) -> Unit,
) {
    LazyVerticalGrid(
        GridCells.Adaptive(152.dp),
        Modifier.fillMaxSize(),
        state = state,
        contentPadding = PaddingValues(12.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        items(albums, key = { it.id }) { a -> AlbumTile(a, showYear) { onOpen(a) } }
    }
}

@Composable
internal fun AlbumTile(a: Album, showYear: Boolean, onClick: () -> Unit) {
    Column(Modifier.clip(CoverShape).clickable(onClick = onClick)) {
        CoverArt(a.cover?.path, a.cover?.accent?.toInt(), Modifier.fillMaxWidth().sharedCover("cover-${a.id}"))
        Text(
            a.title,
            Modifier.padding(top = 6.dp),
            style = MaterialTheme.typography.titleSmall,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        // On an artist's page every album has the same artist; the year says more.
        val second = if (showYear) a.year?.toString() ?: "" else a.artist
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                second,
                Modifier.weight(1f, fill = false),
                style = MaterialTheme.typography.bodySmall.merge(Tabular),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            a.badge?.let { HiResBadge(it, a.quality, Modifier.padding(start = 6.dp)) }
        }
        if (a.copies > 1u) {
            Text(
                "${a.copies} copies",
                style = MaterialTheme.typography.labelSmall.merge(Tabular),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

/**
 * The desktop's quality pill, only for hi-res: "24/96". TalkBack reads
 * the whole quality, since "24/96" alone means little to someone new to it.
 */
@Composable
private fun HiResBadge(short: String, quality: String, modifier: Modifier = Modifier) {
    Text(
        short,
        modifier
            .clip(CircleShape)
            .background(MaterialTheme.colorScheme.onSurface.copy(alpha = 0.1f))
            .padding(horizontal = 5.dp)
            .semantics { contentDescription = "Hi-Res, $quality" },
        style = MaterialTheme.typography.labelSmall.merge(Tabular),
        fontWeight = FontWeight.Bold,
        color = MaterialTheme.colorScheme.onSurface,
        maxLines = 1,
    )
}

/** A small cover: rounded like every cover, or round for a person. */
@Composable
internal fun Thumb(cover: Cover?, size: Dp, round: Boolean = false, icon: ImageVector = Icons.Rounded.MusicNote) {
    Box(Modifier.size(size).clip(if (round) CircleShape else CoverShape)) {
        if (cover != null) {
            CoverArt(cover.path, cover.accent?.toInt(), Modifier.fillMaxSize())
        } else {
            Box(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.surfaceContainerHighest), contentAlignment = Alignment.Center) {
                Icon(icon, null, Modifier.size(size / 2), tint = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}

/** One row of a list: a thumbnail, two lines, and something at the end. */
@Composable
internal fun ListRow(
    thumb: (@Composable () -> Unit)?,
    title: String,
    detail: String,
    highlighted: Boolean = false,
    end: String? = null,
    trailing: (@Composable () -> Unit)? = null,
    modifier: Modifier = Modifier,
    // Less inside a grid, which has its own padding.
    inset: Dp = 16.dp,
    onClick: () -> Unit,
) {
    val colour = if (highlighted) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface
    Row(
        modifier.fillMaxWidth().clickable(onClick = onClick).heightIn(min = 64.dp).padding(horizontal = inset, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (thumb != null) {
            thumb()
            Spacer(Modifier.width(16.dp))
        }
        Column(Modifier.weight(1f)) {
            Text(
                title,
                style = MaterialTheme.typography.bodyLarge,
                color = colour,
                fontWeight = if (highlighted) FontWeight.SemiBold else null,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            // A row with nothing more to say centres its title.
            if (detail.isNotBlank()) {
                Text(
                    detail,
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        if (end != null) {
            Text(
                end,
                Modifier.padding(start = 12.dp),
                style = MaterialTheme.typography.bodyMedium.merge(Tabular),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        if (trailing != null) {
            Spacer(Modifier.width(8.dp))
            trailing()
        }
    }
}

/** "Artist · Album", leaving out what a file's tags don't say. */
internal fun joinDetail(vararg parts: String) = parts.filter { it.isNotBlank() }.joinToString(" · ")

internal fun albumCount(n: UInt) = if (n == 1u) "1 album" else "$n albums"

@Composable
private fun CategoryList(shelf: Shelf, items: List<Category>?, state: LazyListState, onOpen: (Category) -> Unit) {
    if (items == null) return
    if (items.isEmpty()) {
        Empty(
            when (shelf) {
                Shelf.Composers -> "No composers yet. They come from the files' Composer tags."
                Shelf.Genres -> "No genres yet. They come from the files' Genre tags."
                Shelf.Tags -> "No personal tags yet. Tags you give albums on the desktop will come over with sync."
                else -> "No artists yet. Copy some music into the Music folder."
            },
        )
        return
    }
    val person = shelf == Shelf.Artists || shelf == Shelf.Composers
    LazyColumn(Modifier.fillMaxSize(), state = state, contentPadding = PaddingValues(vertical = 4.dp)) {
        items(items, key = { it.id }) { c ->
            ListRow({ Thumb(c.cover, 48.dp, round = person) }, c.name, albumCount(c.albums)) { onOpen(c) }
        }
    }
}

@Composable
private fun TrackList(model: LibraryModel, player: PlayerModel) {
    val tracks = model.tracks ?: return
    if (tracks.isEmpty()) {
        Empty("No tracks yet. Copy some music into the Music folder.")
        return
    }
    val scope = rememberCoroutineScope()
    val playing = player.current?.mediaId
    LazyColumn(Modifier.fillMaxSize(), state = LocalScrolls.current.list("tracks")) {
        itemsIndexed(tracks, key = { _, t -> t.id }) { i, t ->
            ListRow(
                null,
                t.title,
                joinDetail(t.artist, t.album),
                highlighted = t.id.toString() == playing,
                end = formatDuration(t.durationMs),
            ) {
                // Plays on through the list, as far as a queue sensibly reaches.
                scope.launch { player.playTracks(model.playableFrom(i)) }
            }
        }
    }
}

/** The albums of an artist, composer, genre or tag. */
@Composable
internal fun AlbumsPage(p: Page.Albums, model: LibraryModel, modifier: Modifier) {
    Column(modifier.statusBarsPadding()) {
        PageBar(p.category.name, albumCount(p.albums.size.toUInt())) { model.back() }
        AlbumGrid(p.albums, LocalScrolls.current.grid(p.key)) { model.open(it.id) }
    }
}
