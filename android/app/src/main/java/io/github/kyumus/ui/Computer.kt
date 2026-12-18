package io.github.kyumus.ui

import android.text.format.DateUtils
import android.text.format.Formatter
import android.content.Intent
import android.net.Uri
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.QrCodeScanner
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions
import io.github.kyumus.KyumusApp
import io.github.kyumus.sync.SyncStatus

/**
 * Settings → Computer: pairing with Kyumus on the desktop by its QR code,
 * and how syncing with it is going.
 */
@Composable
internal fun ComputerSection(model: io.github.kyumus.LibraryModel) {
    val context = LocalContext.current
    val syncer = remember { (context.applicationContext as KyumusApp).syncer }
    val computer by syncer.computer.collectAsState()
    val status by syncer.status.collectAsState()
    val lastSynced by syncer.lastSynced.collectAsState()
    val background by syncer.background.collectAsState()
    val cable by syncer.byCable.collectAsState()
    var notACode by remember { mutableStateOf(false) }
    var forgetting by remember { mutableStateOf(false) }
    // Android 17 on: the local network needs permission. A code waits for
    // it; once refused, asking again goes to the app's settings.
    var waitingCode by remember { mutableStateOf<String?>(null) }
    var refused by remember { mutableStateOf(false) }
    val allow = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        val code = waitingCode
        waitingCode = null
        if (!granted) {
            refused = true
        } else if (code != null) {
            syncer.pair(code)
        } else {
            syncer.syncNow()
        }
    }
    val askForNetwork = {
        if (refused) {
            context.startActivity(
                Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:${context.packageName}")),
            )
        } else {
            allow.launch(io.github.kyumus.sync.Syncer.LOCAL_NETWORK)
        }
    }
    val pairWith = { code: String ->
        if (syncer.hasLocalNetwork()) {
            syncer.pair(code)
        } else {
            waitingCode = code
            askForNetwork()
        }
    }

    val scan = rememberLauncherForActivityResult(ScanContract()) { result ->
        val text = result.contents ?: return@rememberLauncherForActivityResult
        if (syncer.isPairingCode(text)) pairWith(text) else notACode = true
    }
    val startScan = {
        scan.launch(
            ScanOptions()
                .setDesiredBarcodeFormats(ScanOptions.QR_CODE)
                .setPrompt("Scan the code in Kyumus on your computer: Preferences, Phones, Pair a Phone")
                .setBeepEnabled(false)
                .setOrientationLocked(false),
        )
    }

    Heading("Computer")
    val c = computer
    // Once paired, so music arriving shows in a notification.
    AskForNotifications(c != null)
    if (c == null) {
        Explanation(
            "Pair with Kyumus on your computer to get albums and playlists from it over your home network, " +
                "or by USB cable. " +
                "Plays, favourites and playlists made here go back to it.",
        )
        if (status is SyncStatus.Pairing) {
            ListItem(
                headlineContent = { Text("Pairing…") },
                supportingContent = { LinearProgressIndicator(Modifier.fillMaxWidth().padding(top = 8.dp)) },
                colors = ListItemDefaults.colors(containerColor = MaterialTheme.colorScheme.surface),
            )
        } else {
            (status as? SyncStatus.Failed)?.let {
                Explanation("Pairing didn't work: ${it.message}")
            }
            if (status == SyncStatus.NeedsPermission) {
                Explanation("Kyumus needs permission to reach your computer on the local network.")
            }
            Button(
                onClick = startScan,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
            ) {
                Icon(Icons.Outlined.QrCodeScanner, contentDescription = null)
                Text("Pair with a Computer", Modifier.padding(start = 8.dp))
            }
        }
    } else {
        val s = status
        ListItem(
            leadingContent = { Icon(Icons.Outlined.Computer, contentDescription = null) },
            headlineContent = { Text(c.name) },
            supportingContent = {
                Column {
                    Text(statusText(context, s, lastSynced, cable))
                    if (s is SyncStatus.Syncing) {
                        val p = s.progress
                        val fraction = p?.takeIf { it.bytesTotal > 0u }
                            ?.let { it.bytesDone.toFloat() / it.bytesTotal.toFloat() }
                        if (fraction != null) {
                            LinearProgressIndicator(
                                progress = { fraction },
                                modifier = Modifier.fillMaxWidth().padding(top = 8.dp),
                            )
                        } else {
                            LinearProgressIndicator(Modifier.fillMaxWidth().padding(top = 8.dp))
                        }
                    }
                }
            },
            colors = ListItemDefaults.colors(containerColor = MaterialTheme.colorScheme.surface),
        )
        if (s == SyncStatus.NeedsPermission) {
            Button(
                onClick = askForNetwork,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
            ) { Text("Allow Local Network Access") }
        }
        Row(
            Modifier.padding(horizontal = 16.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            OutlinedButton(
                onClick = { syncer.syncNow() },
                // By cable, what's sent arrives at once anyway.
                enabled = !cable && s !is SyncStatus.Syncing && s !is SyncStatus.Connecting,
            ) { Text("Sync Now") }
            TextButton(onClick = { forgetting = true }) { Text("Forget") }
        }
        SwitchRow("Sync in the background", background) { syncer.setBackground(it) }
        Explanation(
            if (background) {
                "While music plays, music sent arrives within moments. Otherwise, Kyumus syncs every so often on Wi-Fi."
            } else {
                "Kyumus syncs only while it's open."
            },
        )
        Explanation(
            "Plugged into ${c.name} with a USB cable, Kyumus syncs by cable: faster, and without Wi-Fi. " +
                "The first time, Android asks whether to open Kyumus: make it the default, then OK.",
        )
        val waiting by syncer.waiting.collectAsState()
        val changes by syncer.changes.collectAsState()
        val space by produceState<io.github.kyumus.sync.Syncer.Space?>(null, changes, lastSynced) {
            value = syncer.space()
        }
        val where = syncer.folder.path.substringAfterLast("/0/")
        Explanation(
            space?.let {
                "Music from ${c.name} goes in $where: ${Formatter.formatShortFileSize(context, it.synced)} of it, " +
                    "with ${Formatter.formatShortFileSize(context, it.free)} free on this phone. " +
                    "To make room, remove an album from its menu, here or on ${c.name}."
            } ?: "Music from ${c.name} goes in $where.",
        )
        if (waiting.albums > 0) {
            Explanation(
                "No room for " + (if (waiting.albums == 1) "1 album" else "${waiting.albums} albums") +
                    " (${Formatter.formatShortFileSize(context, waiting.bytes)}) from ${c.name}: " +
                    "they come once there is. Kyumus keeps 256 MB free.",
            )
        }
    }

    model.pairingOffer?.let { uri ->
        val ok = syncer.isPairingCode(uri)
        val name = android.net.Uri.parse(uri).getQueryParameter("n")?.takeIf { it.isNotBlank() } ?: "this computer"
        AlertDialog(
            onDismissRequest = { model.pairingOffer = null },
            title = { Text(if (ok) "Pair with $name?" else "Not a Kyumus Code") },
            text = {
                Text(
                    if (!ok) {
                        "The link isn't a pairing code from Kyumus on a computer, or it's from a newer Kyumus."
                    } else if (c != null) {
                        "This phone syncs with ${c.name} now. Pairing with another computer replaces it."
                    } else {
                        "Only pair with your own computer, showing the code in Kyumus now."
                    },
                )
            },
            confirmButton = {
                if (ok) {
                    TextButton(onClick = { model.pairingOffer = null; pairWith(uri) }) { Text("Pair") }
                }
            },
            dismissButton = { TextButton(onClick = { model.pairingOffer = null }) { Text("Cancel") } },
        )
    }
    if (notACode) {
        AlertDialog(
            onDismissRequest = { notACode = false },
            title = { Text("Not a Kyumus Code") },
            text = { Text("Scan the code that Kyumus shows on your computer, in Preferences, Phones, Pair a Phone.") },
            confirmButton = {
                TextButton(onClick = { notACode = false; startScan() }) { Text("Scan Again") }
            },
            dismissButton = { TextButton(onClick = { notACode = false }) { Text("Cancel") } },
        )
    }
    if (forgetting && c != null) {
        AlertDialog(
            onDismissRequest = { forgetting = false },
            title = { Text("Forget ${c.name}?") },
            text = {
                Text(
                    "This phone stops syncing with it. Music it sent stays here. " +
                        "To sync again, pair again.",
                )
            },
            confirmButton = {
                TextButton(onClick = { forgetting = false; syncer.forget() }) { Text("Forget") }
            },
            dismissButton = { TextButton(onClick = { forgetting = false }) { Text("Cancel") } },
        )
    }
}

