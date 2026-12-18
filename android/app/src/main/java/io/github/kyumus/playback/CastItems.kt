@file:OptIn(UnstableApi::class)

package io.github.kyumus.playback

import android.net.Uri
import androidx.media3.cast.DefaultMediaItemConverter
import androidx.media3.cast.MediaItemConverter
import androidx.media3.common.MediaItem
import androidx.media3.common.util.UnstableApi
import com.google.android.gms.cast.MediaQueueItem
import io.github.kyumus.Extra
import java.io.File
import java.util.concurrent.ConcurrentHashMap

/**
 * Queue items for the TV: each file and cover as a URL on [server]. The
 * phone's own item is kept, so it comes back whole (path, quality, cover
 * colours) when casting stops and the queue returns to the phone.
 */
class CastItems(private val server: CastServer) : MediaItemConverter {
    private val default = DefaultMediaItemConverter()
    private val originals = ConcurrentHashMap<String, MediaItem>()

    override fun toMediaQueueItem(item: MediaItem): MediaQueueItem {
        val file = (item.localConfiguration?.uri ?: item.requestMetadata.mediaUri)?.path?.let(::File)
        val url = file?.let(server::url) ?: return default.toMediaQueueItem(item)
        val cover = item.mediaMetadata.extras?.getString(Extra.COVER)?.let { server.url(File(it)) }
        originals[url] = item
        val remote = item.buildUpon()
            .setUri(url)
            .setMimeType(CastServer.mimeType(file))
            .setMediaMetadata(item.mediaMetadata.buildUpon().setArtworkUri(cover?.let(Uri::parse)).build())
            .build()
        return default.toMediaQueueItem(remote)
    }

    override fun toMediaItem(q: MediaQueueItem): MediaItem {
        val info = q.media
        return listOfNotNull(info?.contentUrl, info?.contentId).firstNotNullOfOrNull(originals::get)
            ?: default.toMediaItem(q)
    }
}
