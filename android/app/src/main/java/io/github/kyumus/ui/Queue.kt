@file:OptIn(ExperimentalMaterial3Api::class)

package io.github.kyumus.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Delete
import androidx.compose.material.icons.rounded.DragHandle
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.rememberSwipeToDismissBoxState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import io.github.kyumus.Extra
import io.github.kyumus.PlayerModel
import io.github.kyumus.QueueEntry
import sh.calvin.reorderable.ReorderableItem
import sh.calvin.reorderable.rememberReorderableLazyListState

/**
 * The queue, in the order it will play, in a sheet over now playing (on a
 * phone). Tap to play from there; drag the handle to reorder (not while
 * shuffling, when the order is random); swipe left to remove.
 */
@Composable
fun QueueSheet(player: PlayerModel, onDismiss: () -> Unit) {
    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = rememberModalBottomSheetState()) {
        QueueList(player, Modifier.fillMaxWidth())
    }
}

/**
 * The queue as a list: in [QueueSheet], or beside the cover in now
 * playing on a tablet ([rows] then lets the backdrop show through).
 */
@Composable
fun QueueList(player: PlayerModel, modifier: Modifier = Modifier, rows: Color = Color.Unspecified, inset: Dp = 24.dp) {
    // The list as the person sees it while dragging; the player catches up
    // when they let go.
    var entries by remember(player.queue) { mutableStateOf(player.queue) }
    val list = rememberLazyListState()
    val reorder = rememberReorderableLazyListState(list) { from, to ->
        entries = entries.toMutableList().apply { add(to.index, removeAt(from.index)) }
    }
    LaunchedEffect(Unit) {
        if (player.queuePosition > 0) list.scrollToItem(player.queuePosition - 1)
    }
    Column(modifier) {
        Row(Modifier.padding(start = inset, end = inset, bottom = 8.dp), verticalAlignment = Alignment.Bottom) {
            Text("Queue", style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f))
            Text(
                summary(player),
                style = MaterialTheme.typography.bodyMedium.merge(Tabular),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        if (player.shuffle) {
            Text(
                "Shuffle is on, so this is the order it will play in. Turn it off to reorder.",
                Modifier.padding(horizontal = inset, vertical = 4.dp),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        LazyColumn(state = list, modifier = Modifier.fillMaxWidth()) {
            items(entries, key = { it.key }) { e ->
                ReorderableItem(reorder, key = e.key) { dragging ->
                    val place = entries.indexOf(e)
                    QueueRow(
                        e,
                        playing = place == player.queuePosition,
                        played = place < player.queuePosition,
                        dragging = dragging,
                        canMove = !player.shuffle,
                        rows = rows,
                        inset = inset,
                        onPlay = { player.playAt(e.index) },
                        onRemove = { player.remove(e.index) },
                        handle = Modifier.draggableHandle(
                            onDragStopped = { player.move(e.index, entries.indexOfFirst { it.key == e.key }) },
                        ),
                        onMove = { by ->
                            val to = (place + by).coerceIn(0, entries.lastIndex)
                            player.move(e.index, to)
                        },
                    )
                }
            }
        }
    }
}

private fun summary(player: PlayerModel): String {
    val left = player.queue.drop(player.queuePosition.coerceAtLeast(0) + 1)
        .sumOf { it.item.mediaMetadata.durationMs ?: 0L } + (player.duration - player.position).coerceAtLeast(0L)
    val n = player.queue.size
    val minutes = (left / 60_000).toInt()
    val time = if (minutes >= 60) "%d h %02d min".format(minutes / 60, minutes % 60) else "$minutes min"
    return "$n ${if (n == 1) "track" else "tracks"} · $time left"
}

@Composable
private fun QueueRow(
    e: QueueEntry,
    playing: Boolean,
    played: Boolean,
    dragging: Boolean,
    canMove: Boolean,
    rows: Color,
    inset: Dp,
    onPlay: () -> Unit,
    onRemove: () -> Unit,
    handle: Modifier,
    onMove: (Int) -> Unit,
) {
    val swipe = rememberSwipeToDismissBoxState()
    SwipeToDismissBox(
        swipe,
        enableDismissFromStartToEnd = false,
        onDismiss = { if (it == SwipeToDismissBoxValue.EndToStart) onRemove() },
        backgroundContent = {
            // Only while swiping: rows may be see-through over now playing.
            if (swipe.dismissDirection == SwipeToDismissBoxValue.EndToStart) Box(
                Modifier.fillMaxSize().background(MaterialTheme.colorScheme.errorContainer).padding(end = 24.dp),
                contentAlignment = Alignment.CenterEnd,
            ) {
                Icon(Icons.Rounded.Delete, "Remove", tint = MaterialTheme.colorScheme.onErrorContainer)
            }
        },
    ) {
        val md = e.item.mediaMetadata
        val ink = when {
            playing -> MaterialTheme.colorScheme.primary
            played -> MaterialTheme.colorScheme.onSurface.copy(alpha = 0.5f)
            else -> MaterialTheme.colorScheme.onSurface
        }
        Row(
            Modifier
                .fillMaxWidth()
                .background(
                    when {
                        dragging -> MaterialTheme.colorScheme.surfaceContainerHighest
                        rows != Color.Unspecified -> rows
                        else -> MaterialTheme.colorScheme.surfaceContainerLow
                    },
                )
                .clickable(onClick = onPlay)
                .heightIn(min = 64.dp)
                .padding(start = inset, end = (inset - 16.dp).coerceAtLeast(0.dp), top = 8.dp, bottom = 8.dp)
                .semantics {
                    // TalkBack can't drag: offer moving and removing as actions.
                    customActions = listOfNotNull(
                        if (canMove) CustomAccessibilityAction("Move up") { onMove(-1); true } else null,
                        if (canMove) CustomAccessibilityAction("Move down") { onMove(1); true } else null,
                        CustomAccessibilityAction("Remove from queue") { onRemove(); true },
                    )
                },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            val extras = md.extras
            CoverArt(
                extras?.getString(Extra.COVER),
                extras?.takeIf { it.containsKey(Extra.ACCENT) }?.getInt(Extra.ACCENT),
                Modifier.size(44.dp),
            )
            Column(Modifier.weight(1f)) {
                Text(
                    md.title?.toString() ?: "",
                    color = ink,
                    fontWeight = if (playing) FontWeight.SemiBold else null,
                    style = MaterialTheme.typography.bodyLarge,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    md.artist?.toString() ?: "",
                    color = if (played) ink else MaterialTheme.colorScheme.onSurfaceVariant,
                    style = MaterialTheme.typography.bodySmall,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Text(
                clock(md.durationMs ?: 0L),
                style = MaterialTheme.typography.bodyMedium.merge(Tabular),
                color = if (played) ink else MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (canMove) {
                IconButton(onClick = {}, modifier = handle) {
                    Icon(Icons.Rounded.DragHandle, "Drag to reorder", tint = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            } else {
                Box(Modifier.size(8.dp).background(Color.Transparent))
            }
        }
    }
}

private fun clock(ms: Long): String {
    val s = ms.coerceAtLeast(0L) / 1000
    return "%d:%02d".format(s / 60, s % 60)
}
