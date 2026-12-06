//! What a CD is worth to collectors, from [Discogs](https://www.discogs.com).
//!
//! Finds the exact release (through the MusicBrainz release's link to
//! Discogs, else by barcode or catalogue number) and reads its community
//! have/want counts and marketplace figures. Needs the user's own Discogs
//! token: the API refuses requests without one.
//!
//! Discogs' API terms allow showing this data only while it is less than six
//! hours old, beside a "Data provided by Discogs" link to the release, and
//! not storing it longer than needed. Nothing here stores anything; callers
//! must not either (see [`Report::fetched`]).

use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::{Error, Result};

const API: &str = "https://api.discogs.com";
/// Discogs asks for a User-Agent naming the application.
const USER_AGENT: &str = concat!(
    "Kyumus/",
    env!("CARGO_PKG_VERSION"),
    " +https://github.com/kyumus/Kyumus"
);
/// How long a report may be shown (Discogs API terms).
pub const MAX_AGE: Duration = Duration::from_secs(6 * 60 * 60);

/// What identifies the album's physical release, read from its tags.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReleaseIds {
    pub musicbrainz: Option<String>,
    pub barcode: Option<String>,
    pub catalogue_number: Option<String>,
}

/// A possible match from a search.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub id: u64,
    pub title: String,
    pub year: Option<String>,
    pub country: Option<String>,
    pub format: String,
    pub catalogue_number: Option<String>,
}

#[derive(Debug, Clone)]
pub enum Outcome {
    Found(Box<Report>),
    /// Several releases match: let the user pick.
    Choose(Vec<Candidate>),
    NotFound,
}

/// One release's figures, as fetched.
#[derive(Debug, Clone)]
pub struct Report {
    pub id: u64,
    pub title: String,
    /// The release's page on discogs.com, for the required credit link.
    pub url: String,
    pub year: Option<u32>,
    pub country: Option<String>,
    pub format: String,
    pub have: u32,
    pub want: u32,
    /// Average out of 5, and how many rated.
    pub rating: Option<(f64, u32)>,
    pub for_sale: u32,
    /// Lowest asking price and its currency.
    pub lowest_price: Option<(f64, String)>,
    pub desirability: Desirability,
    /// When this was fetched: don't show it after [`MAX_AGE`].
    pub fetched: Instant,
}

impl Report {
    pub fn is_fresh(&self) -> bool {
        self.fetched.elapsed() < MAX_AGE
    }
}

/// A 0–10 score mixing how sought-after a release is with how hard it is to
/// buy and what it sells for. The parts are kept so the score can be
/// explained.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Desirability {
    pub score: f64,
    /// Want/have, 0–1: 1 when twice as many want it as have it.
    pub demand: f64,
    /// 0–1: 1 when no copies are for sale, 0 when copies for sale reach
    /// 5% of the people who have it. 0 when nobody has or wants it.
    pub scarcity: f64,
    /// Lowest price on a log scale, 0–1: 0 at 3 or less, 1 at 100 or more
    /// (in the account's currency). `None` when nothing is for sale.
    pub value: Option<f64>,
}

impl Desirability {
    pub fn new(have: u32, want: u32, for_sale: u32, lowest_price: Option<f64>) -> Self {
        let (have, want, for_sale) = (f64::from(have), f64::from(want), f64::from(for_sale));
        let demand = if have == 0.0 {
            if want > 0.0 { 1.0 } else { 0.0 }
        } else {
            (want / have).min(2.0) / 2.0
        };
        let scarcity = if have + want == 0.0 {
            0.0
        } else {
            1.0 - (for_sale / (have * 0.05).max(1.0)).min(1.0)
        };
        let value = lowest_price.map(|p| ((p / 3.0).ln() / (100.0f64 / 3.0).ln()).clamp(0.0, 1.0));
        // Weights 4:3:3; without a price, the other two share its weight.
        let score = match value {
            Some(v) => 4.0 * demand + 3.0 * scarcity + 3.0 * v,
            None => (4.0 * demand + 3.0 * scarcity) / 0.7,
        };
        Self {
            score: (score * 10.0).round() / 10.0,
            demand,
            scarcity,
            value,
        }
    }

