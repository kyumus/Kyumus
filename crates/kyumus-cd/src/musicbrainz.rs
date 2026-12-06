//! MusicBrainz: find the releases a disc belongs to (by disc ID, or by its
//! table of contents), and fetch one release's full details: label,
//! catalogue number, barcode, dates, and credits down to each recording.
//! Only the disc ID and TOC are sent.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::disc::Disc;
use crate::ids;
use crate::meta::{AlbumMeta, Credit, MusicBrainzIds, TrackMeta};
use crate::{Error, Result};

const API: &str = "https://musicbrainz.org/ws/2";
/// MusicBrainz asks for an application name, version and a contact URL.
const USER_AGENT: &str = concat!(
    "Kyumus/",
    env!("CARGO_PKG_VERSION"),
    " ( https://github.com/kyumus/Kyumus )"
);

/// MusicBrainz allows one request a second per client.
static LAST: Mutex<Option<Instant>> = Mutex::new(None);

fn get(path: &str, query: &[(&str, &str)]) -> Result<Option<String>> {
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(t) = *last {
            let wait = Duration::from_millis(1100).saturating_sub(t.elapsed());
            std::thread::sleep(wait);
        }
        *last = Some(Instant::now());
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .user_agent(USER_AGENT)
        .timeout_global(Some(Duration::from_secs(30)))
        .http_status_as_error(false)
        .build()
        .new_agent();
    let mut attempt = 0u64;
    loop {
        let mut req = agent.get(format!("{API}/{path}"));
        for (k, v) in query {
            req = req.query(*k, *v);
        }
        let mut r = req
            .query("fmt", "json")
            .call()
            .map_err(|e| Error::Net(format!("MusicBrainz: {e}")))?;
        match r.status().as_u16() {
            200 => {
                return r
                    .body_mut()
                    .read_to_string()
                    .map(Some)
                    .map_err(|e| Error::Net(e.to_string()));
            }
            404 => return Ok(None),
            // Busy, or asking us to slow down: wait as long as it says.
            // Back off 2, 4, 8, 16, 30 s (about a minute in all).
            503 | 429 if attempt < 5 => {
                let asked = r
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.trim().parse::<u64>().ok())
                    .unwrap_or(0);
                let backoff = (2u64 << attempt).min(30);
                attempt += 1;
                std::thread::sleep(Duration::from_secs(asked.clamp(backoff, 60)));
            }
            503 | 429 => return Err(Error::Busy),
            code => return Err(Error::Net(format!("MusicBrainz: http status: {code}"))),
        }
    }
}

fn parse<T: for<'de> Deserialize<'de>>(body: &str) -> Result<T> {
    serde_json::from_str(body).map_err(|e| Error::Net(format!("MusicBrainz: {e}")))
}

// ---- JSON ----

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "kebab-case")]
struct JArtist {
    id: String,
    name: String,
    sort_name: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct JCredit {
    name: String,
    joinphrase: String,
    artist: JArtist,
}

fn credit_name(c: &[JCredit]) -> String {
    c.iter()
        .map(|c| format!("{}{}", c.name, c.joinphrase))
        .collect()
}

fn credit_sort(c: &[JCredit]) -> String {
    c.iter()
        .map(|c| format!("{}{}", c.artist.sort_name, c.joinphrase))
        .collect()
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "kebab-case")]
struct JLabelInfo {
    catalog_number: Option<String>,
    label: Option<JNamed>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct JNamed {
    id: String,
    name: String,
    title: String,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "kebab-case")]
struct JReleaseGroup {
    id: String,
    primary_type: Option<String>,
    secondary_types: Vec<String>,
    first_release_date: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct JDisc {
    id: String,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "kebab-case")]
struct JRelation {
    #[serde(rename = "type")]
    kind: String,
    target_type: String,
    attributes: Vec<String>,
    begin: Option<String>,
    artist: Option<JArtist>,
    place: Option<JNamed>,
    label: Option<JNamed>,
    work: Option<JWork>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct JWork {
    title: String,
    relations: Vec<JRelation>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "kebab-case")]
struct JRecording {
    id: String,
    title: String,
    isrcs: Vec<String>,
    artist_credit: Vec<JCredit>,
    relations: Vec<JRelation>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "kebab-case")]
struct JTrack {
    id: String,
    number: String,
    position: u32,
    title: String,
    artist_credit: Vec<JCredit>,
    recording: JRecording,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "kebab-case")]
