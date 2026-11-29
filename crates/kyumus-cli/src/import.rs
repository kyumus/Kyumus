//! `kyumus-cli import`: file a zip or folder of music into the library.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Args, ValueEnum};
use kyumus_import::{
    Journal, Mode, Naming, NamingSettings, Source, apply, plan, quality_suffix, undo,
};
use kyumus_library::{Library, Paths};

#[derive(Args)]
pub struct ImportArgs {
    /// A zip or folder. Omit with --undo.
    path: Option<PathBuf>,
    /// The library folder to file into (default: the first music folder).
    #[arg(long)]
    to: Option<PathBuf>,
    /// Show what would happen without changing anything.
    #[arg(long)]
    dry_run: bool,
    /// Copy a folder instead of moving it (zips are always unpacked).
    #[arg(long)]
    copy: bool,
    /// If the album is already in the library at another quality.
    #[arg(long, value_enum, default_value_t = Existing::KeepBoth)]
    existing: Existing,
    /// Folder template.
    #[arg(long)]
    folder: Option<String>,
    /// Track file template.
    #[arg(long)]
    track: Option<String>,
    /// Undo the most recent import or tag edit.
    #[arg(long, conflicts_with = "path")]
    undo: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum Existing {
    KeepBoth,
    Replace,
    Skip,
}

/// File a folder (a finished CD rip) into the library, moving its files.
pub fn import_folder(path: PathBuf, to: PathBuf, paths: &Paths) -> Result<()> {
    run(
        ImportArgs {
            path: Some(path),
            to: Some(to),
            dry_run: false,
            copy: false,
            existing: Existing::KeepBoth,
            folder: None,
            track: None,
            undo: false,
        },
        paths,
    )
}

fn journal_dir(paths: &Paths) -> PathBuf {
    paths.db.with_file_name("journal")
}

pub fn run(a: ImportArgs, paths: &Paths) -> Result<()> {
    if a.undo {
        let (file, j) = Journal::latest(&journal_dir(paths)).context("nothing to undo")?;
        undo(&j)?;
        std::fs::remove_file(&file)?;
        println!("undid: {} ({})", j.title, j.album_dir.display());
        for p in j.left_in_trash() {
            println!("restore from the Trash to finish: {}", p.display());
        }
        println!("run `kyumus-cli library scan` to update the index");
        return Ok(());
    }
    let Some(path) = a.path.clone() else {
        bail!("give a zip or folder to import");
    };
    let mut lib = Library::open_at(paths)?;
    let root = match a.to.clone() {
        Some(r) => std::fs::canonicalize(r)?,
        None => lib
            .roots()?
            .into_iter()
            .next()
            .context("no music folder: add one with `kyumus-cli library add`")?,
    };
    let mut settings = NamingSettings::default();
    if let Some(f) = a.folder.clone() {
        settings.folder = f;
    }
    if let Some(t) = a.track.clone() {
        settings.track = t;
    }
    let naming =
        Naming::new(&settings).map_err(|(which, e)| anyhow::anyhow!("{which} template: {e}"))?;

    let src = Source::open(&path, &root.join(".kyumus-import"), &|_, _| {})?;
    let result = import_all(&mut lib, &src, &root, &naming, &a, paths);
    src.discard();
    result
}

fn import_all(
    lib: &mut Library,
    src: &Source,
    root: &Path,
    naming: &Naming,
    a: &ImportArgs,
    paths: &Paths,
) -> Result<()> {
    let mode = match src.kind {
        kyumus_import::Kind::Zip => Mode::MoveUnpacked,
        kyumus_import::Kind::Folder if a.copy => Mode::Copy,
        kyumus_import::Kind::Folder => Mode::Move,
    };
    let mut imported = Vec::new();
    let mut rescan: Vec<PathBuf> = Vec::new();
    for album in src.albums(lib)? {
        println!(
            "{} — {} ({} tracks{})",
            album.group.artist_display,
            album.group.title,
            album.tracks.len(),
            album
                .group
                .year
                .map(|y| format!(", {y}"))
                .unwrap_or_default()
        );
        let mut replace = Vec::new();
        let mut suffix = None;
        if let Some(id) = album.existing {
            let existing = lib.album(id)?.context("album vanished")?;
            let dirs: Vec<PathBuf> = existing.variants.iter().map(|v| v.dir.clone()).collect();
            println!(
                "  already in the library: {}",
                dirs.iter()
                    .map(|d| d.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            match a.existing {
                Existing::Skip => {
                    println!("  skipped");
                    continue;
                }
                Existing::KeepBoth => suffix = Some(quality_suffix(&album)),
                Existing::Replace => replace = dirs,
            }
        }
        let mut p = plan(&album, root, naming, suffix.as_deref());
        // Replacing: the old copy goes once the new one is in. If both
        // would have the same folder, keep them apart until then.
        if !replace.is_empty() && p.album_dir.exists() {
            p = plan(&album, root, naming, Some(&quality_suffix(&album)));
        }
        println!("  → {}", p.album_dir.display());
        for f in &p.files {
            let rel = f.dst.strip_prefix(&p.album_dir).unwrap_or(&f.dst);
            let mark = if f.dst.exists() { "  EXISTS" } else { "" };
            println!("      {}{mark}", rel.display());
        }
        for r in &replace {
            println!("  old copy to trash: {}", r.display());
        }
        if a.dry_run {
            continue;
        }
        let title = format!("{} — {}", album.group.artist_display, album.group.title);
        let j = apply(&p, mode, &title, &replace, &|_, _| {})?;
        j.save(&journal_dir(paths))?;
        imported.push(p.album_dir.clone());
        // Rescanning a replaced folder drops its tracks from the index.
        rescan.extend(j.trashed());
    }
    if a.dry_run {
        println!("(dry run: nothing changed)");
        return Ok(());
    }
    if !imported.is_empty() {
        rescan.extend(imported.iter().cloned());
        let report = lib.scan_paths(&rescan, &|_| {})?;
        let _ = report;
        println!(
            "imported {}; undo with `kyumus-cli import --undo`",
            imported.len()
        );
    }
    Ok(())
}
