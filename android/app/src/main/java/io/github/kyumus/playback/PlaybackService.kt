@file:OptIn(UnstableApi::class)

package io.github.kyumus.playback

import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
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
import androidx.media3.common.Player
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
import androidx.media3.cast.Cast
import androidx.media3.cast.CastPlayer
import androidx.media3.cast.RemoteCastPlayer
import com.google.android.gms.cast.framework.CastSession
import com.google.android.gms.cast.framework.SessionManagerListener
import androidx.media3.session.LibraryResult
import androidx.media3.session.MediaConstants
import androidx.media3.session.MediaLibraryService
import androidx.media3.session.MediaLibraryService.LibraryParams
import androidx.media3.session.MediaLibraryService.MediaLibrarySession
import androidx.media3.session.SessionError
import com.google.common.collect.ImmutableList
import com.google.common.util.concurrent.MoreExecutors
import java.util.concurrent.Executors
import android.os.Bundle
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
    /** Whether a USB DAC's mixer follows the track's rate (Android 14+). */
    val nativeRate: Boolean = false,
    /** Loudness levelling's effect on this track; null when it is off. */
    val levelling: String? = null,
    /** The gain levelling applies, in dB; null when it changes nothing. */
    val levelledDb: Double? = null,
    /** Analog character and the equalizer, as signal path steps, when on. */
    val effects: List<Pair<String, String>> = emptyList(),
    /** Where Android sends it: "Speaker", "Bluetooth: WH-1000XM5" … */
    val device: String? = null,
    /** The TV (or speaker) being cast to; then it decodes, not Kyumus. */
    val castTo: String? = null,
)

/**
 * Lyrics just found for a track (its file path), so a TV being cast to
 * gets them at once rather than at the track's next start.
 */
object LyricsFound {
    val paths = kotlinx.coroutines.flow.MutableSharedFlow<String>(extraBufferCapacity = 8)
}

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
class PlaybackService : MediaLibraryService() {
    private var session: MediaLibrarySession? = null

    /** The library as Android Auto browses it; read off the main thread. */
    private val car by lazy { CarLibrary(this) { (application as io.github.kyumus.KyumusApp).library } }
    private val reads = MoreExecutors.listeningDecorator(Executors.newSingleThreadExecutor())
    private lateinit var audio: AudioManager
    private lateinit var native: NativeRate
    private lateinit var store: QueueStore
    private val main = Handler(Looper.getMainLooper())

    /** Saves the place every few seconds while playing. */
    private val keepPlace = object : Runnable {
        override fun run() {
            session?.player?.let { if (it.isPlaying && Output.state.value.castTo == null) store.save(it) }
            main.postDelayed(this, 5_000)
        }
    }

    private val plays = PlayCounter(
        { (application as io.github.kyumus.KyumusApp).library },
        // Plays go back to the computer soon after.
        { (application as io.github.kyumus.KyumusApp).syncer.soon() },
    )

    /** Counts plays, checking once a second while playing. */
    private val countPlays = object : Runnable {
        override fun run() {
            session?.player?.let { if (it.isPlaying) plays.check(it) }
            main.postDelayed(this, 1_000)
        }
    }

    private val devices = object : AudioDeviceCallback() {
        override fun onAudioDevicesAdded(added: Array<out AudioDeviceInfo>) = followDac()
        override fun onAudioDevicesRemoved(removed: Array<out AudioDeviceInfo>) = followDac()
    }