    pub fn level(&self) -> Level {
        match self.score {
            s if s >= 6.5 => Level::High,
            s if s >= 3.5 => Level::Moderate,
            _ => Level::Low,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Low,
    Moderate,
    High,
}

/// Find the release and fetch its figures. The MusicBrainz link is tried
/// first (it names the exact pressing), then the barcode, then the
/// catalogue number, among CD releases.
pub fn lookup(token: &str, ids: &ReleaseIds) -> Result<Outcome> {
    if let Some(mb) = &ids.musicbrainz
        && let Some(id) = kyumus_cd::musicbrainz::discogs_release(mb)
            .map_err(|e| Error::Net(format!("MusicBrainz: {e}")))?
    {
        return report(token, id).map(|r| Outcome::Found(Box::new(r)));
    }
    let client = Client::new(token);
    let mut found = Vec::new();
    if let Some(b) = &ids.barcode {
        found = client.search(&[("barcode", b)])?;
    }
    if found.is_empty()
        && let Some(c) = &ids.catalogue_number
    {
        found = client.search(&[("catno", c)])?;
    }
    match found.len() {
        0 => Ok(Outcome::NotFound),
        1 => report(token, found[0].id).map(|r| Outcome::Found(Box::new(r))),
        _ => Ok(Outcome::Choose(found)),
    }
}

/// Fetch one release's figures.
pub fn report(token: &str, id: u64) -> Result<Report> {
    let client = Client::new(token);
    let r: JRelease = client.get(&format!("releases/{id}"), &[])?;
    let stats: JStats = client.get(&format!("marketplace/stats/{id}"), &[])?;
    let lowest_price = stats.lowest_price.map(|p| (p.value, p.currency));
    let for_sale = stats.num_for_sale.or(r.num_for_sale).unwrap_or(0);
    let rating = r
        .community
        .rating
        .filter(|r| r.count > 0)
        .map(|r| (r.average, r.count));
    Ok(Report {
        id,
        url: r
            .uri
            .filter(|u| u.starts_with("https://www.discogs.com/"))
            .unwrap_or_else(|| release_url(id)),
        title: r.title,
        year: r.year.filter(|y| *y > 0),
        country: r.country.filter(|c| !c.is_empty()),
        format: describe_formats(&r.formats),
        have: r.community.have,
        want: r.community.want,
        rating,
        for_sale,
        desirability: Desirability::new(
            r.community.have,
            r.community.want,
            for_sale,
            lowest_price.as_ref().map(|p| p.0),
        ),
        lowest_price,
        fetched: Instant::now(),
    })
}

pub fn release_url(id: u64) -> String {
    format!("https://www.discogs.com/release/{id}")
}

/// A Discogs website search for the release, for when the API finds none.
pub fn search_url(ids: &ReleaseIds, fallback: &str) -> String {
    let q = ids
        .barcode
        .as_deref()
        .or(ids.catalogue_number.as_deref())
        .unwrap_or(fallback);
    let mut url = String::from("https://www.discogs.com/search/?type=release&q=");
    for b in q.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                url.push(b as char)
            }
            _ => url.push_str(&format!("%{b:02X}")),
        }
    }
    url
}

struct Client {
    agent: ureq::Agent,
    auth: String,
}

impl Client {
    fn new(token: &str) -> Self {
        let agent = ureq::Agent::config_builder()
            .user_agent(USER_AGENT)
            .timeout_global(Some(Duration::from_secs(20)))
            .http_status_as_error(false)
            .build()
            .new_agent();
        Self {
            agent,
            auth: format!("Discogs token={}", token.trim()),
        }
    }

    fn get<T: for<'de> Deserialize<'de>>(&self, path: &str, query: &[(&str, &str)]) -> Result<T> {
        let mut req = self
            .agent
            .get(format!("{API}/{path}"))
            .header("Authorization", &self.auth);
        for (k, v) in query {
            req = req.query(*k, *v);
        }
        let mut r = req
            .call()
            .map_err(|e| Error::Net(format!("Discogs: {e}")))?;
        let status = r.status().as_u16();
        let body = r
            .body_mut()
            .read_to_string()
            .map_err(|e| Error::Net(format!("Discogs: {e}")))?;
        match status {
            200 => serde_json::from_str(&body)
                .map_err(|e| Error::Net(format!("Discogs sent something unexpected: {e}"))),
            401 | 403 => Err(Error::Net(
                "Discogs refused the token. Check it in Preferences.".into(),
            )),
            404 => Err(Error::Net("Discogs has no such release".into())),
            429 => Err(Error::Net(
                "Discogs asks to slow down: try again in a minute".into(),
            )),
            s => Err(Error::Net(format!("Discogs answered {s}"))),
        }
    }

