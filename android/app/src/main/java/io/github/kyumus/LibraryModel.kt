package io.github.kyumus

import android.app.Application
import android.content.Context
import android.os.Environment
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.kyumus_ffi.Album
import uniffi.kyumus_ffi.AlbumDetail
import uniffi.kyumus_ffi.AlbumScope
import uniffi.kyumus_ffi.AlbumSort
import uniffi.kyumus_ffi.Category
import uniffi.kyumus_ffi.ListTrack
import uniffi.kyumus_ffi.PlayableTrack
import uniffi.kyumus_ffi.Playlist
import uniffi.kyumus_ffi.PlaylistDetail
import uniffi.kyumus_ffi.SearchHit
import java.io.File

/** The navigation bar's (or rail's) destinations. */
enum class Dest(val label: String) { Library("Library"), Playlists("Playlists"), Search("Search") }

/** The Library's filter chips. */
enum class Shelf(val label: String) {
    Albums("Albums"), Artists("Artists"), Composers("Composers"), Genres("Genres"), Tags("Tags"), Tracks("Tracks"),
}

/** A page opened over a destination's top level; Back closes it. */
sealed interface Page {
    val key: String

    data class AlbumPage(val detail: AlbumDetail) : Page {
        override val key get() = "album-${detail.album.id}"
    }

    /** The albums of an artist, composer, genre or tag. */
    data class Albums(val shelf: Shelf, val category: Category, val albums: List<Album>) : Page {
        override val key get() = "${shelf.name}-${category.id}"
    }

    data class PlaylistPage(val detail: PlaylistDetail) : Page {
        override val key get() = "playlist-${detail.id}"
    }
}

class LibraryModel(app: Application) : AndroidViewModel(app) {
    private val library get() = getApplication<KyumusApp>().library
    private val prefs = app.getSharedPreferences("ui", Context.MODE_PRIVATE)

    var hasAccess by mutableStateOf(Environment.isExternalStorageManager())
        private set
    var scanning by mutableStateOf(false)
        private set
    var error by mutableStateOf<String?>(null)
        private set

    var dest by mutableStateOf(Dest.Library)
        private set

    /** The chip chosen on Library, remembered between sessions. */
    var shelf by mutableStateOf(
        prefs.getString("shelf", null)?.let { s -> Shelf.entries.find { it.name == s } } ?: Shelf.Albums,
    )
        private set

    /** Pages open over each destination, the top one last. */
    private val stacks = mutableStateMapOf<Dest, List<Page>>()
    fun pages(d: Dest = dest): List<Page> = stacks[d].orEmpty()

    var albums by mutableStateOf(emptyList<Album>())
        private set

    /** Artists, composers, genres and tags, loaded when first shown. */
    val categories = mutableStateMapOf<Shelf, List<Category>>()
    var tracks by mutableStateOf<List<ListTrack>?>(null)
        private set
    var playlists by mutableStateOf<List<Playlist>?>(null)
        private set

    var query by mutableStateOf("")
        private set
    var hits by mutableStateOf(emptyList<SearchHit>())
        private set

    /** The query [hits] answer; it lags [query] while typing. */
    var searched by mutableStateOf("")
        private set
    private var searching: Job? = null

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
            reload()
            scan()
        }
    }

    /** Reloads what has been shown, after a scan. */
    private suspend fun reload() {
        albums = io { library.albums(AlbumSort.ARTIST, 100_000u, 0u) }
        categories.keys.toList().forEach { loadShelf(it) }
        if (tracks != null) tracks = io { library.tracks() }
        if (playlists != null) playlists = io { library.playlists() }
        if (query.isNotBlank()) search(query)
    }

    fun scan() {
        if (scanning) return
        viewModelScope.launch {
            scanning = true
            error = null
            try {
                io {
                    val music = File(Environment.getExternalStorageDirectory(), Environment.DIRECTORY_MUSIC)
                    library.addFolder(music.path)
                    library.scan()
                }
                reload()
            } catch (e: Exception) {
                error = e.message
            } finally {
                scanning = false
            }
        }
    }

    /** Goes to [d]; choosing the destination already shown closes its pages. */
    fun go(d: Dest) {
        if (d == dest) stacks[d] = emptyList()
        dest = d
        if (d == Dest.Playlists && playlists == null) viewModelScope.launch { playlists = io { library.playlists() } }
    }

    fun choose(s: Shelf) {
        shelf = s
        prefs.edit().putString("shelf", s.name).apply()
        viewModelScope.launch { loadShelf(s) }
    }

    private suspend fun loadShelf(s: Shelf) {
        when (s) {
            Shelf.Albums -> {}
            Shelf.Artists -> categories[s] = io { library.artists(false) }
            Shelf.Composers -> categories[s] = io { library.artists(true) }
            Shelf.Genres -> categories[s] = io { library.genres() }
            Shelf.Tags -> categories[s] = io { library.tags() }
            Shelf.Tracks -> tracks = io { library.tracks() }
        }
    }

    /** Loads what the remembered chip shows. */
    fun ensureShelf() {
        if (shelf != Shelf.Albums && categories[shelf] == null && !(shelf == Shelf.Tracks && tracks != null)) {
            viewModelScope.launch { loadShelf(shelf) }
        }
    }

    private fun push(p: Page) {
        val stack = pages()
        // Opening what is already on top (a double tap) does nothing.
        if (stack.lastOrNull()?.key != p.key) stacks[dest] = stack + p
    }

    /** Closes the top page of the destination shown. */
    fun back() {
        stacks[dest] = pages().dropLast(1)
    }

    /** Back from another destination's top level returns to Library. */
    fun home() {
        dest = Dest.Library
    }

    fun open(id: Long) {
        viewModelScope.launch { album(id)?.let { push(Page.AlbumPage(it)) } }
    }

    suspend fun album(id: Long): AlbumDetail? = io { library.album(id) }

    fun openCategory(s: Shelf, c: Category) {
        val scope = when (s) {
            Shelf.Composers -> AlbumScope.Composer(c.id)
            Shelf.Genres -> AlbumScope.Genre(c.id)
            Shelf.Tags -> AlbumScope.Tag(c.id)
            else -> AlbumScope.Artist(c.id)
        }
        // An artist's albums run newest first, as on the desktop's artist page.
        val sort = if (s == Shelf.Artists || s == Shelf.Composers) AlbumSort.YEAR else AlbumSort.ARTIST
        viewModelScope.launch { push(Page.Albums(s, c, io { library.albumsIn(scope, sort) })) }
    }

    /** An artist from search: opens their albums as the Artists chip would. */
    fun openArtist(id: Long, name: String) {
        openCategory(Shelf.Artists, Category(id, name, 0u, null))
    }

    fun openPlaylist(id: Long) {
        viewModelScope.launch { io { library.playlist(id) }?.let { push(Page.PlaylistPage(it)) } }
    }

    /** Up to [count] tracks of the Tracks list from [start], ready to play. */
    suspend fun playableFrom(start: Int, count: Int = 200): List<PlayableTrack> {
        val ids = tracks.orEmpty().drop(start).take(count).map { it.id }
        return io { library.playable(ids) }
    }

    /** Searches as you type, after a short pause. */
    fun search(q: String) {
        query = q
        searching?.cancel()
        if (q.isBlank()) {
            hits = emptyList()
            searched = q
            return
        }
        searching = viewModelScope.launch {
            delay(150)
            hits = try {
                io { library.search(q, 20u) }
            } catch (e: Exception) {
                emptyList()
            }
            searched = q
        }
    }

    private suspend fun <T> io(f: () -> T): T = withContext(Dispatchers.IO) { f() }
}
