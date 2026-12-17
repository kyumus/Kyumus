@file:OptIn(UnstableApi::class)

package io.github.kyumus.playback

import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.audio.AudioSink
import uniffi.kyumus_ffi.AnalogCharacter
import uniffi.kyumus_ffi.AnalogSettings
import uniffi.kyumus_ffi.AudioEffects
import uniffi.kyumus_ffi.EqSettings
import uniffi.kyumus_ffi.eqPresetName
import java.nio.ByteBuffer
import kotlin.math.roundToInt

/**
 * Analog character, then the equalizer, on the audio on its way to Android:
 * the desktop's processing (kyumus-dsp), in the desktop's order, after
 * loudness levelling. Off, the audio passes untouched and Rust is never
 * called.
 */
class EffectsSink(private val sink: AudioSink) : AudioSink by sink {
    private val effects = AudioEffects()
    private var eq: EqSettings? = null
    private var analog: AnalogSettings? = null
    private var encoding = C.ENCODING_INVALID
    private var channels = 0
    private var rate = 0
    private var scratch = ByteArray(0)

    /** As in [TapSink]: a buffer handed again is not processed again. */
    private var fresh = true

    override fun configure(inputFormat: Format, specifiedBufferSize: Int, outputChannels: IntArray?) {
        encoding = inputFormat.pcmEncoding
        channels = inputFormat.channelCount
        rate = inputFormat.sampleRate
        sink.configure(inputFormat, specifiedBufferSize, outputChannels)
        fresh = true
    }

    /** Takes up changed settings; true if either is on. */
    private fun follow(): Boolean {
        val e = PlaybackSettings.equalizer.value
        val a = PlaybackSettings.analog.value
        if (e != eq || a != analog) {
            if (e != eq) effects.setEqualizer(e)
            if (a != analog) effects.setAnalog(a)
            eq = e
            analog = a
            Output.update { it.copy(effects = describe(e, a)) }
        }
        return e.enabled || a.enabled
    }

    override fun handleBuffer(buffer: ByteBuffer, presentationTimeUs: Long, encodedAccessUnitCount: Int): Boolean {
        val on = follow()
        val float = encoding == C.ENCODING_PCM_FLOAT
        if (on && fresh && (float || encoding == C.ENCODING_PCM_16BIT) && !buffer.isReadOnly && channels > 0) {
            process(buffer, float)
        }
        val taken = sink.handleBuffer(buffer, presentationTimeUs, encodedAccessUnitCount)
        fresh = taken
        return taken
    }

    private fun process(buffer: ByteBuffer, float: Boolean) {
        val n = buffer.remaining()
        if (n == 0) return
        if (scratch.size != n) scratch = ByteArray(n)
        val b = buffer.duplicate()
        b.get(scratch)
        val out = effects.process(scratch, float, channels.toUInt(), rate.toUInt())
        val w = buffer.duplicate()
        w.put(out, 0, minOf(out.size, n))
    }

    override fun flush() {
        sink.flush()
        effects.flush()
        fresh = true
    }
}

/** The signal path's steps for what is on. */
private fun describe(e: EqSettings, a: AnalogSettings): List<Pair<String, String>> = listOfNotNull(
    a.takeIf { it.enabled }?.let {
        val name = when (it.character) {
            AnalogCharacter.TAPE -> "Tape"
            AnalogCharacter.VINYL -> "Vinyl"
            AnalogCharacter.TUBE -> "Tube"
        }
        "Analogue character" to "$name, drive ${(it.drive * 100).roundToInt()}%"
    },
    e.takeIf { it.enabled }?.let { "Equaliser" to eqPresetName(it.preset) },
)
