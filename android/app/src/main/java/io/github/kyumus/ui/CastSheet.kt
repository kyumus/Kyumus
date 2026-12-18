package io.github.kyumus.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.VolumeUp
import androidx.compose.material.icons.rounded.Cast
import androidx.compose.material.icons.rounded.CastConnected
import androidx.compose.material.icons.rounded.Speaker
import androidx.compose.material.icons.rounded.Tv
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Slider
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.mediarouter.media.MediaRouteSelector
import androidx.mediarouter.media.MediaRouter
import com.google.android.gms.cast.framework.CastContext
import kotlin.math.roundToInt

/**
 * The cast button, and its sheet: the TVs and speakers on the network,
 * or, while casting, the TV's volume and Stop casting. Nothing shows
 * without Google Play services.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun CastButton() {
    val context = LocalContext.current
    val selector: MediaRouteSelector = remember {
        runCatching { CastContext.getSharedInstance()?.mergedSelector }.getOrNull()
    } ?: return
    val router = remember { MediaRouter.getInstance(context) }
    var open by remember { mutableStateOf(false) }
    // Bumped by the router's callbacks, so the reads below run again.
    var changes by remember { mutableIntStateOf(0) }

    // Looks for devices actively only while the sheet is open.
    DisposableEffect(open) {
        val callback = object : MediaRouter.Callback() {
            override fun onRouteAdded(r: MediaRouter, route: MediaRouter.RouteInfo) { changes++ }
            override fun onRouteRemoved(r: MediaRouter, route: MediaRouter.RouteInfo) { changes++ }
            override fun onRouteChanged(r: MediaRouter, route: MediaRouter.RouteInfo) { changes++ }
            override fun onRouteVolumeChanged(r: MediaRouter, route: MediaRouter.RouteInfo) { changes++ }
            override fun onRouteSelected(r: MediaRouter, route: MediaRouter.RouteInfo, reason: Int) { changes++ }
            override fun onRouteUnselected(r: MediaRouter, route: MediaRouter.RouteInfo, reason: Int) { changes++ }
        }
        val flags = if (open) MediaRouter.CALLBACK_FLAG_REQUEST_DISCOVERY or MediaRouter.CALLBACK_FLAG_PERFORM_ACTIVE_SCAN else 0
        router.addCallback(selector, callback, flags)
        onDispose { router.removeCallback(callback) }
    }

    val selected = remember(changes) { router.selectedRoute }
    val casting = !selected.isDefault && selected.matchesSelector(selector)
    val connecting = casting && selected.connectionState == MediaRouter.RouteInfo.CONNECTION_STATE_CONNECTING

    IconButton(onClick = { open = true }) {
        if (connecting) {
            CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
        } else {
            Icon(
                if (casting) Icons.Rounded.CastConnected else Icons.Rounded.Cast,
                if (casting) "Casting to ${selected.name}" else "Cast",
            )
        }
    }
    if (!open) return
    ModalBottomSheet(onDismissRequest = { open = false }) {
        Column(Modifier.fillMaxWidth().padding(bottom = 24.dp)) {
            if (casting) {
                Playing(selected, onStop = {
                    router.unselect(MediaRouter.UNSELECT_REASON_STOPPED)
                    open = false
                })
            } else {
                val routes = remember(changes) { router.routes.filter { !it.isDefault && it.isEnabled && it.matchesSelector(selector) } }
                Text("Cast to", Modifier.padding(horizontal = 24.dp, vertical = 8.dp), style = MaterialTheme.typography.titleLarge)
                if (routes.isEmpty()) {
                    Row(
                        Modifier.padding(horizontal = 24.dp, vertical = 16.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(16.dp),
                    ) {
                        CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                        Text(
                            "Looking for TVs and speakers on this network…",
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
                routes.forEach { route ->
                    ListItem(
                        headlineContent = { Text(route.name) },
                        supportingContent = route.description?.takeIf { it.isNotBlank() && it != route.name }?.let { { Text(it) } },
                        leadingContent = { Icon(route.icon(), null) },
                        colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                        modifier = Modifier.clickable {
                            route.select()
                            open = false
                        }.padding(horizontal = 8.dp),
                    )
                }
                Text(
                    "The TV plays the music itself, fetching it from this phone over the home network. " +
                        "Loudness levelling and the equaliser don't apply.",
                    Modifier.padding(horizontal = 24.dp, vertical = 12.dp),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@Composable
private fun Playing(route: MediaRouter.RouteInfo, onStop: () -> Unit) {
    Row(Modifier.padding(horizontal = 24.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        Icon(route.icon(), null)
        Spacer(Modifier.size(16.dp))
        Column(Modifier.weight(1f)) {
            Text("Casting to", style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(route.name, style = MaterialTheme.typography.titleLarge)
        }
    }
    if (route.volumeHandling == MediaRouter.RouteInfo.PLAYBACK_VOLUME_VARIABLE && route.volumeMax > 0) {
        // The slider moves at once; the TV catches up.
        var volume by remember(route.id) { mutableFloatStateOf(route.volume.toFloat()) }
        Row(Modifier.padding(horizontal = 24.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.AutoMirrored.Rounded.VolumeUp, "Volume")
            Spacer(Modifier.size(16.dp))
            Slider(
                value = volume,
                onValueChange = {
                    volume = it
                    route.requestSetVolume(it.roundToInt())
                },
                valueRange = 0f..route.volumeMax.toFloat(),
                modifier = Modifier.weight(1f),
            )
        }
    }
    Spacer(Modifier.height(8.dp))
    FilledTonalButton(onClick = onStop, modifier = Modifier.padding(horizontal = 24.dp)) { Text("Stop Casting") }
}

private fun MediaRouter.RouteInfo.icon() =
    if (deviceType == MediaRouter.RouteInfo.DEVICE_TYPE_TV) Icons.Rounded.Tv else Icons.Rounded.Speaker
