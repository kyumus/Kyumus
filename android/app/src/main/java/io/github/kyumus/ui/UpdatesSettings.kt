package io.github.kyumus.ui

import android.content.Context
import android.text.format.DateUtils
import android.text.format.Formatter
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import io.github.kyumus.BuildConfig
import io.github.kyumus.update.Release
import io.github.kyumus.update.UpdateState
import io.github.kyumus.update.Updates

/**
 * A new version, at the top of Settings while there's something to do
 * about it: what's new, and Install, with the download's progress.
 */
@Composable
internal fun UpdateCard() {
    val state by Updates.state.collectAsState()
    val context = LocalContext.current
    val release = when (val s = state) {
        is UpdateState.Available -> s.release
        is UpdateState.Downloading -> s.release
        is UpdateState.Installing -> s.release
        is UpdateState.Failed -> s.release
        else -> null
    } ?: return
    Card(
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.secondaryContainer),
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
    ) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text("Kyumus ${release.version} is available", style = MaterialTheme.typography.titleMedium)
            if (release.notes.isNotBlank()) Text(release.notes, style = MaterialTheme.typography.bodyMedium)
            when (val s = state) {
                is UpdateState.Downloading -> {
                    val total = release.size.takeIf { it > 0 }
                    if (total != null) {
                        LinearProgressIndicator(progress = { (s.done.toFloat() / total).coerceIn(0f, 1f) }, Modifier.fillMaxWidth())
                    } else {
                        LinearProgressIndicator(Modifier.fillMaxWidth())
                    }
                    Text(
                        "Downloading · ${size(context, s.done)}" + (total?.let { " of ${size(context, it)}" } ?: ""),
                        style = MaterialTheme.typography.bodySmall,
                    )
                }
                is UpdateState.Installing -> Text(
                    "Android asks before installing. Kyumus closes while it updates; open it again afterwards.",
                    style = MaterialTheme.typography.bodySmall,
                )
                else -> {
                    if (s is UpdateState.Failed) {
                        Text(s.message, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.error)
                    }
                    FilledTonalButton(onClick = { Updates.install(context, release) }) {
                        Text(if (s is UpdateState.Failed) "Try again" else "Install" + sizeNote(context, release))
                    }
                }
            }
        }
    }
}

private fun sizeNote(context: Context, r: Release): String = if (r.size > 0) " · ${size(context, r.size)}" else ""

private fun size(context: Context, bytes: Long): String = Formatter.formatShortFileSize(context, bytes)

/** The version, the daily check and Check now, at the end of Settings. */
@Composable
internal fun UpdatesSection() {
    val context = LocalContext.current
    val state by Updates.state.collectAsState()
    val enabled by Updates.enabled.collectAsState()
    Heading("Updates")
    Text(
        "Kyumus ${BuildConfig.VERSION_NAME}",
        style = MaterialTheme.typography.bodyLarge,
        modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
    )
    SwitchRow("Check for updates", enabled) { Updates.setEnabled(context, it) }
    Explanation(
        "Once a day, when you open Kyumus, it asks kyumus.app for the newest version number. " +
            "Nothing about you or your music is sent. A new version is downloaded from GitHub " +
            "only when you choose to install it.",
    )
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        TextButton(onClick = { Updates.check(context) }, enabled = state !is UpdateState.Checking) { Text("Check now") }
        when (val s = state) {
            is UpdateState.Checking -> CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
            is UpdateState.Current -> Text(
                "Up to date · checked " + DateUtils.getRelativeTimeSpanString(
                    s.checkedAt, System.currentTimeMillis(), DateUtils.MINUTE_IN_MILLIS,
                ),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            is UpdateState.Failed -> if (s.release == null) {
                Text(s.message, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.error)
            }
            is UpdateState.Available, is UpdateState.Downloading, is UpdateState.Installing -> Text(
                "A new version is shown at the top",
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            UpdateState.Unchecked -> Unit
        }
    }
}