private fun statusText(context: android.content.Context, s: SyncStatus, lastSynced: Long, cable: Boolean): String {
    val by = if (cable) " by cable" else ""
    val last = if (lastSynced > 0) {
        "last synced " + DateUtils.getRelativeTimeSpanString(lastSynced, System.currentTimeMillis(), DateUtils.MINUTE_IN_MILLIS)
            .toString().replaceFirstChar { it.lowercase() }
    } else {
        null
    }
    return when (s) {
        SyncStatus.Connecting -> "Connecting$by…"
        is SyncStatus.Syncing -> s.progress?.takeIf { it.filesTotal > 0u }?.let {
            val n = minOf(it.filesDone + 1u, it.filesTotal)
            "Syncing$by · $n of ${it.filesTotal} · " +
                "${Formatter.formatShortFileSize(context, it.bytesDone.toLong())} of " +
                Formatter.formatShortFileSize(context, it.bytesTotal.toLong())
        } ?: "Syncing$by…"
        SyncStatus.UpToDate -> "Connected$by · up to date"
        SyncStatus.NotOnWifi -> "Waiting for Wi-Fi" + (last?.let { " · $it" } ?: "")
        SyncStatus.NeedsPermission -> "Not allowed onto the local network"
        is SyncStatus.Failed -> s.message
        else -> last?.let { "Not connected · $it" } ?: "Not connected"
    }
}
