//! Import settings: where albums are filed and how they're named.

use std::path::{Path, PathBuf};

use kyumus_import::NamingSettings;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ImportSettings {
    pub naming: NamingSettings,
    /// The music folder to file imports into; the first one if unset.
    pub destination: Option<PathBuf>,
    /// Put an imported zip in the trash afterwards.
    pub trash_zip: bool,
    /// Look inserted CDs up on MusicBrainz and AccurateRip (sending only
    /// the disc ID and track layout).
    pub cd_online: bool,
}

fn file(data_dir: &Path) -> PathBuf {
    data_dir.join("import.json")
}

impl ImportSettings {
    pub fn load(data_dir: &Path) -> Self {
        std::fs::read(file(data_dir))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, data_dir: &Path) {
        if let Ok(json) = serde_json::to_vec_pretty(self)
            && let Err(e) = std::fs::write(file(data_dir), json)
        {
            crate::diag::warn(&format!("could not save import settings: {e}"));
        }
    }
}

/// Saved import journals, newest first.
pub fn journal_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("journal")
}