struct JMedium {
    position: u32,
    format: Option<String>,
    title: String,
    track_count: u32,
    discs: Vec<JDisc>,
    tracks: Vec<JTrack>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "kebab-case")]
struct JTextRep {
    language: Option<String>,
    script: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "kebab-case")]
struct JRelease {
    id: String,
    title: String,
    status: Option<String>,
    date: Option<String>,
    country: Option<String>,
    barcode: Option<String>,
    disambiguation: String,
    packaging: Option<String>,
    asin: Option<String>,
    artist_credit: Vec<JCredit>,
    label_info: Vec<JLabelInfo>,
    release_group: JReleaseGroup,
    media: Vec<JMedium>,
    relations: Vec<JRelation>,
    text_representation: JTextRep,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct JDiscLookup {
    releases: Vec<JRelease>,
}

// ---- lookup ----

/// A release the disc may belong to, for the user to choose from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub date: Option<String>,
    pub country: Option<String>,
    pub labels: Vec<String>,
    pub catalog_numbers: Vec<String>,
    pub barcode: Option<String>,
    pub format: Option<String>,
    pub edition: Option<String>,
    /// Which disc of the release this is, and of how many.
    pub disc: (u32, u32),
    /// Matched by exact disc ID (rather than a similar TOC).
    pub exact: bool,
}

fn nonempty(s: Option<String>) -> Option<String> {
    s.filter(|s| !s.trim().is_empty())
}

/// Find releases with this disc: by disc ID, then by a similar TOC.
pub fn lookup(disc: &Disc) -> Result<Vec<Candidate>> {
    let id = ids::musicbrainz(&disc.toc);
    let toc = ids::musicbrainz_toc(&disc.toc).replace('+', " ");
    let Some(body) = get(
        &format!("discid/{id}"),
        &[
            ("toc", &toc),
            ("cdstubs", "no"),
            ("inc", "artist-credits labels release-groups"),
        ],
    )?
    else {
        return Ok(Vec::new());
    };
    let found: JDiscLookup = parse(&body)?;
    let audio = disc.toc.audio_tracks().count() as u32;
    Ok(found
        .releases
        .into_iter()
        .map(|r| {
            let total = r.media.len() as u32;
            let exact_medium = r.media.iter().find(|m| m.discs.iter().any(|d| d.id == id));
            let medium = exact_medium.or_else(|| r.media.iter().find(|m| m.track_count == audio));
            Candidate {
                exact: exact_medium.is_some(),
                disc: (medium.map_or(1, |m| m.position), total.max(1)),
                format: medium.and_then(|m| m.format.clone()),
                id: r.id,
                title: r.title,
                artist: credit_name(&r.artist_credit),
                date: nonempty(r.date),
                country: nonempty(r.country),
                labels: r
                    .label_info
                    .iter()
                    .filter_map(|l| l.label.as_ref().map(|l| l.name.clone()))
                    .collect(),
                catalog_numbers: r
                    .label_info
                    .iter()
                    .filter_map(|l| nonempty(l.catalog_number.clone()))
                    .collect(),
                barcode: nonempty(r.barcode),
                edition: nonempty(Some(r.disambiguation)),
            }
        })
        .collect())
}

/// Turn MusicBrainz relationships into credits.
fn credits(rels: &[JRelation], out: &mut Vec<Credit>) {
    for r in rels {
        let detail = (!r.attributes.is_empty()).then(|| r.attributes.join(", "));
        match r.target_type.as_str() {
            "artist" => {
                if let Some(a) = &r.artist {
                    out.push(Credit::new(&r.kind, &a.name, detail));
                }
            }
            // "recorded at", "mixed at", "mastered at": studios.
            "place" => {
                if let Some(p) = &r.place {
                    let when = r.begin.clone();
                    out.push(Credit::new(&r.kind, &p.name, when));
                }
            }
            "label" => {
                if let Some(l) = &r.label {
                    out.push(Credit::new(&r.kind, &l.name, detail));
                }
            }
            _ => {}
        }
    }
}

