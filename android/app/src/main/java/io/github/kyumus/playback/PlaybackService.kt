@file:OptIn(UnstableApi::class)

package io.github.kyumus.playback

import android.content.Context
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.DefaultRenderersFactory
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.Renderer
import androidx.media3.exoplayer.analytics.AnalyticsListener
import androidx.media3.exoplayer.audio.AudioRendererEventListener
import androidx.media3.exoplayer.audio.AudioSink
import androidx.media3.exoplayer.audio.DefaultAudioSink
import androidx.media3.exoplayer.mediacodec.MediaCodecSelector
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory
import androidx.media3.extractor.DefaultExtractorsFactory
import androidx.media3.extractor.ExtractorsFactory
import androidx.media3.session.MediaSession
import androidx.media3.session.MediaSessionService
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update

/** What the audio goes through after Kyumus: shown as the signal path. */
data class OutputInfo(
    /** The decoder Media3 chose, e.g. "symphonia-flac". */
    val decoder: String? = null,
    /** The rate Kyumus hands to Android; 0 before anything plays. */
    val sampleRate: Int = 0,
    val float: Boolean = false,
    /** The rate Android's mixer runs at for this output. */
    val mixerRate: Int = 0,
    /** Where Android sends it: "Speaker", "Bluetooth: WH-1000XM5" … */
    val device: String? = null,
)

/** Shared between the service and the screens (one process). */
object Output {
    private val mutable = MutableStateFlow(OutputInfo())
    val state: StateFlow<OutputInfo> = mutable
    internal fun update(f: (OutputInfo) -> OutputInfo) = mutable.update(f)
}

/**
 * Plays the queue in the background, with the notification, lock screen,
 * headset buttons and (later) Android Auto all driving one MediaSession.
 */
class PlaybackService : MediaSessionService() {
    private var session: MediaSession? = null
    private lateinit var audio: AudioManager

    private val devices = object : AudioDeviceCallback() {
        override fun onAudioDevicesAdded(added: Array<out AudioDeviceInfo>) = refreshDevice()
        override fun onAudioDevicesRemoved(removed: Array<out AudioDeviceInfo>) = refreshDevice()
    }

    override fun onCreate() {
        super.onCreate()
        audio = getSystemService(AudioManager::class.java)
        val player = buildPlayer(this)
        player.addAnalyticsListener(object : AnalyticsListener {
            override fun onAudioDecoderInitialized(t: AnalyticsListener.EventTime, name: String, a: Long, b: Long) =
                Output.update { it.copy(decoder = name) }

            override fun onAudioTrackInitialized(t: AnalyticsListener.EventTime, c: AudioSink.AudioTrackConfig) {
                Output.update { it.copy(sampleRate = c.sampleRate, float = c.encoding == C.ENCODING_PCM_FLOAT) }
                refreshDevice()
            }
        })
        session = MediaSession.Builder(this, player)
            .setCallback(object : MediaSession.Callback {
                // Items arrive from the screens without their file URI
                // (controllers never send one), so take it from the request.
                override fun onAddMediaItems(
                    s: MediaSession,
                    c: MediaSession.ControllerInfo,
                    items: MutableList<MediaItem>,
                ): ListenableFuture<MutableList<MediaItem>> = Futures.immediateFuture(
                    items.map { it.buildUpon().setUri(it.requestMetadata.mediaUri).build() }.toMutableList(),
                )
            })
            .build()
        audio.registerAudioDeviceCallback(devices, Handler(Looper.getMainLooper()))
        refreshDevice()
    }

    override fun onGetSession(controller: MediaSession.ControllerInfo) = session

    override fun onDestroy() {
        audio.unregisterAudioDeviceCallback(devices)
        session?.run {
            player.release()
            release()
        }
        session = null
        super.onDestroy()
    }

    private fun refreshDevice() {
        val mixer = audio.getProperty(AudioManager.PROPERTY_OUTPUT_SAMPLE_RATE)?.toIntOrNull() ?: 0
        val device = if (Build.VERSION.SDK_INT >= 33) {
            val attrs = android.media.AudioAttributes.Builder()
                .setUsage(android.media.AudioAttributes.USAGE_MEDIA).build()
            audio.getAudioDevicesForAttributes(attrs).firstOrNull()?.let(::deviceName)
        } else {
            null
        }
        Output.update { it.copy(mixerRate = mixer, device = device) }
    }
}

private fun deviceName(d: AudioDeviceInfo): String {
    val product = d.productName?.toString()?.takeIf { it.isNotBlank() && it != Build.MODEL }
    return when (d.type) {
        AudioDeviceInfo.TYPE_BUILTIN_SPEAKER, AudioDeviceInfo.TYPE_BUILTIN_SPEAKER_SAFE -> "Speaker"
        AudioDeviceInfo.TYPE_BUILTIN_EARPIECE -> "Earpiece"
        AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_WIRED_HEADSET -> "Headphones"
        AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, AudioDeviceInfo.TYPE_BLE_HEADSET, AudioDeviceInfo.TYPE_BLE_SPEAKER ->
            listOfNotNull("Bluetooth", product).joinToString(": ")
        AudioDeviceInfo.TYPE_USB_DEVICE, AudioDeviceInfo.TYPE_USB_HEADSET ->
            listOfNotNull("USB", product).joinToString(": ")
        else -> product ?: "Android output"
    }
}

/**
 * ExoPlayer with Kyumus's own pieces: Symphonia first for FLAC and ALAC,
 * the AIFF reader Media3 lacks, and 32-bit float output so nothing is cut
 * to 16 bits on the way to Android's mixer.
 */
private fun buildPlayer(context: Context): ExoPlayer {
    val renderers = object : DefaultRenderersFactory(context) {
        override fun buildAudioSink(
            context: Context,
            enableFloatOutput: Boolean,
            enableAudioTrackPlaybackParams: Boolean,
        ): AudioSink = TapSink(DefaultAudioSink.Builder(context).setEnableFloatOutput(true).build())

        override fun buildAudioRenderers(
            context: Context,
            extensionRendererMode: Int,
            mediaCodecSelector: MediaCodecSelector,
            enableDecoderFallback: Boolean,
            audioSink: AudioSink,
            eventHandler: Handler,
            eventListener: AudioRendererEventListener,
            out: ArrayList<Renderer>,
        ) {
            super.buildAudioRenderers(
                context, extensionRendererMode, mediaCodecSelector, enableDecoderFallback,
                audioSink, eventHandler, eventListener, out,
            )
            out.add(0, SymphoniaAudioRenderer(eventHandler, eventListener, audioSink))
        }
    }
    val extractors = ExtractorsFactory { arrayOf(AiffExtractor(), *DefaultExtractorsFactory().createExtractors()) }
    return ExoPlayer.Builder(context, renderers)
        .setMediaSourceFactory(DefaultMediaSourceFactory(context, extractors))
        .setAudioAttributes(
            AudioAttributes.Builder().setUsage(C.USAGE_MEDIA).setContentType(C.AUDIO_CONTENT_TYPE_MUSIC).build(),
            true,
        )
        .setHandleAudioBecomingNoisy(true)
        .setWakeMode(C.WAKE_MODE_LOCAL)
        .build()
}
