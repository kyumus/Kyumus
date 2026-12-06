//! The About dialog, with release notes from the metainfo file and local
//! diagnostics on its Troubleshooting page, and the "quit unexpectedly"
//! notice after a crash.

use adw::glib;
use adw::prelude::*;

use crate::ctx::Ctx;
use crate::diag;
use crate::i18n::tr;

const METAINFO: &str = include_str!("../../../data/io.github.kyumus.Kyumus.metainfo.xml");

/// The newest release's version and description markup, which uses the
/// subset of tags AdwAboutDialog accepts (p, ul, li).
fn release_notes() -> Option<(&'static str, &'static str)> {
    let rel = &METAINFO[METAINFO.find("<release ")?..];
    let v = &rel[rel.find("version=\"")? + 9..];
    let version = &v[..v.find('"')?];
    let d = &rel[rel.find("<description>")? + 13..];
    Some((version, d[..d.find("</description>")?].trim()))
}

pub async fn diagnostics(ctx: &Ctx) -> String {
    let stats = ctx.db.query(|lib| lib.stats()).await.ok();
    let folders = ctx
        .db
        .query(|lib| lib.roots())
        .await
        .ok()
        .map(|r| r.len() as u64);
    let p = ctx.player.settings();
    diag::report(&diag::Context {
        output: p.output().id(),
        replaygain: format!("{:?}", p.replaygain()),
        albums: stats.as_ref().map(|s| s.albums),
        tracks: stats.as_ref().map(|s| s.tracks),
        folders,
    })
}

pub fn show(ctx: &Ctx) {
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        let debug = diagnostics(&ctx).await;
        // TRANSLATORS: your names, one per line, shown in About → Credits.
        let credits = tr("translator-credits");
        let dialog = adw::AboutDialog::builder()
            .application_name("Kyumus")
            .application_icon(crate::APP_ID)
            .version(env!("CARGO_PKG_VERSION"))
            .developer_name(tr("The Kyumus developers"))
            .comments(tr(
                "An art-first, bit-perfect player for the music you own.",
            ))
            .license_type(gtk::License::Gpl30)
            .translator_credits(credits)
            .debug_info(debug)
            .debug_info_filename("kyumus-diagnostics.txt")
            .build();
        dialog.add_legal_section(
            "Discogs",
            None,
            gtk::License::Custom,
            Some(&tr(crate::discogs_ui::NOTICE)),
        );
        if let Some((version, notes)) = release_notes() {
            dialog.set_release_notes_version(version);
            dialog.set_release_notes(notes);
        }
        dialog.present(Some(&ctx.window));
    });
}

/// After a panic, say so once and offer the report to copy.
pub fn crash_notice(ctx: &Ctx) {
    let Some(crash) = diag::take_crash() else {
        return;
    };
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        let report = format!("{}\n\nCrash:\n{crash}", diagnostics(&ctx).await);
        let dialog = adw::AlertDialog::builder()
            .heading(tr("Kyumus Ran Into a Problem"))
            .body(tr(
                "Last time, Kyumus hit an internal error and may have quit. A report was \
                 saved on this computer; nothing was sent. You can copy it to include in \
                 a bug report.",
            ))
            .close_response("close")
            .default_response("copy")
            .build();
        dialog.add_responses(&[("close", &tr("_Close")), ("copy", &tr("C_opy Report"))]);
        dialog.set_response_appearance("copy", adw::ResponseAppearance::Suggested);
        let window = ctx.window.clone();
        dialog.connect_response(None, move |_, r| {
            if r == "copy" {
                window.clipboard().set_text(&report);
            }
        });
        dialog.present(Some(&ctx.window));
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn release_notes_come_from_metainfo() {
        let (version, notes) = super::release_notes().expect("a release");
        assert_eq!(version, env!("CARGO_PKG_VERSION"));
        assert!(notes.starts_with("<p>"));
    }
}