/// Fetch a release's full details and map them onto the disc's tracks.
pub fn release(id: &str, disc: &Disc) -> Result<AlbumMeta> {
    let body = get(
        &format!("release/{id}"),
        &[(
            "inc",
            "artist-credits labels recordings release-groups isrcs discids media \
             artist-rels place-rels label-rels recording-rels work-rels \
             recording-level-rels work-level-rels",
        )],
    )?
    .ok_or_else(|| Error::Net("MusicBrainz has no such release".into()))?;
    let r: JRelease = parse(&body)?;
    let disc_id = ids::musicbrainz(&disc.toc);
    let audio = disc.toc.audio_tracks().count();
    let medium = r
        .media
        .iter()
        .find(|m| m.discs.iter().any(|d| d.id == disc_id))
        .or_else(|| r.media.iter().find(|m| m.tracks.len() == audio))
        .ok_or_else(|| Error::Net("this release has no disc like the one in the drive".into()))?;

    let mut album_credits = Vec::new();
    credits(&r.relations, &mut album_credits);
    let numbers: Vec<u8> = disc.toc.audio_tracks().map(|t| t.number).collect();
    let tracks = medium
        .tracks
        .iter()
        .zip(&numbers)
        .map(|(t, &number)| {
            let rec = &t.recording;
            let mut track_credits = Vec::new();
            credits(&rec.relations, &mut track_credits);
            let mut composers = Vec::new();
            let mut lyricists = Vec::new();
            let mut work = None;
            let mut recorded = None;
            for rel in &rec.relations {
                if rel.kind == "performance"
                    && let Some(w) = &rel.work
                {
                    work.get_or_insert_with(|| w.title.clone());
                    for wr in &w.relations {
                        let Some(a) = &wr.artist else { continue };
                        match wr.kind.as_str() {
                            "composer" | "writer" if !composers.contains(&a.name) => {
                                composers.push(a.name.clone());
                            }
                            "lyricist" if !lyricists.contains(&a.name) => {
                                lyricists.push(a.name.clone());
                            }
                            "arranger" | "orchestrator" => {
                                track_credits.push(Credit::new(&wr.kind, &a.name, None));
                            }
                            _ => {}
                        }
                    }
                }
                if (rel.kind == "recorded at" || rel.kind == "recording")
                    && let Some(b) = &rel.begin
                {
                    recorded.get_or_insert_with(|| b.clone());
                }
            }
            let credit = if t.artist_credit.is_empty() {
                &rec.artist_credit
            } else {
                &t.artist_credit
            };
            TrackMeta {
                number,
                title: if t.title.is_empty() {
                    rec.title.clone()
                } else {
                    t.title.clone()
                },
                artist: credit_name(credit),
                isrc: rec.isrcs.first().cloned(),
                composers,
                lyricists,
                work,
                recorded,
                credits: track_credits,
                musicbrainz_recording: Some(rec.id.clone()),
                musicbrainz_track: Some(t.id.clone()),
                musicbrainz_artists: credit.iter().map(|c| c.artist.id.clone()).collect(),
                preemphasis: false,
            }
        })
        .collect();

    let rg = &r.release_group;
    let mut release_type = rg.primary_type.clone().map(|t| t.to_lowercase());
    if let Some(t) = &mut release_type {
        for s in &rg.secondary_types {
            t.push_str(&format!("; {}", s.to_lowercase()));
        }
    }
    let mut meta = AlbumMeta {
        title: r.title.clone(),
        artist: credit_name(&r.artist_credit),
        artist_sort: Some(credit_sort(&r.artist_credit)).filter(|s| !s.is_empty()),
        date: nonempty(r.date.clone()),
        original_date: nonempty(rg.first_release_date.clone()),
        country: nonempty(r.country.clone()),
        labels: r
            .label_info
            .iter()
            .filter_map(|l| l.label.as_ref().map(|l| l.name.clone()))
            .collect(),
        catalog_numbers: r
            .label_info
            .iter()
            .filter_map(|l| nonempty(l.catalog_number.clone()))
            .collect(),
        barcode: nonempty(r.barcode.clone()),
        media: medium.format.clone(),
        release_type,
        status: r.status.clone().map(|s| s.to_lowercase()),
        edition: nonempty(Some(r.disambiguation.clone())),
        packaging: r.packaging.clone().filter(|p| p != "None"),
        language: r.text_representation.language.clone(),
        script: r.text_representation.script.clone(),
        asin: nonempty(r.asin.clone()),
        disc_number: medium.position,
        disc_total: r.media.len() as u32,
        disc_title: nonempty(Some(medium.title.clone())),
        credits: album_credits,
        musicbrainz: Some(MusicBrainzIds {
            release: r.id.clone(),
            release_group: Some(rg.id.clone()).filter(|s| !s.is_empty()),
            album_artists: r
                .artist_credit
                .iter()
                .map(|c| c.artist.id.clone())
                .collect(),
        }),
        tracks,
        ..AlbumMeta::default()
    };
    meta.merge_disc(disc);
    Ok(meta)
}

