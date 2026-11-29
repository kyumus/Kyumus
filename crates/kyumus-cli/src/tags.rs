//! `kyumus-cli tags`: show or change tags, with undo.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use kyumus_import::tags::{self, Field};
use kyumus_library::Paths;

#[derive(Subcommand)]
pub enum TagsCommand {
    /// Show the editable fields of each file.
    Show { files: Vec<PathBuf> },
    /// Set fields, e.g. `--set composer="Bach, J. S." --set work=`
    /// (empty removes). Multiple values are separated by "; ".
    Set {
        #[arg(long = "set", value_name = "FIELD=VALUE", required = true)]
        sets: Vec<String>,
        files: Vec<PathBuf>,
    },
}

fn field(name: &str) -> Result<Field> {
    let wanted: String = name
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>()
        .to_lowercase();
    tags_all()
        .into_iter()
        .find(|f| {
            f.label()
                .chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>()
                .to_lowercase()
                == wanted
        })
        .with_context(|| format!("unknown field {name}"))
}

fn tags_all() -> Vec<Field> {
    let mut v: Vec<Field> = Field::TRACK.iter().chain(Field::ALBUM).copied().collect();
    v.extend([
        Field::TrackTotal,
        Field::TrackGain,
        Field::TrackPeak,
        Field::AlbumGain,
        Field::AlbumPeak,
    ]);
    v.sort();
    v.dedup();
    v
}

pub fn run(cmd: TagsCommand, paths: &Paths) -> Result<()> {
    match cmd {
        TagsCommand::Show { files } => {
            for f in files {
                println!("{}", f.display());
                for (k, v) in tags::read(&f)? {
                    println!("  {:<16} {}", k.label(), tags::join(&v));
                }
            }
        }
        TagsCommand::Set { sets, files } => {
            if files.is_empty() {
                bail!("no files given");
            }
            let mut fields = Vec::new();
            for s in &sets {
                let (k, v) = s.split_once('=').context("use FIELD=VALUE")?;
                let f = field(k)?;
                fields.push((f, tags::split(f, v)));
            }
            let changes: Vec<_> = files.iter().map(|p| (p.clone(), fields.clone())).collect();
            let dir = files[0].parent().map(PathBuf::from).unwrap_or_default();
            let j = tags::write(&changes, "Tag edit", &dir)?;
            j.save(&paths.db.with_file_name("journal"))?;
            println!(
                "updated {} files; undo with `kyumus-cli import --undo`",
                files.len()
            );
        }
    }
    Ok(())
}
