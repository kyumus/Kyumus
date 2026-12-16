package io.github.kyumus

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
    }

    override fun onResume() {
        super.onResume()
        model.refreshAccess()
    }
}
