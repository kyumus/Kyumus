package io.github.kyumus

import android.app.Application
import android.os.Environment
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.kyumus_ffi.Album
import uniffi.kyumus_ffi.AlbumDetail
import uniffi.kyumus_ffi.AlbumSort
import java.io.File

class LibraryModel(app: Application) : AndroidViewModel(app) {
    private val library get() = getApplication<KyumusApp>().library

    var hasAccess by mutableStateOf(Environment.isExternalStorageManager())
        private set
    var scanning by mutableStateOf(false)
        private set
    var albums by mutableStateOf(emptyList<Album>())
        private set
    var error by mutableStateOf<String?>(null)
        private set
    var openAlbum by mutableStateOf<AlbumDetail?>(null)
        private set

    init {
        if (hasAccess) start()
    }

    /** Called when the app comes back from the permission screen. */
    fun refreshAccess() {
        val now = Environment.isExternalStorageManager()
        if (now && !hasAccess) {
            hasAccess = true
            start()
        }
    }

    private fun start() {
        viewModelScope.launch {
            load()
            scan()
        }
    }

    private suspend fun load() {
        albums = withContext(Dispatchers.IO) { library.albums(AlbumSort.ARTIST, 100_000u, 0u) }
    }

    fun scan() {
        if (scanning) return
        viewModelScope.launch {
            scanning = true
            error = null
            try {
                withContext(Dispatchers.IO) {
                    val music = File(Environment.getExternalStorageDirectory(), Environment.DIRECTORY_MUSIC)
                    library.addFolder(music.path)
                    library.scan()
                }
                load()
            } catch (e: Exception) {
                error = e.message
            } finally {
                scanning = false
            }
        }
    }

    fun open(id: Long) {
        viewModelScope.launch {
            openAlbum = withContext(Dispatchers.IO) { library.album(id) }
        }
    }

    fun close() {
        openAlbum = null
    }
}
