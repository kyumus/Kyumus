package io.github.kyumus.playback

import androidx.media3.cast.CastPlayer
import androidx.media3.cast.RemoteCastPlayer
import androidx.media3.common.MediaItem
import androidx.media3.common.Player
import androidx.media3.common.PlayerTransferState

/**
 * Hands the queue to the TV and back. The TV holds the whole queue, but
 * knows the details of only the tracks near the one playing, so on the
 * way back Media3 would keep just those few. Instead the phone keeps its
 * own queue from when casting began, and takes it back at the track and
 * place the TV reached. (Queue changes made while casting are lost if
 * the TV's track is no longer in it; then the TV's view is used.)
 */
class KeepQueue : CastPlayer.TransferCallback {
    private var kept: List<MediaItem> = emptyList()

    override fun transferState(from: Player, to: Player) {
        if (to is RemoteCastPlayer) {
            kept = List(from.mediaItemCount, from::getMediaItemAt)
            CastPlayer.TransferCallback.DEFAULT.transferState(from, to)
            return
        }
        val now = from.currentMediaItem?.mediaId
        val at = if (now.isNullOrEmpty()) -1 else kept.indexOfFirst { it.mediaId == now }
        if (at < 0) {
            CastPlayer.TransferCallback.DEFAULT.transferState(from, to)
        } else {
            PlayerTransferState.builderFromPlayer(from)
                .setMediaItems(kept)
                .setCurrentMediaItemIndex(at)
                .setCurrentPosition(from.currentPosition)
                .build()
                .setToPlayer(to)
        }
        kept = emptyList()
    }
}
