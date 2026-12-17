//! Lyrics lookup on LRCLIB; the client lives in `kyumus_library::lrclib`,
//! shared with the Android app.

pub use kyumus_library::lrclib::{Found, Query};

use crate::{Error, Result};

/// Look `q` up: an exact match first, then a search within two seconds.
pub fn find(q: &Query) -> Result<Option<Found>> {
    kyumus_library::lrclib::find(q).map_err(Error::Net)
}
