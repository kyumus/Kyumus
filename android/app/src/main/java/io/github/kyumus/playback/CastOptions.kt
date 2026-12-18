package io.github.kyumus.playback

import android.content.Context
import com.google.android.gms.cast.framework.CastOptions
import com.google.android.gms.cast.framework.OptionsProvider
import com.google.android.gms.cast.framework.SessionProvider

/**
 * Casts to Kyumus's own receiver, https://kyumus.app/cast/ (registered in
 * the Google Cast SDK Developer Console; see docs/cast-receiver-registration.md),
 * which shows the cover in its colours and the lyrics on the TV. Until
 * the receiver is published, only registered test devices can load it.
 * Otherwise as Media3's default options.
 */
class KyumusCastOptions : OptionsProvider {
    override fun getCastOptions(context: Context): CastOptions = CastOptions.Builder()
        .setResumeSavedSession(false)
        .setEnableReconnectionService(false)
        .setReceiverApplicationId(RECEIVER)
        .setStopReceiverApplicationWhenEndingSession(true)
        .setRemoteToLocalEnabled(true)
        .build()

    override fun getAdditionalSessionProviders(context: Context): List<SessionProvider>? = null

    companion object {
        const val RECEIVER = "E3795F13"

        /** Kyumus's own messages with the receiver: a track's colour and lyrics. */
        const val NAMESPACE = "urn:x-cast:app.kyumus"
    }
}
