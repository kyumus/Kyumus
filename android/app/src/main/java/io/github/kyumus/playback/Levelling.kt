@file:OptIn(UnstableApi::class)

package io.github.kyumus.playback

import android.content.Context
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.Metadata
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.audio.AudioSink
import androidx.media3.extractor.metadata.id3.InternalFrame
import androidx.media3.extractor.metadata.id3.TextInformationFrame
import androidx.media3.extractor.metadata.vorbis.VorbisComment
import kotlinx.coroutines.flow.MutableStateFlow
import uniffi.kyumus_ffi.AnalogSettings
import uniffi.kyumus_ffi.EqSettings
import uniffi.kyumus_ffi.analogFromJson
import uniffi.kyumus_ffi.analogToJson
import uniffi.kyumus_ffi.eqFromJson
import uniffi.kyumus_ffi.eqToJson
import kotlinx.coroutines.flow.StateFlow
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.abs
import kotlin.math.min
import kotlin.math.pow

/** Loudness levelling from ReplayGain tags, as on the desktop: opt-in. */
enum class Levelling(val label: String, val detail: String) {
    Off("Off", "Every track plays as it was mastered"),
    Track("By track", "Each track at the same loudness, for mixed playlists and shuffle"),
    Album("By album", "Each album at the same loudness, keeping its quiet and loud tracks as they are"),
}

/**
 * Playback settings, shared by the screens and the service (one process).
 * The equalizer and analog character are kept in the desktop's own JSON.
 */
object PlaybackSettings {
    private const val PREFS = "playback"
    private const val LEVELLING = "levelling"
    private const val EQUALIZER = "equalizer"
    private const val ANALOG = "analog"

    private val levellingState = MutableStateFlow(Levelling.Off)
    val levelling: StateFlow<Levelling> = levellingState

    private val equalizerState = MutableStateFlow(eqFromJson(""))
    val equalizer: StateFlow<EqSettings> = equalizerState

    private val analogState = MutableStateFlow(analogFromJson(""))
    val analog: StateFlow<AnalogSettings> = analogState

    private var context: Context? = null

    private fun prefs() = context?.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    fun load(context: Context) {
        this.context = context.applicationContext
        val p = prefs() ?: return
        val saved = p.getString(LEVELLING, null)
        levellingState.value = Levelling.entries.firstOrNull { it.name == saved } ?: Levelling.Off
        equalizerState.value = eqFromJson(p.getString(EQUALIZER, null).orEmpty())
        analogState.value = analogFromJson(p.getString(ANALOG, null).orEmpty())
    }

    fun setLevelling(l: Levelling) {
        levellingState.value = l
        prefs()?.edit()?.putString(LEVELLING, l.name)?.apply()
    }

    fun setEqualizer(s: EqSettings) {
        equalizerState.value = s
        prefs()?.edit()?.putString(EQUALIZER, eqToJson(s))?.apply()
    }

    fun setAnalog(s: AnalogSettings) {
        analogState.value = s
        prefs()?.edit()?.putString(ANALOG, analogToJson(s))?.apply()
    }
}

/**
 * A track's ReplayGain tags, as Media3 hands them over in the format's
 * metadata: Vorbis comments (FLAC, Ogg), ID3 TXXX frames (MP3) and iTunes
 * freeform atoms (MP4, ALAC).
 */
data class ReplayGain(val trackGain: Double?, val trackPeak: Double?, val albumGain: Double?, val albumPeak: Double?) {
    /**
     * The gain for [mode] as a factor, and how the signal path describes it.
     * By album falls back to the track's values, as GStreamer's rgvolume
     * does. The peak caps the gain so the levelled audio never clips: the
     * desktop uses a soft limiter instead, which Android has no stage for.
     */
    fun apply(mode: Levelling): Pair<Float, String> {
        if (mode == Levelling.Off) return 1f to ""
        val album = mode == Levelling.Album && albumGain != null
        val gain = (if (album) albumGain else trackGain) ?: return 1f to "No ReplayGain tags, so unchanged"
        val peak = if (album) albumPeak ?: trackPeak else trackPeak
        var factor = 10.0.pow(gain / 20)
        var limited = false
        if (peak != null && peak > 0 && factor * peak > 1) {
            factor = 1 / peak
            limited = true
        }
        val db = 20 * kotlin.math.log10(factor)
        val text = buildString {
            append(if (album) "Album" else "Track")
            append(" gain ")
            append(formatDb(db))
            if (limited) append(", held back from ${formatDb(gain)} so it doesn't clip")
        }
        return factor.toFloat() to text
    }

