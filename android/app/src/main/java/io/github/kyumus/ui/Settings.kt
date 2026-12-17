package io.github.kyumus.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import io.github.kyumus.LibraryModel
import io.github.kyumus.playback.Levelling
import io.github.kyumus.playback.PlaybackSettings

/** Settings: for now, loudness levelling. The equaliser joins it in Phase 11. */
@Composable
internal fun SettingsPage(model: LibraryModel, modifier: Modifier) {
    val levelling by PlaybackSettings.levelling.collectAsState()
    Column(modifier.statusBarsPadding()) {
        PageBar("Settings", null) { model.back() }
        Column(
            Modifier.verticalScroll(rememberScrollState()).padding(bottom = 24.dp).widthIn(max = 640.dp),
        ) {
            Text(
                "Loudness levelling",
                style = MaterialTheme.typography.titleSmall,
                color = MaterialTheme.colorScheme.primary,
                modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 16.dp, bottom = 4.dp),
            )
            Text(
                "Uses the ReplayGain tags in your files, so tracks play at an even loudness. " +
                    "Files without them play unchanged, and nothing is ever made loud enough to clip.",
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
            )
            Column(Modifier.selectableGroup()) {
                Levelling.entries.forEach { l ->
                    Row(
                        Modifier.fillMaxWidth()
                            .selectable(l == levelling, role = Role.RadioButton) { PlaybackSettings.setLevelling(l) }
                            .padding(horizontal = 16.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(16.dp),
                    ) {
                        RadioButton(selected = l == levelling, onClick = null)
                        Column {
                            Text(l.label, style = MaterialTheme.typography.bodyLarge)
                            Text(
                                l.detail,
                                style = MaterialTheme.typography.bodyMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                }
            }
        }
    }
}
