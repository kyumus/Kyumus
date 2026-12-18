package io.github.kyumus

import android.app.Application
import android.content.Context
import android.os.Environment
import androidx.compose.runtime.derivedStateOf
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
import uniffi.kyumus_ffi.ArtistInfo
import uniffi.kyumus_ffi.Work
import uniffi.kyumus_ffi.Category
import uniffi.kyumus_ffi.ListTrack
import uniffi.kyumus_ffi.PlayableTrack
import uniffi.kyumus_ffi.Playlist
import uniffi.kyumus_ffi.PlaylistDetail
import uniffi.kyumus_ffi.ScanProgress
import uniffi.kyumus_ffi.SearchHit
import uniffi.kyumus_ffi.Track
import java.io.File

/** The navigation bar's (or rail's) destinations. */
enum class Dest(val label: String) { Library("Library"), Playlists("Playlists"), Search("Search") }

/** The Library's filter chips. */
enum class Shelf(val label: String) {
    Albums("Albums"), Artists("Artists"), Composers("Composers"), Genres("Genres"), Tags("Tags"), Tracks("Tracks"),
}

/** How Library's album grid is ordered, as on the desktop. */
enum class AlbumOrder(val label: String, val sort: AlbumSort) {
    Artist("Artist", AlbumSort.ARTIST),
    Title("Title", AlbumSort.TITLE),
    Year("Year", AlbumSort.YEAR),
    Added("Recently added", AlbumSort.RECENTLY_ADDED),
}

