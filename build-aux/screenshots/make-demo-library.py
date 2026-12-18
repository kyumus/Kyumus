#!/usr/bin/env python3
"""Make a demo music library for screenshots.

Every artist, album, title and lyric here is invented, and every cover is
drawn by this script, so the screenshots can be published freely. Tracks
are digital silence at the album's real sample rate and bit depth, which
FLAC compresses to almost nothing.

Usage: make-demo-library.py OUTDIR   (run from the repository root)

Makes OUTDIR/home/Music (the music; screenshots run with HOME set to
OUTDIR/home, so paths show as ~/Music/...) and OUTDIR/data (a Kyumus
--data-dir: the index, two playlists, and a queue paused in the lyrics).

Needs: Python 3 with Pillow, ffmpeg (with FLAC and LAME), metaflac, and a
release build of kyumus-cli.
"""

import json
import math
import random
import sqlite3
import shutil
import subprocess
import sys
import time
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

# (artist, album, year, genre, rate, bits, palette, motif, tracks)
# bits 0 means MP3. Track lengths are in seconds.
ALBUMS = [
    ("Mara Quell", "Lowland Signals", 2024, "Electronic", 96000, 24,
     ["#0d1b2a", "#1b998b", "#f4f1bb"], "rings",
     [("Static Bloom", 251), ("Lowland Signals", 318), ("Fieldwork", 204),
      ("Glasshouse", 276), ("Afterimage", 342), ("Night Mail", 229)]),
    ("The Ninefold Choir", "Salt & Cedar", 2021, "Folk", 44100, 16,
     ["#f6e7cb", "#b5651d", "#3e2723"], "hills",
     [("Salt & Cedar", 214), ("The Long Field", 187), ("Wintering", 241),
      ("Lantern Song", 199), ("Harbour Light", 263)]),
    ("Ilse Varga Trio", "Night Ferry", 2019, "Jazz", 192000, 24,
     ["#101820", "#2e5266", "#f2aa4c"], "moon",
     [("Night Ferry", 402), ("Half Past Blue", 355), ("Undertow", 298),
      ("Late Crossing", 446), ("Dockside Waltz", 281)]),
    ("Teodor Halm", "Glass Orchard", 2023, "Ambient", 96000, 24,
     ["#e8f1f2", "#a3c4bc", "#4f6d7a"], "grid",
     [("Orchard I", 384), ("Orchard II", 412), ("Frost on Apples", 297),
      ("Orchard III", 455)]),
    ("Juniper Kestrel", "Paper Moons", 2022, "Pop", 44100, 16,
     ["#ffd6e0", "#ff5d8f", "#2b2d42"], "circles",
     [("Paper Moons", 203), ("Sugar Static", 188), ("Overpass", 221),
      ("Small Hours", 196), ("Neon Garden", 214), ("Say It Twice", 179)]),
    ("Orchestre de la Lagune", "Brecht: Seven Tides", 2020, "Classical", 96000, 24,
     ["#1c1c1c", "#c9a227", "#f5f0e1"], "waves",
     [("Seven Tides: I. Ebb", 512), ("Seven Tides: II. Shoal", 436),
      ("Seven Tides: III. Spring Tide", 603), ("Seven Tides: IV. Slack Water", 389)]),
    ("Rook & Wren", "Copperline", 2020, "Rock", 44100, 16,
     ["#2d1e2f", "#d1495b", "#edae49"], "stripes",
     [("Copperline", 232), ("Burn the Map", 198), ("Railway Kids", 247),
      ("Holloway", 266), ("Pale Engine", 214)]),
    ("Amaru Lenz", "Saffron Hours", 2025, "Soul", 88200, 24,
     ["#3d1308", "#f4a259", "#f4e285"], "sun",
     [("Saffron Hours", 268), ("Slow Gold", 301), ("Hold the Door", 243),
      ("Marigold", 285), ("Evening Kind", 312)]),
    ("Fennec Static", "Cold Harbour", 2018, "Electronic", 44100, 0,
     ["#0b132b", "#5bc0be", "#ffffff"], "triangles",
     [("Cold Harbour", 289), ("Signal Fires", 254), ("Breakwater", 301)]),
    ("Wilhelmina Oduya", "Atlas of Small Things", 2024, "Indie", 48000, 24,
     ["#fefae0", "#606c38", "#bc6c25"], "dots",
     [("Atlas", 221), ("Small Things", 243), ("Cartography", 207),
      ("Pocket Compass", 189), ("Fold Lines", 254)]),
    ("Ilse Varga Trio", "Blue Hour Sessions", 2021, "Jazz", 96000, 24,
     ["#0a2342", "#2ca58d", "#84bc9c"], "moon",
     [("Blue Hour", 377), ("Rain on Tin", 329), ("Common Time", 291),
      ("The Last Tram", 412)]),
    ("Mara Quell", "Meridian", 2020, "Electronic", 44100, 16,
     ["#22223b", "#9a8c98", "#f2e9e4"], "rings",
     [("Meridian", 287), ("Polar", 241), ("Equinox", 309), ("Drift Ice", 266)]),
]