    fn search(&self, by: &[(&str, &str)]) -> Result<Vec<Candidate>> {
        let mut query = vec![("type", "release"), ("format", "CD"), ("per_page", "10")];
        query.extend_from_slice(by);
        let s: JSearch = self.get("database/search", &query)?;
        Ok(s.results
            .into_iter()
            .map(|r| Candidate {
                id: r.id,
                title: r.title,
                year: r.year.filter(|y| !y.is_empty()),
                country: r.country.filter(|c| !c.is_empty()),
                format: r.format.join(", "),
                catalogue_number: r.catno.filter(|c| !c.is_empty()),
            })
            .collect())
    }
}

/// "CD, Album, Remastered".
fn describe_formats(formats: &[JFormat]) -> String {
    formats
        .iter()
        .map(|f| {
            let mut parts = vec![f.name.clone()];
            parts.extend(f.descriptions.iter().cloned());
            parts.join(", ")
        })
        .collect::<Vec<_>>()
        .join(" + ")
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct JRelease {
    title: String,
    year: Option<u32>,
    country: Option<String>,
    uri: Option<String>,
    formats: Vec<JFormat>,
    community: JCommunity,
    num_for_sale: Option<u32>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct JFormat {
    name: String,
    descriptions: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct JCommunity {
    have: u32,
    want: u32,
    rating: Option<JRating>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct JRating {
    count: u32,
    average: f64,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct JStats {
    lowest_price: Option<JPrice>,
    num_for_sale: Option<u32>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct JPrice {
    value: f64,
    currency: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct JSearch {
    results: Vec<JResult>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct JResult {
    id: u64,
    title: String,
    year: Option<String>,
    country: Option<String>,
    format: Vec<String>,
    catno: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scores_desirability() {
        // Common: plenty owned, few want it, many for sale, cheap.
        let common = Desirability::new(20_000, 1_000, 900, Some(2.0));
        assert_eq!(common.level(), Level::Low);
        assert!(common.score < 1.5, "{common:?}");

        // Sought after: more want it than have it, few for sale, pricey.
        let rare = Desirability::new(300, 900, 2, Some(80.0));
        assert_eq!(rare.level(), Level::High);
        assert!(rare.score > 8.0, "{rare:?}");

        // Nothing for sale: the price's weight goes to the other two.
        let none = Desirability::new(100, 200, 0, None);
        assert_eq!(none.value, None);
        assert_eq!(none.score, 10.0);

        // Nobody has or wants it: nothing to go on.
        assert_eq!(Desirability::new(0, 0, 0, None).score, 0.0);

        // Price scale ends.
        assert_eq!(Desirability::new(10, 10, 1, Some(1.0)).value, Some(0.0));
        assert_eq!(Desirability::new(10, 10, 1, Some(500.0)).value, Some(1.0));
    }

    #[test]
    fn parses_api_responses() {
        let r: JRelease = serde_json::from_str(
            r#"{"id": 1873013, "title": "The Dark Side Of The Moon", "year": 1984,
                "country": "Japan", "uri": "https://www.discogs.com/release/1873013-x",
                "formats": [{"name": "CD", "qty": "1", "descriptions": ["Album", "Reissue"]}],
                "community": {"have": 1234, "want": 567,
                              "rating": {"count": 89, "average": 4.62}},
                "num_for_sale": 12, "lowest_price": 9.99}"#,
        )
        .unwrap();
        assert_eq!(r.community.have, 1234);
        assert_eq!(describe_formats(&r.formats), "CD, Album, Reissue");
        let s: JStats = serde_json::from_str(
            r#"{"lowest_price": {"currency": "GBP", "value": 7.5},
                "num_for_sale": 11, "blocked_from_sale": false}"#,
        )
        .unwrap();
        assert_eq!(s.lowest_price.unwrap().currency, "GBP");
        let s: JStats =
            serde_json::from_str(r#"{"lowest_price": null, "num_for_sale": 0}"#).unwrap();
        assert!(s.lowest_price.is_none());
        let s: JSearch = serde_json::from_str(
            r#"{"pagination": {}, "results": [{"id": 5, "title": "A - B",
                "year": "1990", "country": "UK", "format": ["CD", "Album"],
                "catno": "CDP 7 46001 2", "uri": "/release/5-A-B"}]}"#,
        )
        .unwrap();
        assert_eq!(s.results[0].format, ["CD", "Album"]);
    }

    #[test]
    fn builds_search_links() {
        let ids = ReleaseIds {
            barcode: Some("077774600125".into()),
            ..Default::default()
        };
        assert_eq!(
            search_url(&ids, "x"),
            "https://www.discogs.com/search/?type=release&q=077774600125"
        );
        assert_eq!(
            search_url(&ReleaseIds::default(), "Pink Floyd Animals"),
            "https://www.discogs.com/search/?type=release&q=Pink%20Floyd%20Animals"
        );
    }
}
