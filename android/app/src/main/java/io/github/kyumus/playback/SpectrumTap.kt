@file:OptIn(UnstableApi::class)

package io.github.kyumus.playback

import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.audio.AudioSink
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.abs

/**
 * A read-only copy of the audio going to Android, mixed to mono, for the
 * spectrum view. It keeps the time of the audio being heard, so the view
 * shows what you hear rather than what was just decoded. Only copies while
 * the view is on screen ([enabled]); the audio passes on untouched.
 */
object SpectrumTap {
    /** About three seconds at 192 kHz. */
    private const val CAPACITY = 1 shl 19

    private val ring = FloatArray(CAPACITY)
    private var written = 0L
    private var endUs = Long.MIN_VALUE
    private var heardUs = Long.MIN_VALUE
    private var heardAtNs = 0L
    private var playing = false

    @Volatile
    var rate = 0
        private set

    @Volatile
    var enabled = false
        set(on) {
            // Stale audio from before would show as a jump.
            if (on && !field) clear()
            field = on
        }

    @Synchronized
    internal fun clear() {
        written = 0
        endUs = Long.MIN_VALUE
    }

    @Synchronized
    internal fun configure(sampleRate: Int) {
        rate = sampleRate
        clear()
    }

    @Synchronized
    internal fun write(mono: FloatArray, frames: Int, startUs: Long) {
        if (rate <= 0) return
        // A gap or a jump: start again rather than splice unrelated audio.
        if (endUs != Long.MIN_VALUE && abs(startUs - endUs) > 20_000) written = 0
        for (i in 0 until frames) ring[((written + i) % CAPACITY).toInt()] = mono[i]
        written += frames
        endUs = startUs + frames * 1_000_000L / rate
    }

    /** The output's position, in the same time as the buffers. */
    @Synchronized
    internal fun heard(positionUs: Long, isPlaying: Boolean) {
        heardUs = positionUs
        heardAtNs = System.nanoTime()
        playing = isPlaying
    }

    /**
     * The [n] samples ending at what is being heard now, as little-endian
     * 32-bit floats (what kyumus-ffi's spectrum takes), or null until
     * enough audio has arrived.
     */
    @Synchronized
    fun window(n: Int): ByteArray? {
        if (rate <= 0 || endUs == Long.MIN_VALUE || heardUs == Long.MIN_VALUE) return null
        val now = heardUs + if (playing) (System.nanoTime() - heardAtNs) / 1000 else 0
        val behind = (endUs - now).coerceAtLeast(0) * rate / 1_000_000L
        val last = written - behind
        val first = last - n
        if (first < 0 || first < written - CAPACITY) return null
        val out = ByteBuffer.allocate(n * 4).order(ByteOrder.LITTLE_ENDIAN)
        for (i in 0 until n) out.putFloat(ring[((first + i) % CAPACITY).toInt()])
        return out.array()
    }
}

/**
 * Wraps Android's audio output to feed [SpectrumTap]. Media3 skips its
 * audio-processor chain in float output, so this is where Kyumus can see
 * the samples. It never changes them.
 */
class TapSink(
    private val sink: AudioSink,
    /** Called with each new format's rate before the output is set up. */
    private val beforeConfigure: (sampleRate: Int) -> Unit = {},
) : AudioSink by sink {
    private var encoding = C.ENCODING_INVALID
    private var channels = 0
    private var playing = false
    private var mono = FloatArray(0)

    /**
     * Media3 hands the same buffer again until the output has taken all of
     * it; only a buffer after a fully taken one is new audio.
     */
    private var fresh = true

    override fun configure(inputFormat: Format, specifiedBufferSize: Int, outputChannels: IntArray?) {
        beforeConfigure(inputFormat.sampleRate)
        sink.configure(inputFormat, specifiedBufferSize, outputChannels)
        encoding = inputFormat.pcmEncoding
        channels = inputFormat.channelCount
        SpectrumTap.configure(inputFormat.sampleRate)
        fresh = true
    }

    override fun handleBuffer(buffer: ByteBuffer, presentationTimeUs: Long, encodedAccessUnitCount: Int): Boolean {
        val tap = SpectrumTap.enabled
        if (tap && fresh) copy(buffer, presentationTimeUs)
        val taken = sink.handleBuffer(buffer, presentationTimeUs, encodedAccessUnitCount)
        fresh = taken
        if (tap) {
            val at = sink.getCurrentPositionUs(false)
            if (at != AudioSink.CURRENT_POSITION_NOT_SET) SpectrumTap.heard(at, playing)
        }
        return taken
    }

    override fun play() {
        sink.play()
        playing = true
    }

    override fun pause() {
        sink.pause()
        playing = false
    }

    override fun flush() {
        sink.flush()
        fresh = true
        SpectrumTap.clear()
    }

    private fun copy(buffer: ByteBuffer, startUs: Long) {
        val width = when (encoding) {
            C.ENCODING_PCM_16BIT -> 2
            C.ENCODING_PCM_24BIT -> 3
            C.ENCODING_PCM_32BIT, C.ENCODING_PCM_FLOAT -> 4
            else -> return
        }
        if (channels <= 0) return
        val b = buffer.duplicate().order(ByteOrder.LITTLE_ENDIAN)
        val frames = b.remaining() / (width * channels)
        if (frames == 0) return
        if (mono.size < frames) mono = FloatArray(frames)
        val scale = 1f / channels
        var p = b.position()
        for (f in 0 until frames) {
            var sum = 0f
            for (c in 0 until channels) {
                sum += when (encoding) {
                    C.ENCODING_PCM_16BIT -> b.getShort(p) / 32_768f
                    C.ENCODING_PCM_24BIT -> {
                        val v = (b.get(p).toInt() and 0xff) or ((b.get(p + 1).toInt() and 0xff) shl 8) or
                            (b.get(p + 2).toInt() shl 16)
                        v / 8_388_608f
                    }
                    C.ENCODING_PCM_32BIT -> b.getInt(p) / 2_147_483_648f
                    else -> b.getFloat(p)
                }
                p += width
            }
            mono[f] = sum * scale
        }
        SpectrumTap.write(mono, frames, startUs)
    }
}
