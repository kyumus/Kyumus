@file:OptIn(ExperimentalMaterial3Api::class)

package io.github.kyumus.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import uniffi.kyumus_ffi.Copy

/**
 * The copies of an album (formats, editions), best first, as on the
 * desktop's "Copies" switch. Choosing one shows its tracks; Play then
 * plays that copy.
 */
@Composable
fun CopiesSheet(copies: List<Copy>, shown: Int, onChoose: (Int) -> Unit, onDismiss: () -> Unit) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(Modifier.padding(bottom = 24.dp).selectableGroup()) {
            Text("Copies", Modifier.padding(start = 24.dp, end = 24.dp, bottom = 8.dp), style = MaterialTheme.typography.titleLarge)
            copies.forEachIndexed { i, c ->
                ListItem(
                    headlineContent = { Text(c.quality, style = MaterialTheme.typography.titleMedium.merge(Tabular)) },
                    supportingContent = {
                        Text(listOf(tracks(c), minutes(c), folder(c.dir)).joinToString(" · "), style = MaterialTheme.typography.bodyMedium.merge(Tabular))
                    },
                    leadingContent = { RadioButton(selected = i == shown, onClick = null) },
                    trailingContent = if (i == 0) {
                        { Text("Best", style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary) }
                    } else {
                        null
                    },
                    colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                    modifier = Modifier
                        .clickable { onChoose(i) }
                        .padding(horizontal = 8.dp)
                        .semantics {
                            role = Role.RadioButton
                            selected = i == shown
                        },
                )
            }
        }
    }
}

private fun tracks(c: Copy) = "${c.tracks.size} ${if (c.tracks.size == 1) "track" else "tracks"}"

private fun minutes(c: Copy): String {
    val m = (c.tracks.sumOf { it.durationMs.toLong() } / 60_000).toInt()
    return if (m >= 60) "%d h %02d min".format(m / 60, m % 60) else "$m min"
}

/** The copy's folder, from the Music folder down. */
private fun folder(dir: String): String {
    val i = dir.indexOf("/Music/")
    return if (i >= 0) dir.substring(i + "/Music/".length) else dir.substringAfterLast('/')
}