    override fun onCreate() {
        super.onCreate()
        audio = getSystemService(AudioManager::class.java)
        native = NativeRate(this)
        val local = buildPlayer(this) { rate -> Output.update { it.copy(nativeRate = native.prepare(rate) > 0) } }
        // Casting hands the queue to the TV and back; without Google Play
        // services, playback simply stays on the phone.
        val player: Player = runCatching {
            Cast.getSingletonInstance(this).run {
                if (needsInitialization()) initialize()
                addSessionManagerListener(casting)
            }
            CastPlayer.Builder(this)
                .setLocalPlayer(local)
                .setRemotePlayer(RemoteCastPlayer.Builder(this).setMediaItemConverter(castItems).build())
                .setTransferCallback(KeepQueue())
                .build()
        }.getOrElse { local }
        store = QueueStore(this)
        // Carry on where you left off: the queue, paused at its place.
        store.load()?.let { q ->
            player.setMediaItems(q.items.map(::playable), q.index, q.positionMs)
            player.shuffleModeEnabled = q.shuffle
            player.repeatMode = q.repeat
            player.prepare()
        }
        player.addListener(object : Player.Listener {
            override fun onEvents(p: Player, events: Player.Events) {
                if (events.containsAny(
                        Player.EVENT_TIMELINE_CHANGED,
                        Player.EVENT_MEDIA_ITEM_TRANSITION,
                        Player.EVENT_IS_PLAYING_CHANGED,
                        Player.EVENT_POSITION_DISCONTINUITY,
                        Player.EVENT_SHUFFLE_MODE_ENABLED_CHANGED,
                        Player.EVENT_REPEAT_MODE_CHANGED,
                    )
                ) {
                    // The TV knows only the tracks near the one playing; the
                    // phone's own queue (saved before casting) is the one to keep.
                    if (Output.state.value.castTo == null) store.save(p)
                }
                if (events.contains(Player.EVENT_MEDIA_ITEM_TRANSITION)) plays.check(p)
            }
        })
        main.postDelayed(keepPlace, 5_000)
        main.postDelayed(countPlays, 1_000)
        local.addAnalyticsListener(object : AnalyticsListener {
            override fun onAudioDecoderInitialized(t: AnalyticsListener.EventTime, name: String, a: Long, b: Long) =
                Output.update { it.copy(decoder = name) }

            override fun onAudioTrackInitialized(t: AnalyticsListener.EventTime, c: AudioSink.AudioTrackConfig) {
                Output.update { it.copy(sampleRate = c.sampleRate, float = c.encoding == C.ENCODING_PCM_FLOAT) }
                refreshDevice()
            }
        })
        session = MediaLibrarySession.Builder(this, player, Callback()).build()
        audio.registerAudioDeviceCallback(devices, Handler(Looper.getMainLooper()))
        refreshDevice()
        // Kyumus stays running while it plays: sync meanwhile.
        (application as io.github.kyumus.KyumusApp).syncer.playing(true)
        // Lyrics found on the phone while casting: to the TV straight away.
        scope.launch {
            LyricsFound.paths.collect { path ->
                if (Output.state.value.castTo == null) return@collect
                val url = castServer.url(java.io.File(path)) ?: return@collect
                val item = castItems.original(url) ?: return@collect
                reads.execute {
                    val reply = trackForTv(url, item)
                    main.post { runCatching { Cast.getSingletonInstance(this@PlaybackService).currentCastSession?.sendMessage(KyumusCastOptions.NAMESPACE, reply) } }
                }
            }
        }
        // Music removed (on the phone, or by the computer): out of the queue.
        scope.launch {
            (application as io.github.kyumus.KyumusApp).syncer.arrived.collect { session?.player?.let(::dropMissing) }
        }
    }

    private val scope = kotlinx.coroutines.MainScope()

    /** Takes out of the queue the items whose files are gone. */
    private fun dropMissing(player: Player) {
        for (i in player.mediaItemCount - 1 downTo 0) {
            val path = player.getMediaItemAt(i).localConfiguration?.uri?.path ?: continue
            if (!java.io.File(path).exists()) player.removeMediaItem(i)
        }
    }

    override fun onGetSession(controller: MediaSession.ControllerInfo) = session

    /**
     * Ready to play: the file as its URI (controllers never send one, so
     * it travels in the request), and the cover as one Android Auto can
     * open (it can't read Kyumus's files).
     */
    private fun playable(item: MediaItem): MediaItem {
        val b = item.buildUpon()
        item.requestMetadata.mediaUri?.let { b.setUri(it) }
        val cover = item.mediaMetadata.extras?.getString(io.github.kyumus.Extra.COVER)
        CoverProvider.uri(this, cover)?.let { b.setMediaMetadata(item.mediaMetadata.buildUpon().setArtworkUri(it).build()) }
        return b.build()
    }

    private fun <T> later(work: () -> T): ListenableFuture<T> = reads.submit<T> { work() }