/// The MusicBrainz page for adding this disc to a release, prefilled with
/// its TOC. Kyumus only opens it; the user submits.
/// The Discogs release a MusicBrainz release links to, if it has a link.
/// Sends only the release ID.
pub fn discogs_release(id: &str) -> Result<Option<u64>> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Links {
        relations: Vec<Link>,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Link {
        url: Option<Url>,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Url {
        resource: String,
    }
    let Some(body) = get(&format!("release/{id}"), &[("inc", "url-rels")])? else {
        return Ok(None);
    };
    let links: Links = parse(&body)?;
    Ok(links
        .relations
        .iter()
        .filter_map(|r| r.url.as_ref())
        .find_map(|u| discogs_release_id(&u.resource)))
}

/// `https://www.discogs.com/release/1873013` (or `/release/1873013-Title`) → 1873013.
fn discogs_release_id(url: &str) -> Option<u64> {
    let rest = url.split_once("discogs.com/")?.1;
    let rest = rest.strip_prefix("release/")?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

pub fn submit_url(disc: &Disc) -> String {
    format!(
        "https://musicbrainz.org/cdtoc/attach?id={}&tracks={}&toc={}",
        ids::musicbrainz(&disc.toc),
        disc.toc.audio_tracks().count(),
        ids::musicbrainz_toc(&disc.toc)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_discogs_links() {
        assert_eq!(
            discogs_release_id("https://www.discogs.com/release/1873013"),
            Some(1873013)
        );
        assert_eq!(
            discogs_release_id("https://www.discogs.com/release/42-Some-Title"),
            Some(42)
        );
        assert_eq!(
            discogs_release_id("https://www.discogs.com/master/10362"),
            None
        );
        assert_eq!(discogs_release_id("https://example.com/release/1"), None);
    }

    #[test]
    fn parses_a_release_with_credits() {
        let body = r#"{
          "id": "r1", "title": "Album", "date": "1972-03", "country": "GB",
          "barcode": "", "disambiguation": "first pressing", "packaging": "Jewel Case",
          "artist-credit": [{"name": "Band", "joinphrase": "", "artist": {"id": "a1", "name": "Band", "sort-name": "Band, The"}}],
          "label-info": [{"catalog-number": "ABC 123", "label": {"id": "l1", "name": "Label"}}],
          "release-group": {"id": "g1", "primary-type": "Album", "secondary-types": ["Live"], "first-release-date": "1971"},
          "relations": [{"type": "producer", "target-type": "artist", "attributes": [], "artist": {"id": "p", "name": "Prod", "sort-name": "Prod"}},
                        {"type": "recorded at", "target-type": "place", "begin": "1971-06", "place": {"id": "s", "name": "Studio"}}],
          "media": [{"position": 1, "format": "CD", "title": "", "track-count": 1, "discs": [{"id": "x"}],
            "tracks": [{"id": "t1", "number": "1", "position": 1, "title": "Song", "artist-credit": [],
              "recording": {"id": "rec1", "title": "Song", "isrcs": ["GBAAA7100001"], "artist-credit": [{"name": "Band", "joinphrase": "", "artist": {"id": "a1", "name": "Band", "sort-name": "Band, The"}}],
                "relations": [{"type": "instrument", "target-type": "artist", "attributes": ["bass guitar"], "artist": {"id": "m", "name": "Player", "sort-name": "Player"}},
                              {"type": "performance", "target-type": "work", "attributes": [], "work": {"title": "Song", "relations": [
                                 {"type": "composer", "target-type": "artist", "attributes": [], "artist": {"id": "c", "name": "Writer", "sort-name": "Writer"}}]}}]}}]}]
        }"#;
        let r: JRelease = parse(body).unwrap();
        assert_eq!(r.label_info[0].catalog_number.as_deref(), Some("ABC 123"));
        let mut c = Vec::new();
        credits(&r.relations, &mut c);
        assert_eq!(c[0], Credit::new("producer", "Prod", None));
        assert_eq!(
            c[1],
            Credit::new("recorded at", "Studio", Some("1971-06".into()))
        );
        let rec = &r.media[0].tracks[0].recording;
        let mut tc = Vec::new();
        credits(&rec.relations, &mut tc);
        assert_eq!(
            tc,
            [Credit::new(
                "instrument",
                "Player",
                Some("bass guitar".into())
            )]
        );
        assert_eq!(credit_sort(&r.artist_credit), "Band, The");
    }
}
