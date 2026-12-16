package io.github.kyumus.ui

import android.graphics.Bitmap
import android.graphics.Matrix
import android.graphics.Paint
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.clipPath
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.kyumus.playback.SpectrumTap
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import uniffi.kyumus_ffi.spectrumColumns
import uniffi.kyumus_ffi.spectrumFftLen
import kotlin.math.ln
import kotlin.math.min
import kotlin.math.roundToInt

// As on the desktop (kyumus-gtk's spectrum_ui.rs).
private const val COLS = 480
private const val ROWS = 320
private const val ROWS_PER_SEC = 40.0
private const val FLOOR_DB = -96f
private const val TOP_DB = -12f
private const val F_MIN = 20f
private val MARKS = listOf(
    50f to "50", 100f to "100", 200f to "200", 500f to "500", 1000f to "1k",
    2000f to "2k", 5000f to "5k", 10_000f to "10k", 20_000f to "20k",
)

/**
 * The waterfall image, kept falling (one row per moment, frequency across,
 * newest at the top); the sideways layout turns it when drawing.
 */
private class Waterfall {
    val pixels = IntArray(COLS * ROWS)
    val bitmap: Bitmap = Bitmap.createBitmap(COLS, ROWS, Bitmap.Config.ARGB_8888)
    var fMax = 20_000f

    fun push(levels: List<Float>, rows: Int, tint: Int, hot: Int) {
        System.arraycopy(pixels, 0, pixels, rows * COLS, (ROWS - rows) * COLS)
        val row = IntArray(COLS) { pixel(levels[it], tint, hot) }
        for (r in 0 until rows) System.arraycopy(row, 0, pixels, r * COLS, COLS)
        bitmap.setPixels(pixels, 0, COLS, 0, 0, COLS, ROWS)
    }
}

/**
 * Loudness as the cover's colour: quiet is transparent, so the backdrop
 * shows; the lower half fades the colour in, the upper half heats it
 * towards the text colour.
 */
private fun pixel(db: Float, tint: Int, hot: Int): Int {
    val t = ((db - FLOOR_DB) / (TOP_DB - FLOOR_DB)).coerceIn(0f, 1f)
    var alpha = if (t < 0.5f) t * 2f else 1f
    val heat = if (t < 0.5f) 0f else (t - 0.5f) * 2f * 0.85f
    alpha = alpha * alpha * (3f - 2f * alpha)
    fun mix(shift: Int): Int {
        val a = (tint shr shift) and 0xff
        val b = (hot shr shift) and 0xff
        return (a + (b - a) * heat).roundToInt()
    }
    return ((alpha * 255f).roundToInt() shl 24) or (mix(16) shl 16) or (mix(8) shl 8) or mix(0)
}

/** Where [f] falls between 20 Hz and the top frequency, from 0 to 1. */
private fun logPos(f: Float, fMax: Float) = ln(f / F_MIN) / ln(fMax / F_MIN)

@Composable
fun SpectrumView(playing: Boolean, modifier: Modifier = Modifier) {
    val tint = MaterialTheme.colorScheme.primary.toArgb()
    val hot = MaterialTheme.colorScheme.onSurface.toArgb()
    val line = MaterialTheme.colorScheme.onSurface
    val waterfall = remember { Waterfall() }
    var falling by remember { mutableStateOf(false) }
    var frame by remember { mutableIntStateOf(0) }
    val measurer = rememberTextMeasurer()
    val labelStyle = TextStyle(fontSize = 11.sp, color = line.copy(alpha = 0.6f)).merge(Tabular)

    // Only while on screen: copy audio and run the clock.
    DisposableEffect(Unit) {
        SpectrumTap.enabled = true
        onDispose { SpectrumTap.enabled = false }
    }
    LaunchedEffect(playing, tint, hot) {
        if (!playing) return@LaunchedEffect // Paused: hold the picture still.
        var last = 0L
        var due = 0.0
        while (true) {
            withFrameNanos { now ->
                if (last != 0L) due += (now - last) / 1e9 * ROWS_PER_SEC
                last = now
            }
            val rows = due.toInt()
            if (rows == 0) continue
            due -= rows
            val rate = SpectrumTap.rate
            if (rate <= 0) continue
            val pcm = SpectrumTap.window(spectrumFftLen(rate.toUInt()).toInt()) ?: continue
            val fMax = min(20_000f, rate / 2f)
            val levels = withContext(Dispatchers.Default) {
                spectrumColumns(pcm, rate.toUInt(), COLS.toUInt(), fMax)
            }
            waterfall.fMax = fMax
            waterfall.push(levels, min(rows, ROWS), tint, hot)
            frame++
        }
    }

    val paint = remember { Paint(Paint.FILTER_BITMAP_FLAG) }
    val matrix = remember { Matrix() }
    Canvas(
        modifier
            .clickable(interactionSource = remember { MutableInteractionSource() }, indication = null) { falling = !falling }
            .semantics { contentDescription = "Spectrum of what is playing" },
    ) {
        frame // Redraw when a row arrives.
        val fMax = waterfall.fMax
        val marks = MARKS.filter { it.first <= fMax }
        val radius = CornerRadius(8.dp.toPx())
        if (falling) {
            // Frequency across, newest at the top; labels below.
            val axis = 22.dp.toPx()
            val gw = size.width
            val gh = (size.height - axis).coerceAtLeast(1f)
            clipPath(Path().apply { addRoundRect(androidx.compose.ui.geometry.RoundRect(0f, 0f, gw, gh, radius)) }) {
                drawRect(line.copy(alpha = 0.04f), size = Size(gw, gh))
                matrix.setScale(gw / COLS, gh / ROWS)
                drawIntoCanvas { it.nativeCanvas.drawBitmap(waterfall.bitmap, matrix, paint) }
                for ((f, _) in marks) {
                    val x = logPos(f, fMax) * gw
                    drawLine(line.copy(alpha = 0.12f), Offset(x, 0f), Offset(x, gh), 1f)
                }
            }
            for ((f, label) in marks) {
                val m = measurer.measure(label, labelStyle)
                val x = (logPos(f, fMax) * gw - m.size.width / 2).coerceIn(0f, gw - m.size.width)
                drawText(m, topLeft = Offset(x, gh + 4.dp.toPx()))
            }
        } else {
            // Frequency up, time across: newest at the right edge; labels left.
            val axis = 34.dp.toPx()
            val gw = (size.width - axis).coerceAtLeast(1f)
            val gh = size.height
            translate(left = axis) {
                clipPath(Path().apply { addRoundRect(androidx.compose.ui.geometry.RoundRect(0f, 0f, gw, gh, radius)) }) {
                    drawRect(line.copy(alpha = 0.04f), size = Size(gw, gh))
                    // Image columns (frequency) go up from the bottom; its
                    // rows (newest first) go left from the right edge.
                    matrix.setValues(floatArrayOf(0f, -gw / ROWS, gw, -gh / COLS, 0f, gh, 0f, 0f, 1f))
                    drawIntoCanvas { it.nativeCanvas.drawBitmap(waterfall.bitmap, matrix, paint) }
                    for ((f, _) in marks) {
                        val y = gh - logPos(f, fMax) * gh
                        drawLine(line.copy(alpha = 0.12f), Offset(0f, y), Offset(gw, y), 1f)
                    }
                }
            }
            for ((f, label) in marks) {
                val m = measurer.measure(label, labelStyle)
                val y = (gh - logPos(f, fMax) * gh - m.size.height / 2).coerceIn(0f, gh - m.size.height)
                drawText(m, topLeft = Offset(axis - 6.dp.toPx() - m.size.width, y))
            }
        }
    }
}