/** How the Tracks list is ordered. Artist is the library's own order. */
enum class TrackOrder(val label: String) { Artist("Artist"), Title("Title"), Album("Album"), Year("Year") }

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

    /**
     * An artist or composer, as the desktop's artist page: their albums
     * oldest first, the works they composed, and albums they appear on.
     */
    data class Person(
        val info: ArtistInfo,
        val albums: List<Album>,
        val appearsOn: List<Album>,
        val works: List<Work>,
    ) : Page {
        override val key get() = "person-${info.id}"
    }

    data object Settings : Page {
        override val key get() = "settings"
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

    /** How far the running scan has got; null between scans. */
    var progress by mutableStateOf<ScanProgress?>(null)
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

    var albumOrder by mutableStateOf(pref("albumOrder", AlbumOrder.Artist))
        private set
    var trackOrder by mutableStateOf(pref("trackOrder", TrackOrder.Artist))
        private set

    private inline fun <reified E : Enum<E>> pref(key: String, default: E): E =
        prefs.getString(key, null)?.let { s -> enumValues<E>().find { it.name == s } } ?: default

    /** Pages open over each destination, the top one last. */
    private val stacks = mutableStateMapOf<Dest, List<Page>>()
    fun pages(d: Dest = dest): List<Page> = stacks[d].orEmpty()

    var albums by mutableStateOf(emptyList<Album>())
        private set

    /** Artists, composers, genres and tags, loaded when first shown. */
    val categories = mutableStateMapOf<Shelf, List<Category>>()
    /** Every track, in the library's order. */
    private var allTracks by mutableStateOf<List<ListTrack>?>(null)

    /** The Tracks list as shown, in [trackOrder]. */
    val tracks: List<ListTrack>? by derivedStateOf { allTracks?.let { ordered(it, trackOrder) } }
    var playlists by mutableStateOf<List<Playlist>?>(null)
        private set

    /** The favourite tracks' IDs, most recent first. */
    var favourites by mutableStateOf(emptyList<Long>())
        private set

    var query by mutableStateOf("")
        private set
    var hits by mutableStateOf(emptyList<SearchHit>())
        private set

    /** The query [hits] answer; it lags [query] while typing. */
    var searched by mutableStateOf("")
        private set
    private var searching: Job? = null

    /** A scan asked for while one ran: it runs again after. */
    private var scanAgain = false

    init {
        if (hasAccess) start()
        // Music from the computer arrived or went.
        viewModelScope.launch { getApplication<KyumusApp>().syncer.arrived.collect { scan() } }
    }

    /** Called when the app comes back from the permission screen. */
    fun refreshAccess() {
        val now = Environment.isExternalStorageManager()
        if (now && !hasAccess) {
            hasAccess = true
            start()
            getApplication<KyumusApp>().syncer.start()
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
        loadAlbums()
        favourites = io { library.favouriteIds() }
        categories.keys.toList().forEach { loadShelf(it) }
        if (allTracks != null) allTracks = io { library.tracks() }
        if (playlists != null) playlists = io { library.playlists() }
        if (query.isNotBlank()) search(query)
    }

    fun scan() {
        if (scanning) {
            scanAgain = true
            return
        }
        viewModelScope.launch {
            scanning = true
            error = null
            // The scan runs on its own connection; ask how it's going.
            val watch = launch {
                while (true) {
                    progress = io { library.scanProgress() }
                    delay(250)
                }
            }
            try {
                io {
                    val music = File(Environment.getExternalStorageDirectory(), Environment.DIRECTORY_MUSIC)
                    library.addFolder(music.path)
                    val r = library.scan()
                    android.util.Log.i("Kyumus", "Scan: ${r.files} files, ${r.added} added, ${r.updated} updated, ${r.removed} removed")
                }
                reload()
            } catch (e: Exception) {
                error = e.message
            } finally {
                watch.cancel()
                progress = null
                scanning = false
                if (scanAgain) {
                    scanAgain = false
                    scan()
                }
            }
        }
    }

    /** Goes to [d]; choosing the destination already shown closes its pages. */
    fun go(d: Dest) {
        if (d == dest) stacks[d] = emptyList()
        dest = d
        if (d == Dest.Playlists && playlists == null) viewModelScope.launch { playlists = io { library.playlists() } }
    }

    private suspend fun loadAlbums() {
        albums = io { library.albums(albumOrder.sort, 100_000u, 0u) }
    }

    /** Re-sorts the grid; the returned job ends once it shows the new order. */
    fun sortAlbums(o: AlbumOrder): Job {
        albumOrder = o
        prefs.edit().putString("albumOrder", o.name).apply()
        return viewModelScope.launch { loadAlbums() }
    }

    fun sortTracks(o: TrackOrder) {
        trackOrder = o
        prefs.edit().putString("trackOrder", o.name).apply()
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
            Shelf.Tracks -> allTracks = io { library.tracks() }
        }
    }

    /** Loads what the remembered chip shows. */
    fun ensureShelf() {
        if (shelf != Shelf.Albums && categories[shelf] == null && !(shelf == Shelf.Tracks && allTracks != null)) {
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

    fun openPerson(id: Long) {
        viewModelScope.launch {
            val page = io {
                val info = library.artist(id) ?: return@io null
                // Oldest first reads as a discography, as on the desktop.
                val albums = library.albumsIn(AlbumScope.Artist(id), AlbumSort.YEAR).reversed()
                val appearsOn = library.albumsIn(AlbumScope.AppearsOn(id), AlbumSort.YEAR).reversed()
                val works = if (info.composedTracks > 0u) library.works(id) else emptyList()
                Page.Person(info, albums, appearsOn, works)
            }
            page?.let { push(it) }
        }
    }

    fun openCategory(s: Shelf, c: Category) {
        if (s == Shelf.Artists || s == Shelf.Composers) return openPerson(c.id)
        val scope = when (s) {
            Shelf.Composers -> AlbumScope.Composer(c.id)
            Shelf.Genres -> AlbumScope.Genre(c.id)
            Shelf.Tags -> AlbumScope.Tag(c.id)
            else -> AlbumScope.Artist(c.id)
        }
        viewModelScope.launch { push(Page.Albums(s, c, io { library.albumsIn(scope, AlbumSort.ARTIST) })) }
    }

    /** An artist from search: opens their page as the Artists chip would. */
    fun openArtist(id: Long) = openPerson(id)

    fun openPlaylist(id: Long) {
        viewModelScope.launch { io { library.playlist(id) }?.let { push(Page.PlaylistPage(it)) } }
    }

    fun openSettings() = push(Page.Settings)

    /** Settings, unless it's already showing. */
    fun showSettings() {
        if (pages().lastOrNull() != Page.Settings) openSettings()
    }

    /** A pairing code opened as a link, waiting for the user to agree. */
    var pairingOffer by mutableStateOf<String?>(null)

    fun offerPairing(uri: String) {
        pairingOffer = uri
        if (pages().lastOrNull() != Page.Settings) openSettings()
    }

    /** The favourites, opened as a playlist. */
    fun openFavourites() {
        viewModelScope.launch { push(Page.PlaylistPage(favouritesDetail())) }
    }

    private suspend fun favouritesDetail(): PlaylistDetail {
        val tracks = io { library.playable(favourites) }
        return PlaylistDetail(FAVOURITES, "Favourites", false, tracks, 0u)
    }

    fun isFavourite(t: Track) = t.id in favourites

    /** Marks [t] a favourite, or not; returns whether it now is one. */
    fun toggleFavourite(t: Track): Boolean {
        val now = !isFavourite(t)
        favourites = if (now) listOf(t.id) + favourites else favourites - t.id
        viewModelScope.launch {
            io { library.setFavourite(t.path, now) }
            getApplication<KyumusApp>().syncer.soon()
            refreshPlaylistPage(FAVOURITES)
        }
        return now
    }

    /** The playlists a track can be added to: not smart ones. */
    suspend fun editablePlaylists(): List<Playlist> =
        (playlists ?: io { library.playlists() }.also { playlists = it }).filterNot { it.smart }

    /** Adds [t] to the playlist [id]. */
    suspend fun addToPlaylist(id: Long, t: Track) {
        io { library.addToPlaylist(id, listOf(t.id)) }
        playlists = io { library.playlists() }
        refreshPlaylistPage(id)
    }

    /** Makes a playlist called [name] holding [t]. */
    suspend fun newPlaylist(name: String, t: Track) {
        val id = io { library.createPlaylist(name) }
        addToPlaylist(id, t)
    }

    /** Brings an open page for playlist [id] up to date. */
    private suspend fun refreshPlaylistPage(id: Long) {
        val key = "playlist-$id"
        if (stacks.values.none { s -> s.any { it.key == key } }) return
        val fresh = if (id == FAVOURITES) favouritesDetail() else io { library.playlist(id) } ?: return
        for ((d, s) in stacks.toList()) {
            stacks[d] = s.map { if (it.key == key) Page.PlaylistPage(fresh) else it }
        }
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

    private companion object {
        /** The favourites' page key; no playlist has a negative ID. */
        const val FAVOURITES = -1L
    }

    private suspend fun <T> io(f: () -> T): T = withContext(Dispatchers.IO) { f() }
}

private val collator = java.text.Collator.getInstance().apply { strength = java.text.Collator.PRIMARY }

/**
 * Sorts the library's track order by [o]. The sort is stable, so tracks
 * of one album stay in album order within each group.
 */
private fun ordered(tracks: List<ListTrack>, o: TrackOrder): List<ListTrack> = when (o) {
    TrackOrder.Artist -> tracks
    TrackOrder.Title -> tracks.sortedWith(compareBy(collator) { it.title })
    TrackOrder.Album -> tracks.sortedWith(compareBy(collator) { it.album })
    // Newest first, as the album grid's Year does; undated last.
    TrackOrder.Year -> tracks.sortedWith(compareBy<ListTrack> { it.year == null }.thenByDescending { it.year })
}
