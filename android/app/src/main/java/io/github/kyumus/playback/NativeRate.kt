package io.github.kyumus.playback

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioDeviceInfo
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioMixerAttributes
import android.os.Build
import androidx.annotation.RequiresApi

/**
 * Runs a USB DAC's output at each track's own rate (Android 14's preferred
 * mixer attributes), so hi-res files are not resampled to 48 kHz.
 *
 * Android still mixes, and on the Honor the bits do not reach the DAC
 * unchanged (see docs/phase-8-report.md), so this is "native rate", never
 * "bit-perfect". It needs MODIFY_AUDIO_SETTINGS; without it Android
 * refuses silently.
 */
internal class NativeRate(context: Context) {
    private val audio = context.getSystemService(AudioManager::class.java)

    /** As ExoPlayer plays: the preference applies to these attributes. */
    private val attrs = AudioAttributes.Builder()
        .setUsage(AudioAttributes.USAGE_MEDIA)
        .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
        .build()

    /** The DAC and the rate its mixer was asked for. */
    private var applied: Pair<AudioDeviceInfo, Int>? = null

    /** The track rate last asked for, to reapply when a DAC arrives. */
    @Volatile private var trackRate = 0

    /**
     * Asks for the DAC's mixer at [rate], or the nearest rate above it that
     * is a whole multiple; returns the mixer rate in use, or 0 with no DAC.
     */
    @Synchronized
    fun prepare(rate: Int): Int {
        trackRate = rate
        if (Build.VERSION.SDK_INT < 34 || rate <= 0) return 0
        val dac = usbOutput() ?: return clear()
        val choice = choose(audio.getSupportedMixerAttributes(dac), rate) ?: return clear()
        val mixerRate = choice.format.sampleRate
        if (applied?.let { it.first.id == dac.id && it.second == mixerRate } == true) return mixerRate
        if (!audio.setPreferredMixerAttributes(attrs, dac, choice)) return clear()
        applied = dac to mixerRate
        return mixerRate
    }

    /** After an output appears or goes: follow the DAC. */
    fun refresh(): Int = prepare(trackRate)

    @Synchronized
    fun clear(): Int {
        val (dac, _) = applied ?: return 0
        if (Build.VERSION.SDK_INT >= 34) runCatching { audio.clearPreferredMixerAttributes(attrs, dac) }
        applied = null
        return 0
    }

    private fun usbOutput(): AudioDeviceInfo? = audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS).firstOrNull {
        it.type == AudioDeviceInfo.TYPE_USB_HEADSET || it.type == AudioDeviceInfo.TYPE_USB_DEVICE
    }

    @RequiresApi(34)
    private fun choose(options: List<AudioMixerAttributes>, rate: Int): AudioMixerAttributes? {
        // Ordinary mixing only: bit-perfect mode has rules of its own (it
        // silences other sounds) and the Honor doesn't offer it anyway.
        val usable = options.filter { it.mixerBehavior == AudioMixerAttributes.MIXER_BEHAVIOR_DEFAULT }
        val rates = usable.map { it.format.sampleRate }.distinct().sorted()
        val pick = rates.firstOrNull { it == rate }
            ?: rates.firstOrNull { it > rate && it % rate == 0 }
            ?: return null
        // The widest format at that rate: 32-bit integer, then float.
        val rank = listOf(AudioFormat.ENCODING_PCM_32BIT, AudioFormat.ENCODING_PCM_FLOAT, AudioFormat.ENCODING_PCM_24BIT_PACKED)
        return usable.filter { it.format.sampleRate == pick }
            .minByOrNull { rank.indexOf(it.format.encoding).let { i -> if (i < 0) rank.size else i } }
    }
}
