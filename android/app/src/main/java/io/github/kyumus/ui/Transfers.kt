package io.github.kyumus.ui

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.text.format.Formatter
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Download
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.kyumus.KyumusApp
import io.github.kyumus.sync.SyncStatus
import uniffi.kyumus_ffi.SyncProgress

/**
 * Above the mini player, while music arrives from the computer: how far,
 * with a progress bar. A tap opens Settings, where the
 * computer is.
 */
@Composable
internal fun TransferStrip(onOpen: () -> Unit, bottomInset: Boolean) {
    val context = LocalContext.current
    val syncer = remember { (context.applicationContext as KyumusApp).syncer }
    val status by syncer.status.collectAsState()
    val cable by syncer.byCable.collectAsState()
    val now = (status as? SyncStatus.Syncing)?.progress?.takeIf { it.filesTotal > 0u }
    // The last progress, kept while the strip slides away.
    val kept = remember { mutableStateOf<SyncProgress?>(null) }
    if (now != null) kept.value = now
    AskForNotifications(now != null)
    AnimatedVisibility(
        now != null,
        enter = expandVertically() + fadeIn(),
        exit = shrinkVertically() + fadeOut(),
    ) {
        val p = kept.value ?: return@AnimatedVisibility
        val fraction = when {
            p.bytesTotal > 0u -> p.bytesDone.toFloat() / p.bytesTotal.toFloat()
            else -> p.filesDone.toFloat() / p.filesTotal.toFloat()
        }
        val n = minOf(p.filesDone + 1u, p.filesTotal)
        Surface(
            Modifier.fillMaxWidth().clickable(onClick = onOpen),
            color = MaterialTheme.colorScheme.surfaceContainerHigh,
        ) {
            Column(
                (if (bottomInset) Modifier.navigationBarsPadding() else Modifier)
                    .padding(horizontal = 16.dp, vertical = 10.dp),
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Icon(Icons.Rounded.Download, contentDescription = null, Modifier.size(18.dp))
                    Text(
                        "Receiving music${if (cable) " by cable" else ""} · $n of ${p.filesTotal}",
                        Modifier.weight(1f).padding(horizontal = 8.dp),
                        style = MaterialTheme.typography.labelLarge,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        "${size(context, p.bytesDone)} of ${size(context, p.bytesTotal)}",
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                LinearProgressIndicator(
                    progress = { fraction },
                    modifier = Modifier.fillMaxWidth().padding(top = 8.dp),
                )
            }
        }
    }
}

private fun size(context: Context, bytes: ULong) = Formatter.formatShortFileSize(context, bytes.toLong())

/**
 * Android 13 on: asks once to show notifications, when [now] first turns
 * true (music arriving, or a computer paired), so the progress shows with
 * Kyumus closed too.
 */
@Composable
internal fun AskForNotifications(now: Boolean) {
    if (Build.VERSION.SDK_INT < 33) return
    val context = LocalContext.current
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {}
    LaunchedEffect(now) {
        if (!now) return@LaunchedEffect
        val prefs = context.getSharedPreferences("sync", Context.MODE_PRIVATE)
        if (prefs.getBoolean("asked-notifications", false) ||
            context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED
        ) {
            return@LaunchedEffect
        }
        prefs.edit().putBoolean("asked-notifications", true).apply()
        ask.launch(Manifest.permission.POST_NOTIFICATIONS)
    }
}
