use rusqlite_migration::{M, Migrations};

const V1: &str = "
CREATE TABLE roots (
    id   INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE
);

CREATE TABLE artists (
    id        INTEGER PRIMARY KEY,
    key       TEXT NOT NULL UNIQUE,
    name      TEXT NOT NULL,
    sort_name TEXT NOT NULL
);

CREATE TABLE artwork (
    id      INTEGER PRIMARY KEY,
    source  TEXT NOT NULL UNIQUE,   -- CoverSource::descriptor()
    hash    TEXT NOT NULL,          -- ArtCache key; files are <hash>-<size>.jpg
    palette TEXT NOT NULL           -- #rrggbb,... most common first
);

CREATE TABLE albums (
    id             INTEGER PRIMARY KEY,
    key            TEXT NOT NULL UNIQUE,
    title          TEXT NOT NULL,
    artist_display TEXT NOT NULL,
    sort_title     TEXT NOT NULL,
    sort_artist    TEXT NOT NULL,
    year           INTEGER,
    is_compilation INTEGER NOT NULL DEFAULT 0,
    release_type   TEXT,
    mb_release_id  TEXT,
    added_at       INTEGER NOT NULL,  -- unix seconds; newest file mtime when first seen
    art_id         INTEGER REFERENCES artwork(id) ON DELETE SET NULL,
    art_dirty      INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX albums_sort_artist ON albums(sort_artist, year, sort_title);
CREATE INDEX albums_added ON albums(added_at);

CREATE TABLE album_artists (
    album_id  INTEGER NOT NULL REFERENCES albums(id) ON DELETE CASCADE,
    artist_id INTEGER NOT NULL REFERENCES artists(id),
    position  INTEGER NOT NULL,
    PRIMARY KEY (album_id, artist_id)
);
CREATE INDEX album_artists_artist ON album_artists(artist_id);

-- One physical copy of an album: the folder it lives in.
CREATE TABLE variants (
    id              INTEGER PRIMARY KEY,
    key             TEXT NOT NULL UNIQUE,
    album_id        INTEGER NOT NULL REFERENCES albums(id) ON DELETE CASCADE,
    dir             TEXT NOT NULL,
    codec           TEXT,
    lossless        INTEGER NOT NULL DEFAULT 0,
    max_sample_rate INTEGER,
    max_bit_depth   INTEGER,
    art_sig         TEXT NOT NULL DEFAULT ''  -- fingerprint of image files beside the tracks
);
CREATE INDEX variants_album ON variants(album_id);
CREATE INDEX variants_dir ON variants(dir);

CREATE TABLE tracks (
    id               INTEGER PRIMARY KEY,
    path             TEXT NOT NULL UNIQUE,
    dir              TEXT NOT NULL,
    mtime            INTEGER NOT NULL,
    size             INTEGER NOT NULL,
    variant_id       INTEGER NOT NULL REFERENCES variants(id) ON DELETE CASCADE,
    title            TEXT NOT NULL,
    artist_display   TEXT NOT NULL,
    disc             INTEGER,
    disc_total       INTEGER,
    track            INTEGER,
    track_total      INTEGER,
    year             INTEGER,
    duration_ms      INTEGER NOT NULL,
    codec            TEXT NOT NULL,
    lossless         INTEGER NOT NULL,
    sample_rate      INTEGER,
    bit_depth        INTEGER,
    channels         INTEGER,
    bitrate          INTEGER,
    work             TEXT,
    movement         TEXT,
    genre_display    TEXT,
    composer_display TEXT,
    tag_error        TEXT
);
CREATE INDEX tracks_dir ON tracks(dir);
CREATE INDEX tracks_variant ON tracks(variant_id, disc, track);

-- role: 0 = performer, 1 = composer
CREATE TABLE track_artists (
    track_id  INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    artist_id INTEGER NOT NULL REFERENCES artists(id),
    role      INTEGER NOT NULL,
    position  INTEGER NOT NULL,
    PRIMARY KEY (track_id, artist_id, role)
);
CREATE INDEX track_artists_artist ON track_artists(artist_id, role);

CREATE TABLE genres (
    id   INTEGER PRIMARY KEY,
    key  TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL
);

CREATE TABLE track_genres (
    track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    genre_id INTEGER NOT NULL REFERENCES genres(id),
    PRIMARY KEY (track_id, genre_id)
);
CREATE INDEX track_genres_genre ON track_genres(genre_id);

CREATE VIRTUAL TABLE search USING fts5(
    kind UNINDEXED,
    ref_id UNINDEXED,
    text,
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3'
);
";

/// Key-value settings owned by the library, e.g. the grouping signature.
const V2: &str = "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);";

/// Per-album aggregates kept up to date by the scanner, so album lists
/// don't recompute each album's best copy on every query.
const V3: &str = "
ALTER TABLE albums ADD COLUMN best_variant_id INTEGER;
ALTER TABLE albums ADD COLUMN track_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE albums ADD COLUMN variant_count INTEGER NOT NULL DEFAULT 0;
";

pub(crate) const REFRESH_ALBUM_AGGREGATES: &str = "
UPDATE albums SET
    best_variant_id = (SELECT id FROM variants v WHERE v.album_id = albums.id
        ORDER BY v.lossless DESC, v.max_bit_depth DESC, v.max_sample_rate DESC, v.id LIMIT 1),
    variant_count = (SELECT COUNT(*) FROM variants v WHERE v.album_id = albums.id);
UPDATE albums SET
    track_count = (SELECT COUNT(*) FROM tracks t WHERE t.variant_id = albums.best_variant_id);
";

/// Playlists. Entries are paths so they outlive rescans; `smart` holds a
/// JSON rule for smart playlists (which have no entries).
const V4: &str = "
CREATE TABLE playlists (
    id         INTEGER PRIMARY KEY,
    name       TEXT NOT NULL,
    smart      TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE playlist_entries (
    playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    position    INTEGER NOT NULL,
    path        TEXT NOT NULL,
    PRIMARY KEY (playlist_id, position)
);
CREATE INDEX playlist_entries_path ON playlist_entries(path);
";

/// Tracks mastered with pre-emphasis (`PREEMPHASIS=1`, written when a CD
/// is ripped). Tags were read before this column existed, so 16-bit FLAC
/// files are marked changed and read again on the next scan.
const V5: &str = "
ALTER TABLE tracks ADD COLUMN preemphasis INTEGER NOT NULL DEFAULT 0;
UPDATE tracks SET mtime = -1 WHERE codec = 'FLAC' AND bit_depth = 16;
";

/// Personal album tags, kept by folder (see `user_tags`).
const V6: &str = "
CREATE TABLE user_tags (
    id         INTEGER PRIMARY KEY,
    name       TEXT NOT NULL,
    key        TEXT NOT NULL UNIQUE,  -- lower-case name
    created_at INTEGER NOT NULL
);
CREATE TABLE user_tag_dirs (
    tag_id INTEGER NOT NULL REFERENCES user_tags(id) ON DELETE CASCADE,
    dir    TEXT NOT NULL,
    PRIMARY KEY (tag_id, dir)
);
CREATE INDEX user_tag_dirs_dir ON user_tag_dirs(dir);
";

/// What a tagged folder holds, so its tags can find it again after it is
/// moved outside Kyumus (see `user_tags::rematch`).
const V7: &str = "ALTER TABLE user_tag_dirs ADD COLUMN fingerprint TEXT;";

/// Favourites, as events (see `favourites`): sync sends them to the desktop,
/// which adds them up, so nothing is lost when both sides change a track.
const V8: &str = "
CREATE TABLE favourite_events (
    id        INTEGER PRIMARY KEY,
    path      TEXT NOT NULL,
    favourite INTEGER NOT NULL,
    at        INTEGER NOT NULL
);
CREATE INDEX favourite_events_path ON favourite_events(path, id);
";

/// Plays, as events (see `plays`): sync adds the phone's to the desktop's.
/// A play is kept once however often it is sent.
const V9: &str = "
CREATE TABLE play_events (
    id     INTEGER PRIMARY KEY,
    path   TEXT NOT NULL,
    at     INTEGER NOT NULL,
    device TEXT NOT NULL DEFAULT '',
    UNIQUE (path, at, device)
);
CREATE INDEX play_events_at ON play_events(at);
";

/// Sync with phones (see `sync`): paired phones, what is sent to each,
/// files' stable sync IDs and cached hashes, playlists' sync IDs, and each
/// phone's playlists as last agreed. On the phone, an outbox of its plays
/// and favourites, filled while `meta.sync_outbox` is '1'.
const V10: &str = "
CREATE TABLE sync_phones (
    id           TEXT PRIMARY KEY,   -- the phone's device ID
    name         TEXT NOT NULL,
    paired_at    INTEGER NOT NULL,
    last_sync_at INTEGER,
    events_seq   INTEGER NOT NULL DEFAULT 0  -- its events kept, up to
);
CREATE TABLE sync_entries (
    id       INTEGER PRIMARY KEY,
    phone_id TEXT NOT NULL REFERENCES sync_phones(id) ON DELETE CASCADE,
    kind     TEXT NOT NULL,          -- 'album', 'track' or 'playlist'
    ref      TEXT NOT NULL,          -- album key, track path, playlist sync ID
    added_at INTEGER NOT NULL,
    UNIQUE (phone_id, kind, ref)
);
CREATE TABLE sync_files (
    sync_id TEXT PRIMARY KEY,
    path    TEXT NOT NULL UNIQUE,
    size    INTEGER,
    mtime   INTEGER,
    hash    TEXT                     -- of the contents at that size and mtime
);
ALTER TABLE playlists ADD COLUMN sync_id TEXT;
CREATE UNIQUE INDEX playlists_sync_id ON playlists(sync_id);
CREATE TABLE sync_playlist_base (
    phone_id TEXT NOT NULL REFERENCES sync_phones(id) ON DELETE CASCADE,
    sync_id  TEXT NOT NULL,
    name     TEXT NOT NULL,
    entries  TEXT NOT NULL,          -- JSON array of file sync IDs
    PRIMARY KEY (phone_id, sync_id)
);
CREATE TABLE sync_outbox (
    seq  INTEGER PRIMARY KEY AUTOINCREMENT,
    path TEXT NOT NULL,
    at   INTEGER NOT NULL,
    kind TEXT NOT NULL               -- 'played', 'favourite', 'not-favourite'
);
CREATE TRIGGER sync_outbox_plays AFTER INSERT ON play_events
WHEN NEW.device = '' AND (SELECT value FROM meta WHERE key = 'sync_outbox') = '1'
BEGIN
    INSERT INTO sync_outbox (path, at, kind) VALUES (NEW.path, NEW.at, 'played');
END;
CREATE TRIGGER sync_outbox_favourites AFTER INSERT ON favourite_events
WHEN (SELECT value FROM meta WHERE key = 'sync_outbox') = '1'
BEGIN
    INSERT INTO sync_outbox (path, at, kind)
    VALUES (NEW.path, NEW.at, CASE WHEN NEW.favourite THEN 'favourite' ELSE 'not-favourite' END);
END;
";

/// Smaller copies: a setting per phone, an override per entry, and the
/// copies made, by the source's size and time.
const V11: &str = "
ALTER TABLE sync_phones ADD COLUMN copies TEXT NOT NULL DEFAULT 'original';
ALTER TABLE sync_entries ADD COLUMN copies TEXT;   -- NULL: the phone's
CREATE TABLE sync_copies (
    sync_id   TEXT NOT NULL,
    kind      TEXT NOT NULL,         -- what it was made as, e.g. 'flac-16-44100'
    src_size  INTEGER NOT NULL,
    src_mtime INTEGER NOT NULL,
    size      INTEGER NOT NULL,
    hash      TEXT NOT NULL,
    PRIMARY KEY (sync_id, kind)
);
";

/// Cable sync: the USB serial number of each phone that has synced by
/// cable, so plugging it in is enough from then on.
const V12: &str = "
ALTER TABLE sync_phones ADD COLUMN usb_serial TEXT;
";

/// Space on each phone: free at its last sync, and what is waiting for
/// room there (albums, bytes).
const V13: &str = "
ALTER TABLE sync_phones ADD COLUMN free_bytes INTEGER;
ALTER TABLE sync_phones ADD COLUMN waiting_albums INTEGER NOT NULL DEFAULT 0;
ALTER TABLE sync_phones ADD COLUMN waiting_bytes INTEGER NOT NULL DEFAULT 0;
";

pub fn migrations() -> Migrations<'static> {
    Migrations::new(vec![
        M::up(V1),
        M::up(V2),
        M::up(V3),
        M::up(REFRESH_ALBUM_AGGREGATES),
        M::up(V4),
        M::up(V5),
        M::up(V6),
        M::up(V7),
        M::up(V8),
        M::up(V9),
        M::up(V10),
        M::up(V11),
        M::up(V12),
        M::up(V13),
    ])
}

#[cfg(test)]
mod tests {
    #[test]
    fn migrations_are_valid() {
        super::migrations().validate().unwrap();
    }
}
