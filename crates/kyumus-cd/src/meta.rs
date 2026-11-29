//! An album's details for tagging a rip: from the disc itself (CD-Text,
//! ISRCs, catalogue number), from a MusicBrainz release, or typed in.

use serde::{Deserialize, Serialize};

use crate::disc::Disc;

/// Who did what: "producer", "engineer", "mix", "mastering", "recorded at",
/// "instrument" with the instrument as `detail`, and so on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credit {
    pub role: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl Credit {
    pub fn new(role: &str, name: &str, detail: Option<String>) -> Self {
        Self {
            role: role.to_owned(),
            name: name.to_owned(),
            detail: detail.filter(|d| !d.is_empty()),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MusicBrainzIds {
    pub release: String,
    pub release_group: Option<String>,
    pub album_artists: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackMeta {
    /// Track number on the disc.
    pub number: u8,
    pub title: String,
    pub artist: String,
    pub isrc: Option<String>,
    pub composers: Vec<String>,
    pub lyricists: Vec<String>,
    pub work: Option<String>,
    /// Recording dates, as MusicBrainz gives them (`1972-05`).
    pub recorded: Option<String>,
    pub credits: Vec<Credit>,
    pub musicbrainz_recording: Option<String>,
    pub musicbrainz_track: Option<String>,
    pub musicbrainz_artists: Vec<String>,
    pub preemphasis: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumMeta {
    pub title: String,
    pub artist: String,
    pub artist_sort: Option<String>,
    /// This release's date.
    pub date: Option<String>,
    /// When the album first came out (any release of it).
    pub original_date: Option<String>,
    pub country: Option<String>,
    pub labels: Vec<String>,
    pub catalog_numbers: Vec<String>,
    pub barcode: Option<String>,
    /// "CD", "Enhanced CD", "HDCD", …
    pub media: Option<String>,
    pub release_type: Option<String>,
    pub status: Option<String>,
    /// What sets this release apart ("remastered", "first pressing", …).
    pub edition: Option<String>,
    pub packaging: Option<String>,
    pub language: Option<String>,
    pub script: Option<String>,
    pub asin: Option<String>,
    pub genre: Option<String>,
    pub comment: Option<String>,
    pub disc_number: u32,
    pub disc_total: u32,
    pub disc_title: Option<String>,
    /// Release-wide credits: producers, engineers, studios.
    pub credits: Vec<Credit>,
    pub musicbrainz: Option<MusicBrainzIds>,
    pub musicbrainz_disc_id: String,
    pub tracks: Vec<TrackMeta>,
}

impl AlbumMeta {
    /// What the disc says about itself: CD-Text, ISRCs, catalogue number
    /// and flags. Fills gaps with "Unknown Album" and "Track N".
    pub fn from_disc(disc: &Disc) -> Self {
        let t = &disc.cdtext;
        let artist = t
            .performer
            .clone()
            .unwrap_or_else(|| "Unknown Artist".into());
        let mut credits = Vec::new();
        if let Some(a) = &t.arranger {
            credits.push(Credit::new("arranger", a, None));
        }
        let tracks = disc
            .toc
            .audio_tracks()
            .map(|track| {
                let n = track.number;
                let tt = disc.track_cdtext.get(&n);
                let field =
                    |f: fn(&crate::CdText) -> &Option<String>| tt.and_then(|t| f(t).clone());
                let mut composers: Vec<String> = Vec::new();
                for c in [field(|t| &t.composer), field(|t| &t.songwriter)]
                    .into_iter()
                    .flatten()
                {
                    if !composers.contains(&c) {
                        composers.push(c);
                    }
                }
                let mut credits = Vec::new();
                if let Some(a) = field(|t| &t.arranger) {
                    credits.push(Credit::new("arranger", &a, None));
                }
                TrackMeta {
                    number: n,
                    title: field(|t| &t.title).unwrap_or_else(|| format!("Track {n}")),
                    artist: field(|t| &t.performer).unwrap_or_else(|| artist.clone()),
                    isrc: disc.isrcs.get(&n).cloned().or_else(|| field(|t| &t.isrc)),
                    composers,
                    credits,
                    preemphasis: track.preemphasis == Some(true),
                    ..TrackMeta::default()
                }
            })
            .collect();
        Self {
            title: t.title.clone().unwrap_or_else(|| "Unknown Album".into()),
            artist,
            barcode: disc.mcn.clone().or_else(|| t.upc_ean.clone()),
            media: Some(
                if disc.toc.audio_tracks().count() < disc.toc.tracks.len() {
                    "Enhanced CD"
                } else {
                    "CD"
                }
                .into(),
            ),
            genre: t.genre.clone(),
            comment: t.message.clone(),
            disc_number: 1,
            disc_total: 1,
            credits,
            musicbrainz_disc_id: crate::ids::musicbrainz(&disc.toc),
            tracks,
            ..Self::default()
        }
    }

    /// Take what the disc knows for certain (its own ISRCs, catalogue
    /// number and flags) over what a database says.
    pub fn merge_disc(&mut self, disc: &Disc) {
        if let Some(mcn) = &disc.mcn {
            self.barcode = Some(mcn.clone());
        }
        for t in &mut self.tracks {
            if let Some(isrc) = disc.isrcs.get(&t.number) {
                t.isrc = Some(isrc.clone());
            }
            t.preemphasis = disc
                .toc
                .track(t.number)
                .is_some_and(|d| d.preemphasis == Some(true));
        }
        self.musicbrainz_disc_id = crate::ids::musicbrainz(&disc.toc);
    }

    /// The year, for folder names: from the original date if known.
    pub fn year(&self) -> Option<&str> {
        self.original_date
            .as_deref()
            .or(self.date.as_deref())
            .and_then(|d| d.get(..4))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::CdText;
    use crate::disc::tests::toc;

    #[test]
    fn from_disc_uses_cdtext_and_isrcs() {
        let mut track_cdtext = BTreeMap::new();
        track_cdtext.insert(
            2,
            CdText {
                title: Some("Second".into()),
                composer: Some("A. Writer".into()),
                ..CdText::default()
            },
        );
        let disc = Disc {
            toc: toc(&[0, 1000], 2000),
            mcn: Some("5012345678900".into()),
            isrcs: BTreeMap::from([(1, "GBAAA7200001".into())]),
            cdtext: CdText {
                title: Some("Album".into()),
                performer: Some("Band".into()),
                ..CdText::default()
            },
            track_cdtext,
            drive: None,
        };
        let m = AlbumMeta::from_disc(&disc);
        assert_eq!(m.title, "Album");
        assert_eq!(m.barcode.as_deref(), Some("5012345678900"));
        assert_eq!(m.tracks[0].title, "Track 1");
        assert_eq!(m.tracks[0].artist, "Band");
        assert_eq!(m.tracks[0].isrc.as_deref(), Some("GBAAA7200001"));
        assert_eq!(m.tracks[1].title, "Second");
        assert_eq!(m.tracks[1].composers, ["A. Writer"]);
    }
}