# Synced lyrics for one track, to show the lyrics view.
LYRICS = ("Amaru Lenz", "Saffron Hours", 1, """\
[00:12.00]The light comes slow across the floor
[00:18.50]A yellow line beneath the door
[00:25.00]You hum along to something old
[00:31.50]And all the room is turning gold
[00:38.00]
[00:40.00]Oh, saffron hours
[00:44.50]Stay a little longer
[00:49.00]Oh, saffron hours
[00:53.50]Every minute stronger
[01:00.00]
[01:02.00]The kettle sings, the city sighs
[01:08.50]The evening settles in your eyes
[01:15.00]We never said we'd stay this late
[01:21.50]But here we are, and here we wait
[01:28.00]
[01:30.00]Oh, saffron hours
[01:34.50]Stay a little longer
[01:39.00]Oh, saffron hours
[01:43.50]Every minute stronger
""")


def rgb(h):
    return tuple(int(h[i:i + 2], 16) for i in (1, 3, 5))


def mix(a, b, t):
    return tuple(int(x + (y - x) * t) for x, y in zip(a, b))


def cover(palette, motif, seed, size=1000):
    rnd = random.Random(seed)
    bg, mid, fg = (rgb(c) for c in palette)
    img = Image.new("RGB", (size, size))
    d = ImageDraw.Draw(img)
    for y in range(size):
        d.line([(0, y), (size, y)], fill=mix(bg, mid, (y / size) ** 1.6 * 0.7))
    s = size
    if motif == "rings":
        cx, cy = s * 0.62, s * 0.42
        for i in range(14, 0, -1):
            r = i * s * 0.045
            d.ellipse([cx - r, cy - r, cx + r, cy + r],
                      outline=mix(mid, fg, i / 14), width=max(3, s // 160))
    elif motif == "hills":
        for i in range(5):
            base = s * (0.45 + i * 0.12)
            pts = [(0, s)]
            for x in range(0, s + 1, s // 50):
                pts.append((x, base + math.sin(x / s * math.pi * (1.5 + i * 0.4) + i) * s * 0.05))
            pts.append((s, s))
            d.polygon(pts, fill=mix(mid, fg, i / 5))
        d.ellipse([s * 0.65, s * 0.15, s * 0.8, s * 0.3], fill=fg)
    elif motif == "moon":
        d.ellipse([s * 0.3, s * 0.18, s * 0.7, s * 0.58], fill=fg)
        d.ellipse([s * 0.38, s * 0.14, s * 0.78, s * 0.54], fill=mix(bg, mid, 0.25))
        for i in range(8):
            y = s * (0.7 + i * 0.035)
            d.line([(s * 0.1, y), (s * 0.9, y)], fill=mix(mid, fg, 0.3 + i * 0.05), width=s // 200)
    elif motif == "grid":
        n = 7
        for i in range(n):
            for j in range(n):
                c = mix(mid, fg, rnd.random())
                x0, y0 = s * (0.12 + i * 0.11), s * (0.12 + j * 0.11)
                d.rounded_rectangle([x0, y0, x0 + s * 0.09, y0 + s * 0.09], radius=s // 60, fill=c)
    elif motif == "circles":
        for _ in range(9):
            r = rnd.uniform(0.06, 0.22) * s
            x, y = rnd.uniform(0.15, 0.85) * s, rnd.uniform(0.15, 0.85) * s
            d.ellipse([x - r, y - r, x + r, y + r], fill=mix(mid, fg, rnd.random()))
    elif motif == "waves":
        for i in range(24):
            pts = [(x, s * (0.25 + i * 0.025) + math.sin(x / s * 6 + i * 0.4) * s * 0.04)
                   for x in range(0, s + 1, 10)]
            d.line(pts, fill=mix(mid, fg, i / 24), width=max(2, s // 300))
    elif motif == "stripes":
        for i in range(-10, 20):
            x = i * s * 0.08
            d.polygon([(x, s), (x + s * 0.04, s), (x + s * 0.54, 0), (x + s * 0.5, 0)],
                      fill=mid if i % 2 else fg)
    elif motif == "sun":
        cx, cy = s / 2, s * 0.55
        for i in range(36):
            a = i / 36 * 2 * math.pi
            d.line([(cx, cy), (cx + math.cos(a) * s, cy + math.sin(a) * s)],
                   fill=mix(mid, bg, 0.4), width=s // 70)
        d.ellipse([cx - s * 0.22, cy - s * 0.22, cx + s * 0.22, cy + s * 0.22], fill=fg)
    elif motif == "triangles":
        for _ in range(14):
            x, y = rnd.uniform(0, s), rnd.uniform(0, s)
            r = rnd.uniform(0.05, 0.2) * s
            d.polygon([(x, y - r), (x + r, y + r * 0.8), (x - r, y + r * 0.8)],
                      outline=mix(mid, fg, rnd.random()), width=s // 150)
    elif motif == "dots":
        for i in range(12):
            for j in range(12):
                r = s * 0.012 * (1 + math.sin(i * 0.7 + j * 0.5) + 1)
                x, y = s * (0.08 + i * 0.077), s * (0.08 + j * 0.077)
                d.ellipse([x - r, y - r, x + r, y + r], fill=mix(mid, fg, (i + j) / 22))
    return img.filter(ImageFilter.GaussianBlur(0.6))


def run(*args):
    subprocess.run(args, check=True, stdin=subprocess.DEVNULL,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def main():
    root = Path(sys.argv[1]).resolve()
    if root.exists():
        shutil.rmtree(root)
    out = root / "home" / "Music"
    make_music(out)
    make_data(root / "data", out)


def make_data(data, music):
    cli = Path("target/release/kyumus-cli").resolve()

    def kyumus(*args):
        subprocess.run([cli, "--data-dir", data, *args], check=True,
                       stdout=subprocess.DEVNULL)

    kyumus("library", "add", music)
    kyumus("library", "scan")
    kyumus("playlist", "smart", "Hi-Res Added This Month",
          "--format", "hi-res", "--days", "30")
    m3u = data / "Sunday Morning.m3u8"
    m3u.write_text("#EXTM3U\n" + "".join(f"{music / p}\n" for p in [
        "Amaru Lenz/Saffron Hours/02. Slow Gold.flac",
        "The Ninefold Choir/Salt & Cedar/04. Lantern Song.flac",
        "Ilse Varga Trio/Blue Hour Sessions/01. Blue Hour.flac",
        "Wilhelmina Oduya/Atlas of Small Things/03. Cartography.flac",
        "Teodor Halm/Glass Orchard/03. Frost on Apples.flac",
        "Juniper Kestrel/Paper Moons/04. Small Hours.flac",
        "Mara Quell/Meridian/02. Polar.flac",
        "Amaru Lenz/Saffron Hours/05. Evening Kind.flac",
    ]))
    kyumus("playlist", "import", m3u)
    m3u.unlink()
    # The queue: Saffron Hours, paused in the first chorus. Null output, so
    # nothing ever plays.
    db = sqlite3.connect(data / "library.db")
    queue = [r[0] for r in db.execute(
        "SELECT id FROM tracks WHERE path LIKE ? ORDER BY path",
        (f"{music}/Amaru Lenz/Saffron Hours/%",))]
    (data / "player.json").write_text(json.dumps({
        "settings": {"output": "null", "replaygain": "off", "volume": 1.0,
                     "repeat": "off", "lyrics_online": False},
        "queue": queue, "index": 0, "position_ms": 46500,
    }))
    # A paired phone with a few albums and a playlist sent, for the Phone
    # page. Screenshots run without the sync server, so it stays as here:
    # last synced an hour ago, with room to spare.
    now = int(time.time())
    db.execute(
        "INSERT INTO sync_phones (id, name, paired_at, last_sync_at, copies, free_bytes)"
        " VALUES ('demo-phone', 'Pocket', ?, ?, 'cd', ?)",
        (now - 30 * 86400, now - 3600, 41 * 1024**3))
    for album in ["Saffron Hours", "Night Ferry", "Paper Moons", "Glass Orchard"]:
        db.execute(
            "INSERT INTO sync_entries (phone_id, kind, ref, added_at)"
            " SELECT 'demo-phone', 'album', key, ? FROM albums WHERE title = ?",
            (now - 7 * 86400, album))
    # A playlist's sync ID is made when it is first sent, as Kyumus does.
    db.execute("UPDATE playlists SET sync_id = lower(hex(randomblob(16)))"
               " WHERE name = 'Sunday Morning' AND sync_id IS NULL")
    db.execute(
        "INSERT INTO sync_entries (phone_id, kind, ref, added_at)"
        " SELECT 'demo-phone', 'playlist', sync_id, ? FROM playlists WHERE name = 'Sunday Morning'",
        (now - 7 * 86400,))
    db.commit()


def make_music(out):
    for n, (artist, album, year, genre, rate, bits, palette, motif, tracks) in enumerate(ALBUMS):
        folder = out / artist / album
        folder.mkdir(parents=True)
        art = folder / "cover.jpg"
        cover(palette, motif, n).save(art, quality=90)
        for i, (title, secs) in enumerate(tracks, 1):
            tags = {
                "ARTIST": artist, "ALBUMARTIST": artist, "ALBUM": album,
                "TITLE": title, "TRACKNUMBER": str(i), "TRACKTOTAL": str(len(tracks)),
                "DATE": str(year), "GENRE": genre,
            }
            if genre == "Classical":
                tags["COMPOSER"] = "Anselm Brecht"
            stem = folder / f"{i:02d}. {title}"
            # -t after the inputs, so it limits the output, not the next input.
            src = ["-f", "lavfi", "-i", f"anullsrc=r={rate}:cl=stereo"]
            length = ["-t", str(secs)]
            if bits == 0:
                meta = sum((["-metadata", f"{k.lower()}={v}"] for k, v in tags.items()), [])
                meta = [m.replace("albumartist=", "album_artist=").replace("tracknumber=", "track=")
                        for m in meta]
                run("ffmpeg", "-y", *src, "-i", str(art), "-map", "0:a", "-map", "1:v",
                    "-c:a", "libmp3lame", "-b:a", "320k", "-c:v", "copy", "-id3v2_version", "3",
                    "-metadata:s:v", "comment=Cover (front)", *meta, *length, f"{stem}.mp3")
                continue
            fmt = ["-sample_fmt", "s16"] if bits == 16 else ["-sample_fmt", "s32", "-bits_per_raw_sample", "24"]
            flac = f"{stem}.flac"
            run("ffmpeg", "-y", *src, *length, *fmt, "-c:a", "flac", flac)
            run("metaflac", "--remove-all-tags",
                *(f"--set-tag={k}={v}" for k, v in tags.items()),
                f"--import-picture-from={art}", flac)
            if (artist, album, i) == LYRICS[:3]:
                Path(f"{stem}.lrc").write_text(LYRICS[3])
        print(f"{artist} – {album}")


if __name__ == "__main__":
    main()
