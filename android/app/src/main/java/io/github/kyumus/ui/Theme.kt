package io.github.kyumus.ui

import android.graphics.BitmapFactory
import android.os.Build
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.blur
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.unit.dp
import com.materialkolor.DynamicMaterialTheme
import com.materialkolor.PaletteStyle
import com.materialkolor.rememberDynamicColorScheme
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** Used where there are no wallpaper colours (Android 11). */
private val KyumusSeed = Color(0xff3d6fb4)

/**
 * The app's own colours: the wallpaper's (Material You) on Android 12 and
 * later. These are for the library; the cover's colours are for the music
 * (see [CoverTheme]).
 */
@Composable
fun KyumusTheme(content: @Composable () -> Unit) {
    val dark = isSystemInDarkTheme()
    val context = LocalContext.current
    val scheme = if (Build.VERSION.SDK_INT >= 31) {
        if (dark) dynamicDarkColorScheme(context) else dynamicLightColorScheme(context)
    } else {
        rememberDynamicColorScheme(seedColor = KyumusSeed, isDark = dark)
    }
    MaterialTheme(colorScheme = scheme, content = content)
}

/**
 * An album's world: a full Material scheme generated from the cover's
 * accent, so text stays readable on any cover. Colours cross-fade when
 * the album changes. Without an accent, the app's colours stay.
 */
@Composable
fun CoverTheme(accent: Int?, content: @Composable () -> Unit) {
    if (accent == null) {
        content()
        return
    }
    DynamicMaterialTheme(
        seedColor = Color(0xff000000.toInt() or accent),
        isDark = isSystemInDarkTheme(),
        style = PaletteStyle.Content,
        typography = MaterialTheme.typography,
        animate = true,
        content = content,
    )
}

/** The cover, blurred and faint, behind album pages and now playing. */
@Composable
fun CoverBackdrop(coverPath: String?, modifier: Modifier = Modifier) {
    val surface = MaterialTheme.colorScheme.surface
    val dark = isSystemInDarkTheme()
    Box(modifier.fillMaxSize().background(surface)) {
        if (Build.VERSION.SDK_INT >= 31) {
            val image = rememberCoverImage(coverPath)
            if (image != null) {
                Image(
                    image,
                    null,
                    Modifier.fillMaxSize().blur(72.dp).alpha(if (dark) 0.40f else 0.30f),
                    contentScale = ContentScale.Crop,
                )
            }
        } else {
            val tint = MaterialTheme.colorScheme.primaryContainer
            Box(Modifier.fillMaxSize().background(Brush.verticalGradient(listOf(tint.copy(alpha = 0.6f), surface))))
        }
    }
}

@Composable
fun rememberCoverImage(path: String?): ImageBitmap? {
    val image by produceState(path?.let { coverCache.get(it) }, path) {
        if (path != null && value == null) {
            value = withContext(Dispatchers.IO) { BitmapFactory.decodeFile(path) }
                ?.asImageBitmap()
                ?.also { coverCache.put(path, it) }
        }
    }
    return image
}

private val coverCache = android.util.LruCache<String, ImageBitmap>(64)

/** Figures that line up: durations, track numbers, formats. */
val Tabular = TextStyle(fontFeatureSettings = "tnum")
