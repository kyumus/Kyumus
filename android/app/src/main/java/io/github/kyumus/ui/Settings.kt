package io.github.kyumus.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.RadioButton
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.dp
import io.github.kyumus.LibraryModel
import io.github.kyumus.playback.Levelling
import io.github.kyumus.playback.PlaybackSettings
import uniffi.kyumus_ffi.analogCharacters
import uniffi.kyumus_ffi.eqApplyPreset
import uniffi.kyumus_ffi.eqPresetName
import uniffi.kyumus_ffi.eqPresets
import uniffi.kyumus_ffi.eqSetGain
import kotlin.math.roundToInt

/**
 * Settings: the computer to sync with, loudness levelling, the equaliser and analogue character. The
 * equaliser and analogue character are the desktop's own processing, kept
 * in the desktop's format.
 */
@Composable
internal fun SettingsPage(model: LibraryModel, modifier: Modifier) {
    Column(modifier.statusBarsPadding()) {
        PageBar("Settings", null) { model.back() }
        Column(
            Modifier.verticalScroll(rememberScrollState()).padding(bottom = 24.dp).widthIn(max = 640.dp),
        ) {
            UpdateCard()
            ComputerSection(model)
            HorizontalDivider(Modifier.padding(vertical = 8.dp))
            LevellingSection()
            HorizontalDivider(Modifier.padding(vertical = 8.dp))
            EqualiserSection()
            HorizontalDivider(Modifier.padding(vertical = 8.dp))
            AnalogueSection()
            HorizontalDivider(Modifier.padding(vertical = 8.dp))
            UpdatesSection()
        }
    }
}

@Composable
internal fun Heading(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.titleSmall,
        color = MaterialTheme.colorScheme.primary,
        modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 16.dp, bottom = 4.dp),
    )
}

@Composable
internal fun Explanation(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
    )
}

/** A switch row: the whole row toggles. */
@Composable
internal fun SwitchRow(label: String, checked: Boolean, onChange: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth()
            .toggleable(checked, role = Role.Switch, onValueChange = onChange)
            .padding(horizontal = 16.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, style = MaterialTheme.typography.bodyLarge, modifier = Modifier.weight(1f))
        Switch(checked = checked, onCheckedChange = null)
    }
}

@Composable
private fun LevellingSection() {
    val levelling by PlaybackSettings.levelling.collectAsState()
    Heading("Loudness levelling")
    Explanation(
        "Uses the ReplayGain tags in your files, so tracks play at an even loudness. " +
            "Files without them play unchanged, and nothing is ever made loud enough to clip.",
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

/** "31 Hz", "1 kHz", "16 kHz". */
private fun hz(f: Double): String = if (f >= 1000) {
    val k = f / 1000
    (if (k == k.roundToInt().toDouble()) k.roundToInt().toString() else "%.1f".format(k)) + " kHz"
} else {
    "${f.roundToInt()} Hz"
}

/** "+4.0 dB", "−2.5 dB", "0 dB". */
private fun db(g: Double): String = when {
    kotlin.math.abs(g) < 0.05 -> "0 dB"
    g < 0 -> "−%.1f dB".format(-g)
    else -> "+%.1f dB".format(g)
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun EqualiserSection() {
    val eq by PlaybackSettings.equalizer.collectAsState()
    val presets = remember { eqPresets() }
    Heading("Equaliser")
    Explanation("Ten bands, the same as the desktop's equaliser.")
    SwitchRow("Equaliser", eq.enabled) { PlaybackSettings.setEqualizer(eq.copy(enabled = it)) }
    FlowRow(
        Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        presets.forEach { p ->
            FilterChip(
                selected = eq.preset == p.id,
                onClick = { PlaybackSettings.setEqualizer(eqApplyPreset(eq, p.id)) },
                label = { Text(p.name) },
                enabled = eq.enabled,
            )
        }
        if (eq.preset == "custom") {
            FilterChip(selected = true, onClick = {}, label = { Text(eqPresetName("custom")) }, enabled = eq.enabled)
        }
    }
    eq.bands.forEachIndexed { i, band ->
        val name = hz(band.frequency)
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                name,
                style = MaterialTheme.typography.bodyMedium.merge(Tabular),
                modifier = Modifier.width(56.dp),
            )
            Slider(
                value = band.gain.toFloat(),
                onValueChange = { v ->
                    // Half-decibel steps, as the desktop's sliders move.
                    val g = (v * 2).roundToInt() / 2.0
                    if (g != band.gain) PlaybackSettings.setEqualizer(eqSetGain(eq, i.toUInt(), g))
                },
                // The desktop's range: deeper cuts than boosts.
                valueRange = -24f..12f,
                enabled = eq.enabled,
                // No fill from the left end: −24 dB isn't a baseline, and a
                // filled track would make 0 dB look like a big boost.
                colors = SliderDefaults.colors(
                    activeTrackColor = MaterialTheme.colorScheme.secondaryContainer,
                    inactiveTrackColor = MaterialTheme.colorScheme.secondaryContainer,
                    disabledActiveTrackColor = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.12f),
                    disabledInactiveTrackColor = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.12f),
                ),
                modifier = Modifier.weight(1f).semantics {
                    contentDescription = "$name band"
                    stateDescription = db(band.gain)
                },
            )
            Text(
                db(band.gain),
                style = MaterialTheme.typography.bodyMedium.merge(Tabular),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.width(72.dp).padding(start = 8.dp),
            )
        }
    }
}

@Composable
private fun AnalogueSection() {
    val analog by PlaybackSettings.analog.collectAsState()
    val characters = remember { analogCharacters() }
    Heading("Analogue character")
    Explanation("The traits of tape, vinyl or valves, added as the music plays. Noise and clicks are left out.")
    SwitchRow("Analogue character", analog.enabled) { PlaybackSettings.setAnalog(analog.copy(enabled = it)) }
    SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp)) {
        characters.forEachIndexed { i, c ->
            SegmentedButton(
                selected = analog.character == c.character,
                onClick = { PlaybackSettings.setAnalog(analog.copy(character = c.character)) },
                shape = SegmentedButtonDefaults.itemShape(i, characters.size),
                enabled = analog.enabled,
            ) { Text(c.name) }
        }
    }
    characters.firstOrNull { it.character == analog.character }?.let { Explanation(it.description) }
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text("Drive", style = MaterialTheme.typography.bodyMedium, modifier = Modifier.width(56.dp))
        val percent = "${(analog.drive * 100).roundToInt()}%"
        Slider(
            value = analog.drive.toFloat(),
            onValueChange = { PlaybackSettings.setAnalog(analog.copy(drive = ((it * 20).roundToInt() / 20.0))) },
            enabled = analog.enabled,
            modifier = Modifier.weight(1f).semantics {
                contentDescription = "Drive"
                stateDescription = percent
            },
        )
        Text(
            percent,
            style = MaterialTheme.typography.bodyMedium.merge(Tabular),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.width(72.dp).padding(start = 8.dp),
        )
    }
}
