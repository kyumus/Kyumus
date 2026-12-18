package io.github.kyumus

import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import io.github.kyumus.ui.KyumusRoot
import io.github.kyumus.ui.KyumusTheme

class MainActivity : ComponentActivity() {
    private val model: LibraryModel by viewModels()
    private val player: PlayerModel by viewModels()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContent { KyumusTheme { KyumusRoot(model, player) } }
        pairingLink(intent)
        opened(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        pairingLink(intent)
        opened(intent)
    }

    /** From a notification that opens a page: "a new version" opens Settings. */
    private fun opened(intent: Intent?) {
        if (intent?.getStringExtra(OPEN) == OPEN_SETTINGS) {
            intent.removeExtra(OPEN)
            model.showSettings()
        }
    }

    companion object {
        const val OPEN = "io.github.kyumus.OPEN"
        const val OPEN_SETTINGS = "settings"
    }

    /** A pairing code opened as a link: Settings asks before pairing. */
    private fun pairingLink(intent: Intent?) {
        val uri = intent?.takeIf { it.action == Intent.ACTION_VIEW }?.dataString ?: return
        if (uri.startsWith("kyumus://pair")) model.offerPairing(uri)
    }

    override fun onStart() {
        super.onStart()
        (application as KyumusApp).syncer.foreground(true)
        io.github.kyumus.update.Updates.daily(this)
    }

    override fun onStop() {
        super.onStop()
        (application as KyumusApp).syncer.foreground(false)
    }

    override fun onResume() {
        super.onResume()
        model.refreshAccess()
        io.github.kyumus.sync.CableService.resume(this)
    }
}
