package io.github.kyumus.playback

import android.content.Context
import android.net.Uri
import android.os.Bundle
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.concurrent.Executors

/** The queue as it was, to carry on from. */
class SavedQueue(
    val items: List<MediaItem>,
    val index: Int,
    val positionMs: Long,
    val shuffle: Boolean,
    val repeat: Int,
)

/**
 * Keeps the queue and the place in it, so Kyumus carries on where you left
 * off after it is closed, the phone restarts, or a headset's play button
 * wakes it. Two files: the queue, written when it changes, and the place,
 * written often; both replaced whole, so a crash mid-write loses at most
 * the latest change.
 */
internal class QueueStore(context: Context) {
    private val dir = File(context.filesDir, "playback").apply { mkdirs() }
    private val queueFile = File(dir, "queue.json")
    private val placeFile = File(dir, "place.json")

    /** Writes happen off the main thread, one at a time, in order. */
    private val writer = Executors.newSingleThreadExecutor()

    private var savedQueue: List<String>? = null

    /** Call on the player's thread; the writing happens in the background. */
    fun save(player: Player) {
        val items = (0 until player.mediaItemCount).map { player.getMediaItemAt(it) }
        val keys = items.map { it.mediaMetadata.extras?.getString(io.github.kyumus.Extra.ENTRY) ?: it.mediaId }
        val queue = if (keys != savedQueue) {
            savedQueue = keys
            JSONArray(items.map(::toJson)).toString()
        } else {
            null
        }
        val place = JSONObject()
            .put("index", player.currentMediaItemIndex)
            .put("position", player.currentPosition.coerceAtLeast(0))
            .put("shuffle", player.shuffleModeEnabled)
            .put("repeat", player.repeatMode)
            .toString()
        writer.execute {
            queue?.let { write(queueFile, it) }
            write(placeFile, place)
        }
    }

    /** Waits for writes in progress: before the service goes away. */
    fun finish() {
        writer.shutdown()
        writer.awaitTermination(2, java.util.concurrent.TimeUnit.SECONDS)
    }

    fun load(): SavedQueue? = runCatching {
        val array = JSONArray(queueFile.readText())
        val all = (0 until array.length()).map { fromJson(array.getJSONObject(it)) }
        // A file deleted or moved since can't be played.
        val playable = all.map { it.localConfiguration?.uri?.path?.let { p -> File(p).exists() } == true }
        val items = all.filterIndexed { i, _ -> playable[i] }
        if (items.isEmpty()) return null
        val place = runCatching { JSONObject(placeFile.readText()) }.getOrNull()
        savedQueue = items.map { it.mediaMetadata.extras?.getString(io.github.kyumus.Extra.ENTRY) ?: it.mediaId }
        // The saved place counts the tracks since gone: the same track,
        // or if it is gone itself, the next one from its start.
        val was = (place?.optInt("index") ?: 0).coerceIn(0, all.size - 1)
        val kept = playable[was]
        SavedQueue(
            items,
            playable.take(was).count { it }.coerceAtMost(items.size - 1),
            if (kept) place?.optLong("position") ?: 0L else 0L,
            place?.optBoolean("shuffle") ?: false,
            place?.optInt("repeat") ?: Player.REPEAT_MODE_OFF,
        )
    }.getOrNull()

    private fun write(f: File, text: String) {
        val tmp = File(f.path + ".new")
        tmp.writeText(text)
        tmp.renameTo(f)
    }

    private fun toJson(item: MediaItem): JSONObject {
        val m = item.mediaMetadata
        val extras = JSONObject()
        m.extras?.let { b ->
            for (k in b.keySet()) {
                when (val v = b.get(k)) {
                    is String -> extras.put(k, JSONObject().put("s", v))
                    is Long -> extras.put(k, JSONObject().put("l", v))
                    is Int -> extras.put(k, JSONObject().put("i", v))
                }
            }
        }
        val uri = item.localConfiguration?.uri ?: item.requestMetadata.mediaUri
        return JSONObject()
            .put("id", item.mediaId)
            .put("uri", uri?.toString())
            .put("title", m.title?.toString())
            .put("artist", m.artist?.toString())
            .put("album", m.albumTitle?.toString())
            .put("albumArtist", m.albumArtist?.toString())
            .put("track", m.trackNumber)
            .put("disc", m.discNumber)
            .put("duration", m.durationMs)
            .put("artwork", m.artworkUri?.toString())
            .put("extras", extras)
    }

    private fun fromJson(o: JSONObject): MediaItem {
        fun str(k: String) = if (o.isNull(k)) null else o.optString(k)
        fun int(k: String) = if (o.isNull(k) || !o.has(k)) null else o.optInt(k)
        val extras = Bundle()
        o.optJSONObject("extras")?.let { e ->
            for (k in e.keys()) {
                val v = e.getJSONObject(k)
                when {
                    v.has("s") -> extras.putString(k, v.getString("s"))
                    v.has("l") -> extras.putLong(k, v.getLong("l"))
                    v.has("i") -> extras.putInt(k, v.getInt("i"))
                }
            }
        }
        val uri = str("uri")?.let(Uri::parse)
        val metadata = MediaMetadata.Builder()
            .setTitle(str("title"))
            .setArtist(str("artist"))
            .setAlbumTitle(str("album"))
            .setAlbumArtist(str("albumArtist"))
            .setTrackNumber(int("track"))
            .setDiscNumber(int("disc"))
            .setDurationMs(if (o.isNull("duration") || !o.has("duration")) null else o.optLong("duration"))
            .setArtworkUri(str("artwork")?.let(Uri::parse))
            .setIsPlayable(true)
            .setIsBrowsable(false)
            .setExtras(extras)
            .build()
        return MediaItem.Builder()
            .setMediaId(o.getString("id"))
            .setUri(uri)
            .setMediaMetadata(metadata)
            .setRequestMetadata(MediaItem.RequestMetadata.Builder().setMediaUri(uri).build())
            .build()
    }
}
