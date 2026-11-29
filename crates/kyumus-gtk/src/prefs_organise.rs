//! Preferences → Organise: where imports are filed and how files are named,
//! with a live preview of the templates.

use std::path::PathBuf;
use std::rc::Rc;

use adw::glib;
use adw::prelude::*;
use kyumus_import::{NamingSettings, Template, VARIABLES, Var};

use crate::ctx::Ctx;
use crate::i18n::tr;

/// A sample album and track to preview templates with.
fn example(v: Var) -> String {
    match v {
        Var::TrackNumber => "08".into(),
        Var::DiscNumber => "01".into(),
        Var::Year => "2013".into(),
        _ => VARIABLES
            .iter()
            .find(|(var, ..)| *var == v)
            .map(|(.., e)| (*e).to_owned())
            .unwrap_or_default(),
    }
}

fn preview(s: &NamingSettings) -> Result<String, String> {
    let parse = |which: &str, src: &str| Template::parse(src).map_err(|e| format!("{which}: {e}"));
    let folder = parse("Folder", &s.folder)?;
    let track = parse("Track", &s.track)?;
    let multi = parse("Multi-disc track", &s.multi_disc_track)?;
    let dir = folder.render(example, s.portable);
    let one = dir.join(track.render(example, s.portable));
    let two = dir.join(multi.render(example, s.portable));
    Ok(crate::i18n::trf(
        "{0}.flac\n{1}.flac  (multi-disc)",
        &[("0", &one.display()), ("1", &two.display())],
    ))
}

pub fn page(ctx: &Ctx) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .title(tr("Organise"))
        .name("organise")
        .icon_name("folder-symbolic")
        .build();

    // Destination.
    let dest = adw::ComboRow::builder()
        .title(tr("Import Into"))
        .subtitle(tr("The music folder imported albums are filed under"))
        .build();
    let trash = adw::SwitchRow::builder()
        .title(tr("Move Imported Zips to the Trash"))
        .active(ctx.import.borrow().trash_zip)
        .build();
    let where_group = adw::PreferencesGroup::builder()
        .title(tr("Importing"))
        .build();
    where_group.add(&dest);
    where_group.add(&trash);
    page.add(&where_group);
    {
        let ctx2 = ctx.clone();
        trash.connect_active_notify(move |r| {
            let mut s = ctx2.import.borrow_mut();
            s.trash_zip = r.is_active();
            s.save(&ctx2.data_dir);
        });
    }
    {
        let ctx = ctx.clone();
        let dest = dest.clone();
        glib::spawn_future_local(async move {
            let roots: Vec<PathBuf> = ctx.db.query(|lib| lib.roots()).await.unwrap_or_default();
            if roots.is_empty() {
                dest.set_subtitle(&tr("Add a music folder first"));
                dest.set_sensitive(false);
                return;
            }
            let names: Vec<String> = roots.iter().map(|r| r.display().to_string()).collect();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            dest.set_model(Some(&gtk::StringList::new(&names)));
            let wanted = ctx.import.borrow().destination.clone();
            if let Some(i) = wanted.and_then(|w| roots.iter().position(|r| *r == w)) {
                dest.set_selected(i as u32);
            }
            let roots = Rc::new(roots);
            dest.connect_selected_notify(move |row| {
                let mut s = ctx.import.borrow_mut();
                s.destination = roots.get(row.selected() as usize).cloned();
                s.save(&ctx.data_dir);
            });
        });
    }

    // Templates.
    let naming = ctx.import.borrow().naming.clone();
    let folder = adw::EntryRow::builder()
        .title(tr("Folder"))
        .text(&naming.folder)
        .build();
    let track = adw::EntryRow::builder()
        .title(tr("Track"))
        .text(&naming.track)
        .build();
    let multi = adw::EntryRow::builder()
        .title(tr("Track, Multi-Disc Albums"))
        .text(&naming.multi_disc_track)
        .build();
    let portable = adw::SwitchRow::builder()
        .title(tr("Portable Names"))
        .subtitle(glib::markup_escape_text(
            "Avoid characters Windows and some players reject (: ? * \" < > |)",
        ))
        .active(naming.portable)
        .build();
    let shown = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(true)
        .css_classes(["monospace", "caption", "template-preview"])
        .build();
    let reset = gtk::Button::builder()
        .label(tr("Reset"))
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    let names = adw::PreferencesGroup::builder()
        .title(tr("Naming"))
        .description(tr(
            "Use {variables} below; / makes a subfolder. Used for imports and Rename Files.",
        ))
        .header_suffix(&reset)
        .build();
    names.add(&folder);
    names.add(&track);
    names.add(&multi);
    names.add(&portable);
    page.add(&names);
    let preview_group = adw::PreferencesGroup::builder()
        .title(tr("Preview"))
        .build();
    preview_group.add(&shown);
    page.add(&preview_group);

    let update = {
        let (ctx, folder, track, multi, portable, shown) = (
            ctx.clone(),
            folder.clone(),
            track.clone(),
            multi.clone(),
            portable.clone(),
            shown.clone(),
        );
        move || {
            let s = NamingSettings {
                folder: folder.text().into(),
                track: track.text().into(),
                multi_disc_track: multi.text().into(),
                portable: portable.is_active(),
            };
            match preview(&s) {
                Ok(text) => {
                    shown.set_label(&text);
                    shown.remove_css_class("error");
                    let mut cur = ctx.import.borrow_mut();
                    if cur.naming != s {
                        cur.naming = s;
                        cur.save(&ctx.data_dir);
                    }
                }
                Err(e) => {
                    // Shown, but not saved until it's fixed.
                    shown.set_label(&e);
                    shown.add_css_class("error");
                }
            }
        }
    };
    let update = Rc::new(update);
    for e in [&folder, &track, &multi] {
        let u = update.clone();
        e.connect_changed(move |_| u());
    }
    {
        let u = update.clone();
        portable.connect_active_notify(move |_| u());
    }
    {
        let (folder, track, multi, portable) = (
            folder.clone(),
            track.clone(),
            multi.clone(),
            portable.clone(),
        );
        reset.connect_clicked(move |_| {
            let d = NamingSettings::default();
            folder.set_text(&d.folder);
            track.set_text(&d.track);
            multi.set_text(&d.multi_disc_track);
            portable.set_active(d.portable);
        });
    }
    update();

    // Reference.
    let vars = adw::ExpanderRow::builder()
        .title(tr("Variables"))
        .subtitle(tr("Names follow qobuz-dl's, so its templates work here"))
        .build();
    for (_, aliases, desc, ex) in VARIABLES {
        let row = adw::ActionRow::builder()
            .title(format!("{{{}}}", aliases[0]))
            .subtitle(glib::markup_escape_text(&format!("{desc} — e.g. “{ex}”")))
            .title_selectable(true)
            .css_classes(["property"])
            .build();
        vars.add_row(&row);
    }
    let help = adw::PreferencesGroup::new();
    help.add(&vars);
    page.add(&help);
    page
}
