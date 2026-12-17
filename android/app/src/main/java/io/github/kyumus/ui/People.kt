package io.github.kyumus.ui

import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyGridScope
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ExpandLess
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.dp
import io.github.kyumus.LibraryModel
import io.github.kyumus.Page
import uniffi.kyumus_ffi.Album
import uniffi.kyumus_ffi.Work

/**
 * An artist or composer, laid out as the desktop's artist page: their
 * albums oldest first, the works they composed (each opening to the
 * albums that record it), and the albums they appear on. A composer known
 * mostly for their works leads with them.
 */
@Composable
internal fun PersonPage(p: Page.Person, model: LibraryModel, modifier: Modifier) {
    val counts = buildList {
        if (p.albums.isNotEmpty()) add(albumCount(p.albums.size.toUInt()))
        if (p.appearsOn.isNotEmpty()) add("appears on ${p.appearsOn.size}")
        if (p.works.isNotEmpty()) add(if (p.works.size == 1) "1 work" else "${p.works.size} works")
    }.joinToString(" · ")
    val worksFirst = p.albums.isEmpty() && p.works.isNotEmpty()
    // Which works are open, kept while an album opens over the page.
    val open = LocalScrolls.current.expanded(p.key)
    Column(modifier.statusBarsPadding()) {
        PageBar(p.info.name, counts.ifEmpty { null }) { model.back() }
        LazyVerticalGrid(
            GridCells.Adaptive(152.dp),
            Modifier.fillMaxSize(),
            state = LocalScrolls.current.grid(p.key),
            contentPadding = PaddingValues(12.dp),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            if (worksFirst) works(p.works, open, model)
            albums("Albums", "albums", p.albums, model)
            if (!worksFirst) works(p.works, open, model)
            // Someone else's albums: the tile names whose they are.
            albums("Appears On", "appears", p.appearsOn, model, showYear = false)
        }
    }
}

private fun LazyGridScope.section(title: String) {
    item(key = "title-$title", span = { GridItemSpan(maxLineSpan) }) {
        Text(
            title,
            Modifier.padding(start = 4.dp, top = 8.dp).semantics { heading() },
            style = MaterialTheme.typography.titleMedium,
        )
    }
}

private fun LazyGridScope.albums(title: String, key: String, albums: List<Album>, model: LibraryModel, showYear: Boolean = true) {
    if (albums.isEmpty()) return
    section(title)
    items(albums, key = { "$key-${it.id}" }) { a -> AlbumTile(a, showYear) { model.open(a.id) } }
}

private fun LazyGridScope.works(works: List<Work>, open: MutableList<Int>, model: LibraryModel) {
    if (works.isEmpty()) return
    section("Works")
    works.forEachIndexed { i, w ->
        item(key = "work-$i", span = { GridItemSpan(maxLineSpan) }) {
            val expanded = i in open
            Column(Modifier.animateContentSize()) {
                WorkRow(w, expanded) { if (expanded) open.remove(i) else open.add(i) }
                if (expanded) {
                    w.recordings.forEach { r ->
                        ListRow(
                            { Thumb(r.cover, 40.dp) },
                            r.album,
                            joinDetail(r.artist, r.year?.toString() ?: ""),
                            modifier = Modifier.padding(start = 24.dp),
                            inset = 4.dp,
                        ) { model.open(r.albumId) }
                    }
                }
            }
        }
    }
}

@Composable
private fun WorkRow(w: Work, expanded: Boolean, onToggle: () -> Unit) {
    val n = w.recordings.size
    val movements = w.recordings.maxOfOrNull { it.tracks } ?: 0u
    val detail = buildList {
        add(if (n == 1) "1 recording" else "$n recordings")
        if (w.multiPart && movements > 1u) add("$movements movements")
    }.joinToString(" · ")
    ListRow(
        { Thumb(w.recordings.firstOrNull()?.cover, 48.dp) },
        w.title,
        detail,
        trailing = {
            Icon(if (expanded) Icons.Rounded.ExpandLess else Icons.Rounded.ExpandMore, null)
        },
        modifier = Modifier.semantics { stateDescription = if (expanded) "Expanded" else "Collapsed" },
        inset = 4.dp,
        onClick = onToggle,
    )
}