    companion object {
        fun from(metadata: Metadata?): ReplayGain {
            val tags = mutableMapOf<String, String>()
            for (i in 0 until (metadata?.length() ?: 0)) {
                when (val e = metadata!!.get(i)) {
                    is VorbisComment -> tags[e.key.uppercase()] = e.value
                    is TextInformationFrame -> if (e.id == "TXXX") e.description?.let { tags[it.uppercase()] = e.values.firstOrNull().orEmpty() }
                    is InternalFrame -> tags[e.description.uppercase()] = e.text
                }
            }
            fun number(key: String) = tags[key]?.trim()?.removeSuffix("dB")?.removeSuffix("DB")?.trim()?.toDoubleOrNull()
            return ReplayGain(
                number("REPLAYGAIN_TRACK_GAIN"),
                number("REPLAYGAIN_TRACK_PEAK"),
                number("REPLAYGAIN_ALBUM_GAIN"),
                number("REPLAYGAIN_ALBUM_PEAK"),
            )
        }
    }
}

/** "−6.52 dB", with a true minus sign, as the desktop shows it. */
fun formatDb(db: Double, decimals: Int = 2): String = (if (db < 0) "−" else "+") + "%.${decimals}f dB".format(abs(db))

/**
 * Applies loudness levelling to the audio on its way to Android. The gain
 * comes with each track's format, which reaches the output exactly where
 * that track's audio starts, so it changes at the right sample and gapless
 * playback stays gapless.
 */
class LevelSink(private val sink: AudioSink) : AudioSink by sink {
    private var tags = ReplayGain(null, null, null, null)
    private var encoding = C.ENCODING_INVALID
    private var factor = 1f
    private var mode = Levelling.Off

    /** As in [TapSink]: a buffer handed again is not scaled again. */
    private var fresh = true

    override fun configure(inputFormat: Format, specifiedBufferSize: Int, outputChannels: IntArray?) {
        tags = ReplayGain.from(inputFormat.metadata)
        encoding = inputFormat.pcmEncoding
        update(PlaybackSettings.levelling.value)
        sink.configure(inputFormat, specifiedBufferSize, outputChannels)
        fresh = true
    }

    private fun update(m: Levelling) {
        mode = m
        val (f, text) = tags.apply(m)
        factor = f
        val db = if (f == 1f) null else 20 * kotlin.math.log10(f.toDouble())
        Output.update { it.copy(levelling = text.takeIf { m != Levelling.Off }, levelledDb = db) }
    }

    override fun handleBuffer(buffer: ByteBuffer, presentationTimeUs: Long, encodedAccessUnitCount: Int): Boolean {
        // A change of setting applies from the next buffer.
        val wanted = PlaybackSettings.levelling.value
        if (wanted != mode) update(wanted)
        if (fresh && factor != 1f && !buffer.isReadOnly) scale(buffer)
        val taken = sink.handleBuffer(buffer, presentationTimeUs, encodedAccessUnitCount)
        fresh = taken
        return taken
    }

    override fun flush() {
        sink.flush()
        fresh = true
    }

    private fun scale(buffer: ByteBuffer) {
        val b = buffer.duplicate().order(ByteOrder.nativeOrder())
        when (encoding) {
            C.ENCODING_PCM_FLOAT -> {
                var p = b.position()
                while (p + 4 <= b.limit()) {
                    b.putFloat(p, b.getFloat(p) * factor)
                    p += 4
                }
            }
            C.ENCODING_PCM_16BIT -> {
                var p = b.position()
                while (p + 2 <= b.limit()) {
                    val v = b.getShort(p) * factor
                    b.putShort(p, min(32_767f, maxOf(-32_768f, v)).toInt().toShort())
                    p += 2
                }
            }
            // Other encodings pass unchanged; Kyumus's own decoder gives
            // float and Android's decoders give 16-bit.
            else -> {}
        }
    }
}
