package io.github.kyumus.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.QueueMusic
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import io.github.kyumus.LibraryModel
import kotlinx.coroutines.launch
import uniffi.kyumus_ffi.Playlist
import uniffi.kyumus_ffi.Track

/**
 * Adds [t] to a playlist: the playlists that take tracks (not smart ones),
 * and "New playlist" first.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun AddToPlaylistSheet(t: Track, model: LibraryModel, onDone: (message: String?) -> Unit) {
    // Adding outlives the sheet only as long as it must; the message is
    // shown by the page, as the sheet is gone by then.
    val scope = rememberCoroutineScope()
    var lists by remember { mutableStateOf<List<Playlist>?>(null) }
    var naming by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) { lists = model.editablePlaylists() }
    fun finish(message: String) = onDone(message)
    if (naming) {
        NewPlaylistDialog(onCancel = { naming = false }) { name ->
            scope.launch {
                model.newPlaylist(name, t)
                finish("Added to $name: ${t.title}")
            }
        }
    }
    ModalBottomSheet(onDismissRequest = { onDone(null) }, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.navigationBarsPadding()) {
            Text(
                "Add to playlist",
                Modifier.padding(start = 24.dp, end = 24.dp, bottom = 8.dp).semantics { heading() },
                style = MaterialTheme.typography.titleLarge,
            )
            LazyColumn {
                item {
                    ListRow({ SheetIcon { Icon(Icons.Rounded.Add, null) } }, "New playlist", "") { naming = true }
                }
                items(lists.orEmpty(), key = { it.id }) { p ->
                    val count = if (p.count == 1u) "1 track" else "${p.count} tracks"
                    ListRow({ SheetIcon { Icon(Icons.AutoMirrored.Rounded.QueueMusic, null) } }, p.name, count) {
                        scope.launch {
                            model.addToPlaylist(p.id, t)
                            finish("Added to ${p.name}: ${t.title}")
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun SheetIcon(icon: @Composable () -> Unit) {
    Box(
        Modifier.size(48.dp).clip(CoverShape).background(MaterialTheme.colorScheme.secondaryContainer),
        contentAlignment = Alignment.Center,
    ) { icon() }
}

@Composable
private fun NewPlaylistDialog(onCancel: () -> Unit, onCreate: (String) -> Unit) {
    var name by remember { mutableStateOf("") }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    val ok = name.isNotBlank()
    AlertDialog(
        onDismissRequest = onCancel,
        title = { Text("New playlist") },
        text = {
            OutlinedTextField(
                name,
                { name = it },
                Modifier.focusRequester(focus),
                label = { Text("Name") },
                singleLine = true,
                keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences, imeAction = ImeAction.Done),
                keyboardActions = KeyboardActions(onDone = { if (ok) onCreate(name.trim()) }),
            )
        },
        confirmButton = { TextButton(onClick = { onCreate(name.trim()) }, enabled = ok) { Text("Create") } },
        dismissButton = { TextButton(onClick = onCancel) { Text("Cancel") } },
    )
}
