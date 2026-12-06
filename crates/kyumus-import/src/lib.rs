//! Import and organise: naming templates, reading a zip or folder of music,
//! planning where each file goes, and moving or copying with undo.

use std::path::PathBuf;

pub mod apply;
pub mod artwork;
pub mod cdrip;
pub mod discogs;
pub mod lrclib;
pub mod plan;
pub mod source;
pub mod tags;
pub mod template;
mod trash;

pub use apply::{Journal, Mode, apply, remove_emptied, undo};
pub use plan::{FileKind, FileOp, Naming, NamingSettings, Plan, plan, quality_suffix};
pub use source::{Album, Kind, Source, count_tracks, is_zip};
pub use template::{Template, TemplateError, VARIABLES, Var};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("could not read the zip: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error(transparent)]
    Library(#[from] kyumus_library::Error),
    #[error("no music found in {}", .0.display())]
    NotMusic(PathBuf),
    #[error("{} already exists", .0.display())]
    Exists(PathBuf),
    #[error("imported, but could not move {} to the trash: {}", .0.display(), .1)]
    Trash(PathBuf, String),
    #[error("could not write tags to {}: {}", .0.display(), .1)]
    Tags(PathBuf, String),
    #[error("{0}")]
    Image(String),
    #[error("could not look online: {0}")]
    Net(String),
    #[error("undo was incomplete: {0}")]
    Undo(String),
    #[error("{0}")]
    Cd(String),
    #[error("cancelled")]
    Cancelled,
}

pub type Result<T> = std::result::Result<T, Error>;