    private inner class Callback : MediaLibrarySession.Callback {
        // Items from the screens come ready to play; Android Auto's come
        // as a browse ID or a voice search, and are looked up.
        override fun onAddMediaItems(
            s: MediaSession,
            c: MediaSession.ControllerInfo,
            items: MutableList<MediaItem>,
        ): ListenableFuture<MutableList<MediaItem>> = later {
            items.flatMap { item ->
                val query = item.requestMetadata.searchQuery
                when {
                    item.requestMetadata.mediaUri != null -> listOf(item)
                    query != null -> car.playFromSearch(query)?.mediaItems.orEmpty()
                    item.mediaId.startsWith("t:") -> car.resolve(item.mediaId)?.let { listOf(it.mediaItems[it.startIndex]) }.orEmpty()
                    else -> car.resolve(item.mediaId)?.mediaItems.orEmpty()
                }
            }.map(::playable).toMutableList()
        }

        // A track picked in the car plays its album or playlist from there.
        override fun onSetMediaItems(
            s: MediaSession,
            c: MediaSession.ControllerInfo,
            items: MutableList<MediaItem>,
            startIndex: Int,
            startPositionMs: Long,
        ): ListenableFuture<MediaSession.MediaItemsWithStartPosition> {
            val one = items.singleOrNull()
            if (one == null || one.requestMetadata.mediaUri != null) {
                return Futures.transform(onAddMediaItems(s, c, items), { MediaSession.MediaItemsWithStartPosition(it, startIndex, startPositionMs) }, MoreExecutors.directExecutor())
            }
            return later {
                val query = one.requestMetadata.searchQuery
                val found = if (query != null) car.playFromSearch(query) else car.resolve(one.mediaId)
                found?.let { MediaSession.MediaItemsWithStartPosition(it.mediaItems.map(::playable), it.startIndex, it.startPositionMs) }
                    ?: throw IllegalArgumentException("Nothing to play for ${one.mediaId}")
            }
        }

        // A headset's play button, or Android's media controls,
        // asking for music with Kyumus not running: the saved queue.
        override fun onPlaybackResumption(
            s: MediaSession,
            c: MediaSession.ControllerInfo,
        ): ListenableFuture<MediaSession.MediaItemsWithStartPosition> {
            val q = store.load()
                ?: return Futures.immediateFailedFuture(UnsupportedOperationException("Nothing to resume"))
            return Futures.immediateFuture(MediaSession.MediaItemsWithStartPosition(q.items.map(::playable), q.index, q.positionMs))
        }

        override fun onGetLibraryRoot(
            s: MediaLibrarySession,
            b: MediaSession.ControllerInfo,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<MediaItem>> {
            val extras = Bundle().apply {
                putBoolean("android.media.browse.SEARCH_SUPPORTED", true)
                putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_PLAYABLE, MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_LIST_ITEM)
            }
            return Futures.immediateFuture(LibraryResult.ofItem(car.root(), LibraryParams.Builder().setExtras(extras).build()))
        }

        override fun onGetChildren(
            s: MediaLibrarySession,
            b: MediaSession.ControllerInfo,
            parentId: String,
            page: Int,
            pageSize: Int,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<ImmutableList<MediaItem>>> = later {
            LibraryResult.ofItemList(car.children(parentId, page, pageSize), params)
        }

        override fun onGetItem(
            s: MediaLibrarySession,
            b: MediaSession.ControllerInfo,
            mediaId: String,
        ): ListenableFuture<LibraryResult<MediaItem>> = later {
            car.item(mediaId)?.let { LibraryResult.ofItem(it, null) } ?: LibraryResult.ofError(SessionError.ERROR_BAD_VALUE)
        }

        override fun onSearch(
            s: MediaLibrarySession,
            b: MediaSession.ControllerInfo,
            query: String,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<Void>> = later {
            s.notifySearchResultChanged(b, query, car.search(query).size, params)
            LibraryResult.ofVoid()
        }

        override fun onGetSearchResult(
            s: MediaLibrarySession,
            b: MediaSession.ControllerInfo,
            query: String,
            page: Int,
            pageSize: Int,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<ImmutableList<MediaItem>>> = later {
            LibraryResult.ofItemList(car.search(query).drop(page * pageSize).take(pageSize), params)
        }
    }

    /** A DAC came or went: ask again for the playing track's rate. */
    private fun followDac() {
        Output.update { it.copy(nativeRate = native.refresh() > 0) }
        refreshDevice()
    }

    private val castServer by lazy { CastServer(this) }
    private val castItems by lazy { CastItems(castServer) }

    /**
     * The TV's Kyumus screen asks for each track it plays ("want": its
     * URL); the answer is the track's cover colour and its lyrics, from the
     * file or an earlier LRCLIB answer (the phone looks nothing up for it).
     */
    private val tvAsks = com.google.android.gms.cast.Cast.MessageReceivedCallback { _, _, message ->
        val json = runCatching { org.json.JSONObject(message) }.getOrNull() ?: return@MessageReceivedCallback
        val url = json.optString("want").takeIf { it.isNotEmpty() } ?: return@MessageReceivedCallback
        val item = castItems.original(url) ?: return@MessageReceivedCallback
        reads.execute {
            val reply = trackForTv(url, item)
            main.post {
                runCatching { Cast.getSingletonInstance(this).currentCastSession?.sendMessage(KyumusCastOptions.NAMESPACE, reply) }
            }
        }
    }

    private fun trackForTv(url: String, item: MediaItem): String {
        val m = item.mediaMetadata
        val path = item.mediaMetadata.extras?.getString(io.github.kyumus.Extra.PATH)
        val query = uniffi.kyumus_ffi.LyricsQuery(
            artist = m.artist?.toString().orEmpty(),
            title = m.title?.toString().orEmpty(),
            album = m.albumTitle?.toString().orEmpty(),
            durationMs = (m.durationMs ?: 0L).toULong(),
        )
        val lyrics = runCatching {
            path?.let { uniffi.kyumus_ffi.localLyrics(it) }?.takeIf { it.lines.isNotEmpty() }
                ?: (uniffi.kyumus_ffi.cachedOnlineLyrics(query, java.io.File(cacheDir, "lyrics").path) as? uniffi.kyumus_ffi.OnlineLyrics.Found)?.lyrics
        }.getOrNull()?.takeIf { it.lines.isNotEmpty() }
        return org.json.JSONObject().apply {
            put("url", url)
            m.extras?.takeIf { it.containsKey(io.github.kyumus.Extra.ACCENT) }?.getInt(io.github.kyumus.Extra.ACCENT)?.let {
                put("accent", "#%06x".format(it and 0xffffff))
            }
            if (lyrics != null) {
                put("synced", lyrics.synced)
                put("lines", org.json.JSONArray(lyrics.lines.map { l ->
                    org.json.JSONObject().put("text", l.text).apply { l.atMs?.let { put("at", it.toLong()) } }
                }))
            }
        }.toString()
    }

    /** Which TV is being cast to, for the signal path; the server only while casting. */
    private val casting = object : SessionManagerListener<CastSession> {
        private fun on(s: CastSession) {
            Output.update { it.copy(castTo = s.castDevice?.friendlyName ?: "TV") }
            runCatching { s.setMessageReceivedCallbacks(KyumusCastOptions.NAMESPACE, tvAsks) }
        }
        private fun off() {
            Output.update { it.copy(castTo = null) }
            castServer.stop()
        }
        override fun onSessionStarted(s: CastSession, id: String) = on(s)
        override fun onSessionResumed(s: CastSession, wasSuspended: Boolean) = on(s)
        override fun onSessionEnded(s: CastSession, error: Int) = off()
        override fun onSessionStartFailed(s: CastSession, error: Int) = off()
        override fun onSessionSuspended(s: CastSession, reason: Int) {}
        override fun onSessionStarting(s: CastSession) {}
        override fun onSessionEnding(s: CastSession) {}
        override fun onSessionResuming(s: CastSession, id: String) {}
        override fun onSessionResumeFailed(s: CastSession, error: Int) = off()
    }

    override fun onDestroy() {
        runCatching { Cast.getSingletonInstance(this).removeSessionManagerListener(casting) }
        castServer.stop()
        scope.cancel()
        (application as io.github.kyumus.KyumusApp).syncer.playing(false)
        main.removeCallbacks(keepPlace)
        main.removeCallbacks(countPlays)
        plays.close()
        session?.player?.let(store::save)
        store.finish()
        audio.unregisterAudioDeviceCallback(devices)
        native.clear()
        reads.shutdown()
        session?.run {
            player.release()
            release()
        }
        session = null
        super.onDestroy()
    }

    private fun refreshDevice() {
        // With a DAC following the track, the mixer runs at the rate asked
        // for; otherwise at the primary output's.
        val mixer = native.refresh().takeIf { it > 0 }
            ?: audio.getProperty(AudioManager.PROPERTY_OUTPUT_SAMPLE_RATE)?.toIntOrNull() ?: 0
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
    // USB DACs arrive as "USB-Audio - SMSL USB AUDIO": the ALSA prefix says
    // nothing the "USB:" before it doesn't.
    val product = d.productName?.toString()?.removePrefix("USB-Audio - ")?.takeIf { it.isNotBlank() && it != Build.MODEL }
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
private fun buildPlayer(context: Context, beforeConfigure: (Int) -> Unit): ExoPlayer {
    val renderers = object : DefaultRenderersFactory(context) {
        override fun buildAudioSink(
            context: Context,
            enableFloatOutput: Boolean,
            enableAudioTrackPlaybackParams: Boolean,
        ): AudioSink = LevelSink(EffectsSink(TapSink(DefaultAudioSink.Builder(context).setEnableFloatOutput(true).build(), beforeConfigure)))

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
