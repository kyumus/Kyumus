package io.github.kyumus.ui

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.MusicNote
import androidx.compose.material.icons.rounded.Person
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import io.github.kyumus.LibraryModel
import io.github.kyumus.PlayerModel
import kotlinx.coroutines.launch
import uniffi.kyumus_ffi.SearchHit
import uniffi.kyumus_ffi.SearchKind

/** Search: artists, albums and tracks as you type, as on the desktop. */
@Composable
internal fun SearchHome(model: LibraryModel, player: PlayerModel, modifier: Modifier) {
    val focus = remember { FocusRequester() }
    val keyboard = LocalSoftwareKeyboardController.current
    val scope = rememberCoroutineScope()
    // Coming to Search means typing, unless there are results to go back to.
    LaunchedEffect(Unit) { if (model.query.isEmpty()) focus.requestFocus() }
    Column(modifier.statusBarsPadding()) {
        TextField(
            model.query,
            model::search,
            Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp).focusRequester(focus),
            placeholder = { Text("Artists, albums and tracks") },
            leadingIcon = { Icon(Icons.Rounded.Search, null) },
            trailingIcon = {
                if (model.query.isNotEmpty()) {
                    IconButton(onClick = { model.search(""); focus.requestFocus() }) { Icon(Icons.Rounded.Close, "Clear") }
                }
            },
            singleLine = true,
            shape = CircleShape,
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
            keyboardActions = KeyboardActions(onSearch = { keyboard?.hide() }),
            colors = TextFieldDefaults.colors(
                focusedIndicatorColor = Color.Transparent,
                unfocusedIndicatorColor = Color.Transparent,
                disabledIndicatorColor = Color.Transparent,
            ),
        )
        if (model.query.isNotBlank() && model.searched == model.query && model.hits.isEmpty()) {
            Empty("Nothing matches “${model.query.trim()}”.")
        }
        val groups = model.hits.groupBy { it.kind }
        val playing = player.current?.mediaId
        LazyColumn(
            Modifier.fillMaxSize(),
            // The list scrolls clear of the keyboard.
            contentPadding = PaddingValues(bottom = WindowInsets.ime.asPaddingValues().calculateBottomPadding() + 8.dp),
        ) {
            for (kind in listOf(SearchKind.ARTIST, SearchKind.ALBUM, SearchKind.TRACK)) {
                val hits = groups[kind] ?: continue
                item(key = "head-$kind") {
                    Text(
                        when (kind) {
                            SearchKind.ARTIST -> "Artists"
                            SearchKind.ALBUM -> "Albums"
                            SearchKind.TRACK -> "Tracks"
                        },
                        Modifier.padding(start = 16.dp, end = 16.dp, top = 16.dp, bottom = 4.dp).semantics { heading() },
                        style = MaterialTheme.typography.titleSmall,
                        color = MaterialTheme.colorScheme.primary,
                    )
                }
                items(hits, key = { "$kind-${it.id}" }) { h ->
                    Hit(h, playing = kind == SearchKind.TRACK && h.id.toString() == playing) {
                        keyboard?.hide()
                        when (kind) {
                            SearchKind.ARTIST -> model.openArtist(h.id, h.label)
                            SearchKind.ALBUM -> model.open(h.albumId ?: h.id)
                            // A track plays in its album, so the album carries on after it.
                            SearchKind.TRACK -> scope.launch {
                                val d = h.albumId?.let { model.album(it) } ?: return@launch
                                val copy = d.copies.indexOfFirst { c -> c.tracks.any { it.id == h.id } }
                                if (copy < 0) return@launch
                                player.playAlbum(d, copy, d.copies[copy].tracks.indexOfFirst { it.id == h.id })
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun Hit(h: SearchHit, playing: Boolean, onClick: () -> Unit) {
    val person = h.kind == SearchKind.ARTIST
    ListRow(
        { Thumb(h.cover, 48.dp, round = person, icon = if (person) Icons.Rounded.Person else Icons.Rounded.MusicNote) },
        h.label,
        h.detail,
        highlighted = playing,
        end = h.durationMs?.let { formatDuration(it) },
        onClick = onClick,
    )
}
