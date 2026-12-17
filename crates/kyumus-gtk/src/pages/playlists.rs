//! Playlists: the list of them, each one's page, adding tracks, smart
//! playlist rules, and M3U import and export.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use adw::{gio, glib};
use gtk::gdk;
use kyumus_library::{
    FAVOURITES, PlaylistDetail, PlaylistItem, PlaylistSummary, SmartFormat, SmartRule, SmartSort,
    read_m3u, write_m3u,
};

use crate::ctx::Ctx;
use crate::db::runtime;
use crate::format;
use crate::i18n::{N_, tr};
use crate::widgets::cover::CoverImage;
use crate::widgets::rowkeys::{self, RowKey, RowKeys};

fn esc(s: &str) -> String {
    glib::markup_escape_text(s).to_string()
}

fn describe(p: &PlaylistSummary) -> String {
    let n = format::count(p.count, "track");
    if p.smart {
        crate::i18n::trf("Smart · {n}", &[("n", &n)])
    } else {
        n
    }
}

/// Changed playlists: tell pages showing them.
fn changed(ctx: &Ctx) {
    ctx.playlists_changed();
}

// ---------------------------------------------------------------- the list

/// The Playlists section's root page.
const PLAYLISTS_TAG: &str = "playlists";

pub fn page(ctx: &Ctx) -> adw::NavigationPage {
    let add_menu = gio::Menu::new();
    add_menu.append(Some(&tr("New Playlist…")), Some("playlists.new"));
    add_menu.append(
        Some(&tr("New Smart Playlist…")),
        Some("playlists.new-smart"),
    );
    add_menu.append(Some(&tr("Import M3U…")), Some("playlists.import"));
    let add = gtk::MenuButton::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text(tr("New Playlist"))
        .menu_model(&add_menu)
        .build();
    let header = adw::HeaderBar::new();
    header.pack_start(&add);

    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .valign(gtk::Align::Start)
        .build();
    let clamp = adw::Clamp::builder()
        .maximum_size(720)
        .margin_top(24)
        .margin_bottom(24)
        .margin_start(12)
        .margin_end(12)
        .child(&list)
        .build();
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&clamp)
        .vexpand(true)
        .build();

    let new_button = gtk::Button::builder()
        .label(tr("New Playlist"))
        .halign(gtk::Align::Center)
        .action_name("playlists.new")
        .css_classes(["pill", "suggested-action"])
        .build();
    let smart_button = gtk::Button::builder()
        .label(tr("New Smart Playlist"))
        .halign(gtk::Align::Center)
        .action_name("playlists.new-smart")
        .css_classes(["pill"])
        .build();
    let buttons = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .halign(gtk::Align::Center)
        .build();
    buttons.append(&new_button);
    buttons.append(&smart_button);
    let empty = adw::StatusPage::builder()
        .icon_name("view-list-bullet-symbolic")
        .title(tr("No Playlists"))
        .description(tr(
            "Make one here, or use “Add to Playlist…” in an album’s menu. \
             Smart playlists fill themselves, for example with hi-res albums added this month.",
        ))
        .child(&buttons)
        .build();

    let stack = gtk::Stack::new();
    stack.add_named(&empty, Some("empty"));
    stack.add_named(&scroll, Some("list"));

    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&stack));
    let page = adw::NavigationPage::builder()
        .title(tr("Playlists"))
        .tag(PLAYLISTS_TAG)
        .child(&view)
        .build();

    let group = gio::SimpleActionGroup::new();
    let action = |name: &str, f: fn(&Ctx)| {
        let a = gio::SimpleAction::new(name, None);
        let ctx = ctx.clone();
        a.connect_activate(move |_, _| f(&ctx));
        group.add_action(&a);
    };
    action("new", |ctx| new_playlist(ctx, Vec::new(), true));
    action("new-smart", |ctx| smart_dialog(ctx, None));
    action("import", import_m3u);
    page.insert_action_group("playlists", Some(&group));

    let load = {
        let ctx = ctx.clone();
        move || {
            let (ctx, list, stack) = (ctx.clone(), list.clone(), stack.clone());
            glib::spawn_future_local(async move {
                let r = ctx
                    .db
                    .query(|lib| Ok((lib.favourite_track_ids()?.len(), lib.playlists()?)))
                    .await;
                let (favourites, all) = match r {
                    Ok(v) => v,
                    Err(e) => return ctx.error("Could not list playlists", &e),
                };
                list.remove_all();
                let empty = all.is_empty() && favourites == 0;
                stack.set_visible_child_name(if empty { "empty" } else { "list" });
                // Favourites lead, once there are any.
                if favourites > 0 {
                    let row = adw::ActionRow::builder()
                        .title(tr("Favourites"))
                        .subtitle(format::count(favourites as u32, "track"))
                        .activatable(true)
                        .build();
                    row.add_prefix(&gtk::Image::from_icon_name("kyumus-heart-symbolic"));
                    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
                    let ctx = ctx.clone();
                    row.connect_activated(move |_| open_playlist(&ctx, FAVOURITES));
                    list.append(&row);
                }
                for p in all {
                    let row = adw::ActionRow::builder()
                        .title(esc(&p.name))
                        .subtitle(describe(&p))
                        .activatable(true)
                        .build();
                    row.add_prefix(&gtk::Image::from_icon_name(if p.smart {
                        "starred-symbolic"
                    } else {
                        "view-list-bullet-symbolic"
                    }));
                    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
                    let (ctx, id) = (ctx.clone(), p.id);
                    row.connect_activated(move |_| open_playlist(&ctx, id));
                    list.append(&row);
                }
            });
        }
    };
    let load = Rc::new(load);
    {
        let load = load.clone();
        super::people::reload_on_change(ctx, &page, move || load());
    }
    let weak = page.downgrade();
    ctx.on_playlists_changed(move || {
        let alive = weak.upgrade().is_some();
        if alive {
            load();
        }
        alive
    });
    page
}

// ---------------------------------------------------------------- one playlist

/// Open a playlist under the Playlists section, wherever it was opened
/// from (a toast, a new smart playlist, an import), so the sidebar and Back
/// lead where they should.
pub fn open_playlist(ctx: &Ctx, id: i64) {
    let in_playlists = ctx
        .nav
        .navigation_stack()
        .item(0)
        .and_downcast::<adw::NavigationPage>()
        .and_then(|p| p.tag())
        .is_some_and(|t| t == PLAYLISTS_TAG);
    if !in_playlists {
        let _ =
            WidgetExt::activate_action(&ctx.window, "win.section", Some(&"playlists".to_variant()));
    }
    let page = playlist_page(ctx, id);
    ctx.push_page(&page);
}

struct Shown {
    detail: Option<PlaylistDetail>,
}

fn playlist_page(ctx: &Ctx, id: i64) -> adw::NavigationPage {
    let favourites = id == FAVOURITES;
    let title = adw::WindowTitle::new("Playlist", "");
    let menu = gio::Menu::new();
    // Favourites can't be renamed, edited or deleted.
    if !favourites {
        let edit = gio::Menu::new();
        edit.append(Some(&tr("Rename…")), Some("playlist.rename"));
        edit.append(Some(&tr("Edit Rule…")), Some("playlist.edit-rule"));
        menu.append_section(None, &edit);
    }
    let more = gio::Menu::new();
    more.append(Some(&tr("Add to Queue")), Some("playlist.queue"));
    more.append(Some(&tr("Export as M3U…")), Some("playlist.export"));
    menu.append_section(None, &more);
    // Favourites can't be sent: it isn't a playlist of its own.
    let phone_section = (!favourites).then(gio::Menu::new);
    if let Some(p) = &phone_section {
        menu.append_section(None, p);
    }
    if !favourites {
        let delete = gio::Menu::new();
        delete.append(Some(&tr("Delete Playlist…")), Some("playlist.delete"));
        menu.append_section(None, &delete);
    }
    let menu_button = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .tooltip_text(tr("Playlist Menu"))
        .menu_model(&menu)
        .build();
    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&title));
    header.pack_end(&menu_button);

    let play = gtk::Button::builder()
        .action_name("playlist.play")
        .css_classes(["pill", "suggested-action"])
        .child(
            &adw::ButtonContent::builder()
                .icon_name("media-playback-start-symbolic")
                .label(tr("Play"))
                .can_shrink(true)
                .build(),
        )
        .tooltip_text(tr("Play"))
        .build();
    let shuffle = gtk::Button::builder()
        .action_name("playlist.shuffle")
        .css_classes(["pill"])
        .child(
            &adw::ButtonContent::builder()
                .icon_name("media-playlist-shuffle-symbolic")
                .label(tr("Shuffle"))
                .can_shrink(true)
                .build(),
        )
        .tooltip_text(tr("Shuffle"))
        .build();
    let rule_label = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();
    let top = gtk::Box::builder()
        .spacing(12)
        .margin_top(18)
        .margin_bottom(12)
        .margin_start(18)
        .margin_end(18)
        .build();
    top.append(&play);
    top.append(&shuffle);
    top.append(&rule_label);

    let store = gio::ListStore::new::<glib::BoxedAnyObject>();
    let smart = Rc::new(Cell::new(false));
    // A row to focus after the next reload (keyboard moves).
    let refocus: Rc<Cell<Option<u32>>> = Rc::default();
    let keys = RowKeys::default();
    let formats = Formats::default();
    let list = gtk::ListView::builder()
        .model(&gtk::NoSelection::new(Some(store.clone())))
        .factory(&row_factory(
            ctx,
            id,
            smart.clone(),
            keys.clone(),
            formats.clone(),
        ))
        .single_click_activate(true)
        .css_classes(["playlist-list", "navigation-sidebar"])
        .build();
    {
        let (ctx, smart, refocus, store) =
            (ctx.clone(), smart.clone(), refocus.clone(), store.clone());
        keys.attach(&list, move |key, pos| {
            let len = store.n_items();
            if smart.get()
                || (favourites && key != RowKey::Remove)
                || (key == RowKey::Up && pos == 0)
                || (key == RowKey::Down && pos + 1 >= len)
            {
                return;
            }
            refocus.set(rowkeys::focus_after(key, pos, len));
            let p = pos as usize;
            let ctx = ctx.clone();
            glib::spawn_future_local(async move {
                let r = ctx
                    .db
                    .write(move |lib| match key {
                        RowKey::Remove => lib.remove_from_playlist(id, &[p]),
                        RowKey::Up => lib.move_in_playlist(id, p, p - 1),
                        RowKey::Down => lib.move_in_playlist(id, p, p + 1),
                    })
                    .await;
                match r {
                    Ok(()) => changed(&ctx),
                    Err(e) => ctx.error("Could not change the playlist", &e),
                }
            });
        });
    }
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&list)
        .vexpand(true)
        .build();
    let empty = if favourites {
        adw::StatusPage::builder()
            .icon_name("kyumus-heart-symbolic")
            .title(tr("No Favourites"))
            .description(tr(
                "Mark a track with the heart beside what’s playing, or with “Add to Favourites” in its menu.",
            ))
    } else {
        adw::StatusPage::builder()
            .icon_name("view-list-bullet-symbolic")
            .title(tr("Empty Playlist"))
            .description(tr(
                "Add albums or tracks with “Add to Playlist…” in their menus.",
            ))
    }
    .vexpand(true)
    .build();
    let stack = gtk::Stack::new();
    stack.add_named(&scroll, Some("list"));
    stack.add_named(&empty, Some("empty"));
    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .build();
    body.append(&top);
    body.append(&stack);

    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&body));
    // On a narrow page the format column gives its width to the names.
    let bin = adw::BreakpointBin::builder()
        .width_request(300)
        .height_request(150)
        .child(&view)
        .build();
    let narrow = adw::Breakpoint::new(
        adw::BreakpointCondition::parse("max-width: 500sp").expect("valid condition"),
    );
    {
        let formats = formats.clone();
        narrow.connect_apply(move |_| formats.set_visible(false));
    }
    narrow.connect_unapply(move |_| formats.set_visible(true));
    bin.add_breakpoint(narrow);
    let page = adw::NavigationPage::builder()
        .title(tr("Playlist"))
        .tag(format!("playlist-{id}"))
        .child(&bin)
        .build();

    let shown = Rc::new(std::cell::RefCell::new(Shown { detail: None }));
    let group = actions(ctx, id, shown.clone());
    if let Some(p) = &phone_section {
        let section = crate::phone_ui::menu_section(
            ctx,
            &group,
            "playlist",
            kyumus_library::SyncItem::Playlist(id),
        );
        p.append_section(None, &section);
    }
    page.insert_action_group("playlist", Some(&group));
    {
        let ctx = ctx.clone();
        let shown = shown.clone();
        list.connect_activate(move |_, pos| play_from(&ctx, &shown.borrow(), pos as usize));
    }

    let load = {
        let ctx = ctx.clone();
        let page = page.downgrade();
        move || {
            let group = group.clone();
            let (list, refocus) = (list.clone(), refocus.clone());
            let (ctx, page, title, store, stack, smart, shown, rule_label, play, shuffle) = (
                ctx.clone(),
                page.clone(),
                title.clone(),
                store.clone(),
                stack.clone(),
                smart.clone(),
                shown.clone(),
                rule_label.clone(),
                play.clone(),
                shuffle.clone(),
            );
            glib::spawn_future_local(async move {
                let d = match ctx.db.query(move |lib| lib.playlist(id)).await {
                    Ok(Some(d)) => d,
                    Ok(None) => {
                        // Deleted: leave its page.
                        if let Some(p) = page.upgrade()
                            && ctx.nav.visible_page().as_ref() == Some(&p)
                        {
                            ctx.nav.pop();
                        }
                        return;
                    }
                    Err(e) => return ctx.error("Could not open the playlist", &e),
                };
                let ms: u64 = d
                    .items
                    .iter()
                    .filter_map(|i| i.track.as_ref())
                    .map(|t| t.duration_ms)
                    .sum();
                let missing = d.items.iter().filter(|i| i.track.is_none()).count();
                let mut sub = format::count(d.items.len() as u32, "track");
                if ms > 0 {
                    sub = format!("{sub} · {}", format::total_time(ms));
                }
                if missing > 0 {
                    sub = crate::i18n::trf(
                        "{sub} · {missing} missing",
                        &[("sub", &sub), ("missing", &missing)],
                    );
                }
                let name = if id == FAVOURITES {
                    tr("Favourites")
                } else {
                    d.name.clone()
                };
                title.set_title(&name);
                title.set_subtitle(&sub);
                if let Some(p) = page.upgrade() {
                    p.set_title(&name);
                }
                if let Some(a) = group
                    .lookup_action("edit-rule")
                    .and_downcast::<gio::SimpleAction>()
                {
                    a.set_enabled(d.rule.is_some());
                }
                smart.set(d.rule.is_some());
                rule_label.set_label(&d.rule.as_ref().map(rule_text).unwrap_or_default());
                let playable = d.items.iter().any(|i| i.track.is_some());
                play.set_sensitive(playable);
                shuffle.set_sensitive(playable);
                stack.set_visible_child_name(if d.items.is_empty() { "empty" } else { "list" });
                let objs: Vec<glib::BoxedAnyObject> = d
                    .items
                    .iter()
                    .cloned()
                    .map(glib::BoxedAnyObject::new)
                    .collect();
                store.splice(0, store.n_items(), &objs);
                shown.borrow_mut().detail = Some(d);
                if let Some(to) = refocus.take()
                    && to < store.n_items()
                {
                    list.scroll_to(to, gtk::ListScrollFlags::FOCUS, None);
                }
            });
        }
    };
    let load = Rc::new(load);
    {
        let load = load.clone();
        super::people::reload_on_change(ctx, &page, move || load());
    }
    let weak = page.downgrade();
    ctx.on_playlists_changed(move || {
        let alive = weak.upgrade().is_some();
        if alive {
            load();
        }
        alive
    });
    page
}

/// The rule in words, under a smart playlist's buttons.
fn rule_text(r: &SmartRule) -> String {
    let mut parts: Vec<String> = Vec::new();
    match r.format {
        SmartFormat::Any => {}
        SmartFormat::HiRes => parts.push("Hi-res".into()),
        SmartFormat::Cd => parts.push("CD quality".into()),
        SmartFormat::Lossless => parts.push("Lossless".into()),
        SmartFormat::Lossy => parts.push("Lossy".into()),
    }
    if let Some(d) = r.added_within_days {
        parts.push(crate::i18n::trf(
            "added in the last {0}",
            &[("0", &format::count(d, "day"))],
        ));
    }
    for (what, v) in [
        ("genre", &r.genre),
        ("artist", &r.artist),
        ("composer", &r.composer),
    ] {
        if let Some(v) = v.as_deref().filter(|v| !v.trim().is_empty()) {
            parts.push(crate::i18n::trf(
                "{what} contains “{0}”",
                &[("what", &what), ("0", &v.trim())],
            ));
        }
    }
    match (r.year_from, r.year_to) {
        (Some(a), Some(b)) => parts.push(crate::i18n::trf("from {a}–{b}", &[("a", &a), ("b", &b)])),
        (Some(a), None) => parts.push(crate::i18n::trf("from {a} on", &[("a", &a)])),
        (None, Some(b)) => parts.push(format!("up to {b}")),
        (None, None) => {}
    }
    if r.favourites {
        parts.push("favourites".into());
    }
    if let Some(n) = r.min_plays {
        parts.push(crate::i18n::trf(
            "played at least {0}",
            &[("0", &format::count(n, "time"))],
        ));
    }
    let mut s = if parts.is_empty() {
        "Every album’s best copy".to_owned()
    } else {
        let mut s = parts.join(", ");
        if let Some(c) = s.get(..1) {
            s = c.to_uppercase() + &s[1..];
        }
        s
    };
    if let Some(n) = r.limit {
        s = crate::i18n::trf("{s}; at most {n}", &[("s", &s), ("n", &n)]);
    }
    s
}

fn play_from(ctx: &Ctx, shown: &Shown, pos: usize) {
    let Some(d) = &shown.detail else { return };
    let Some(item) = d.items.get(pos) else { return };
    if item.track.is_none() {
        ctx.toast("That file isn’t in the library");
        return;
    }
    let ids = d.track_ids();
    let start = d.items[..pos].iter().filter(|i| i.track.is_some()).count();
    let p = ctx.player.clone();
    let shuffle = p.engine().shuffle();
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        if let Err(e) = p.play(ids, Some(start), shuffle).await {
            ctx.error("Could not play", &e);
        }
    });
}

fn actions(ctx: &Ctx, id: i64, shown: Rc<std::cell::RefCell<Shown>>) -> gio::SimpleActionGroup {
    let group = gio::SimpleActionGroup::new();
    let add = |name: &str, f: fn(&Ctx, i64, &PlaylistDetail)| {
        let a = gio::SimpleAction::new(name, None);
        let (ctx, shown) = (ctx.clone(), shown.clone());
        a.connect_activate(move |_, _| {
            if let Some(d) = &shown.borrow().detail {
                f(&ctx, id, d);
            }
        });
        group.add_action(&a);
    };
    add("play", |ctx, _, d| play_ids(ctx, d.track_ids(), false));
    add("shuffle", |ctx, _, d| play_ids(ctx, d.track_ids(), true));
    add("queue", |ctx, _, d| {
        let p = ctx.player.clone();
        let ids = d.track_ids();
        let ctx = ctx.clone();
        glib::spawn_future_local(async move {
            if let Err(e) = p.append(ids).await {
                ctx.error("Could not queue", &e);
            }
        });
    });
    add("rename", |ctx, id, d| rename(ctx, id, &d.name));
    add("edit-rule", |ctx, id, d| {
        if let Some(r) = &d.rule {
            smart_dialog(ctx, Some((id, d.name.clone(), r.clone())));
        }
    });
    add("export", |ctx, _, d| export_m3u(ctx, d));
    add("delete", |ctx, id, d| delete(ctx, id, &d.name));
    group
}

fn play_ids(ctx: &Ctx, ids: Vec<i64>, shuffle: bool) {
    let p = ctx.player.clone();
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        if let Err(e) = p.play(ids, None, shuffle).await {
            ctx.error("Could not play", &e);
        }
    });
}

/// The rows' format labels, shown only while the page is wide enough.
/// Rows are made as the list scrolls, so each new one asks.
#[derive(Clone, Default)]
struct Formats(Rc<FormatsInner>);

#[derive(Default)]
struct FormatsInner {
    hidden: Cell<bool>,
    labels: std::cell::RefCell<Vec<glib::WeakRef<gtk::Label>>>,
}

impl Formats {
    fn add(&self, label: &gtk::Label) {
        label.set_visible(!self.0.hidden.get());
        let mut labels = self.0.labels.borrow_mut();
        labels.retain(|l| l.upgrade().is_some());
        labels.push(label.downgrade());
    }

    fn set_visible(&self, visible: bool) {
        self.0.hidden.set(!visible);
        for l in self.0.labels.borrow().iter().filter_map(|l| l.upgrade()) {
            l.set_visible(visible);
        }
    }
}

fn row_factory(
    ctx: &Ctx,
    id: i64,
    smart: Rc<Cell<bool>>,
    keys: RowKeys,
    formats: Formats,
) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    let ctx2 = ctx.clone();
    let smart2 = smart.clone();
    factory.connect_setup(move |_, item| {
        let smart = &smart2;
        let item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
        let cover = CoverImage::new(40);
        let title = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        let sub = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["dim-label", "caption"])
            .build();
        let names = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .build();
        names.append(&title);
        names.append(&sub);
        let quality = gtk::Label::builder()
            .css_classes(["dim-label", "caption", "numeric"])
            .build();
        formats.add(&quality);
        let time = gtk::Label::builder()
            .width_chars(5)
            .xalign(1.0)
            .css_classes(["dim-label", "numeric"])
            .build();
        let remove = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text(if id == FAVOURITES {
                tr("Remove from Favourites")
            } else {
                tr("Remove from Playlist")
            })
            .valign(gtk::Align::Center)
            .css_classes(["flat", "circular"])
            .build();
        let row = gtk::Box::builder()
            .spacing(12)
            .margin_start(12)
            .margin_end(12)
            .css_classes(["playlist-row"])
            .build();
        row.append(&cover);
        row.append(&names);
        row.append(&quality);
        row.append(&time);
        row.append(&remove);
        item.set_child(Some(&row));
        keys.register(&row, item);

        let weak = item.downgrade();
        let ctx = ctx2.clone();
        remove.connect_clicked(move |_| {
            let Some(item) = weak.upgrade() else { return };
            let pos = item.position() as usize;
            let ctx = ctx.clone();
            glib::spawn_future_local(async move {
                match ctx
                    .db
                    .write(move |lib| lib.remove_from_playlist(id, &[pos]))
                    .await
                {
                    Ok(()) => changed(&ctx),
                    Err(e) => ctx.error("Could not change the playlist", &e),
                }
            });
        });

        // Drag a row onto another to move it there (not in smart ones).
        let drag = gtk::DragSource::new();
        drag.set_actions(gdk::DragAction::MOVE);
        let weak = item.downgrade();
        let s = smart.clone();
        drag.connect_prepare(move |_, _, _| {
            if s.get() || id == FAVOURITES {
                return None;
            }
            let item = weak.upgrade()?;
            Some(gdk::ContentProvider::for_value(&item.position().to_value()))
        });
        let r = row.clone();
        drag.connect_drag_begin(move |src, _| {
            let icon = gtk::WidgetPaintable::new(Some(&r));
            src.set_icon(Some(&icon), 0, 0);
        });
        row.add_controller(drag);
        let drop = gtk::DropTarget::new(u32::static_type(), gdk::DragAction::MOVE);
        let weak = item.downgrade();
        let ctx = ctx2.clone();
        drop.connect_drop(move |_, value, _, _| {
            let (Some(item), Ok(from)) = (weak.upgrade(), value.get::<u32>()) else {
                return false;
            };
            let to = item.position() as usize;
            let ctx = ctx.clone();
            glib::spawn_future_local(async move {
                match ctx
                    .db
                    .write(move |lib| lib.move_in_playlist(id, from as usize, to))
                    .await
                {
                    Ok(()) => changed(&ctx),
                    Err(e) => ctx.error("Could not change the playlist", &e),
                }
            });
            true
        });
        row.add_controller(drop);
    });
    factory.connect_bind(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
        let (Some(row), Some(obj)) = (
            item.child().and_downcast::<gtk::Box>(),
            item.item().and_downcast::<glib::BoxedAnyObject>(),
        ) else {
            return;
        };
        let it = obj.borrow::<PlaylistItem>();
        item.set_accessible_label(&match &it.track {
            Some(t) => format!(
                "{}, {}, {}",
                t.title,
                t.artist,
                format::track_time(t.duration_ms)
            ),
            None => crate::i18n::trf("Missing: {0}", &[("0", &it.path.display())]),
        });
        let mut child = row.first_child();
        let cover = child.clone().and_downcast::<CoverImage>();
        child = child.and_then(|c| c.next_sibling());
        let names = child.clone().and_downcast::<gtk::Box>();
        child = child.and_then(|c| c.next_sibling());
        let quality = child.clone().and_downcast::<gtk::Label>();
        child = child.and_then(|c| c.next_sibling());
        let time = child.clone().and_downcast::<gtk::Label>();
        child = child.and_then(|c| c.next_sibling());
        let remove = child.and_downcast::<gtk::Button>();
        let title = names
            .as_ref()
            .and_then(|n| n.first_child())
            .and_downcast::<gtk::Label>();
        let sub = names
            .as_ref()
            .and_then(|n| n.last_child())
            .and_downcast::<gtk::Label>();
        if let Some(c) = &cover {
            c.set_art(it.track.as_ref().and_then(|t| t.art.as_ref()));
        }
        match &it.track {
            Some(t) => {
                if let Some(l) = &title {
                    l.set_label(&t.title);
                }
                if let Some(l) = &sub {
                    l.set_label(&format!("{} · {}", t.artist, t.album));
                }
                if let Some(l) = &quality {
                    l.set_label(&format::short_quality(&t.quality));
                }
                if let Some(l) = &time {
                    l.set_label(&format::track_time(t.duration_ms));
                }
                row.remove_css_class("missing");
                row.set_tooltip_text(None);
            }
            None => {
                let name = it
                    .path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if let Some(l) = &title {
                    l.set_label(&name);
                }
                if let Some(l) = &sub {
                    l.set_label(&crate::i18n::trf(
                        "Missing · {0}",
                        &[("0", &it.path.display())],
                    ));
                }
                if let Some(l) = &quality {
                    l.set_label("");
                }
                if let Some(l) = &time {
                    l.set_label("");
                }
                row.add_css_class("missing");
                row.set_tooltip_text(Some(&tr("This file isn’t in the library")));
            }
        }
        if let Some(b) = &remove {
            b.set_visible(!smart.get());
        }
    });
    factory
}

// ---------------------------------------------------------------- editing

/// Ask for a name and make a playlist holding `ids`. With `open`, show it.
pub fn new_playlist(ctx: &Ctx, ids: Vec<i64>, open: bool) {
    let entry = gtk::Entry::builder()
        .text(tr("New Playlist"))
        .activates_default(true)
        .build();
    let dialog = adw::AlertDialog::builder()
        .heading(tr("New Playlist"))
        .extra_child(&entry)
        .close_response("cancel")
        .default_response("create")
        .build();
    dialog.add_responses(&[
        ("cancel", tr("Cancel").as_str()),
        ("create", tr("Create").as_str()),
    ]);
    dialog.set_response_appearance("create", adw::ResponseAppearance::Suggested);
    {
        let d = dialog.clone();
        entry.connect_changed(move |e| {
            d.set_response_enabled("create", !e.text().trim().is_empty());
        });
    }
    let ctx2 = ctx.clone();
    let e = entry.clone();
    dialog.connect_response(None, move |_, r| {
        if r != "create" {
            return;
        }
        let name = e.text().trim().to_owned();
        let (ctx, ids) = (ctx2.clone(), ids.clone());
        glib::spawn_future_local(async move {
            let n = ids.len();
            let r = ctx
                .db
                .write(move |lib| {
                    let id = lib.create_playlist(&name, None)?;
                    let added = lib.add_to_playlist(id, &ids)?;
                    Ok((id, name, added))
                })
                .await;
            match r {
                Ok((id, name, added)) => {
                    changed(&ctx);
                    if n > 0 {
                        ctx.toast(&crate::i18n::trf(
                            "Added {0} to {name}",
                            &[
                                ("0", &format::count(added as u32, "track")),
                                ("name", &name),
                            ],
                        ));
                    }
                    if open {
                        open_playlist(&ctx, id);
                    }
                }
                Err(e) => ctx.error("Could not make the playlist", &e),
            }
        });
    });
    dialog.present(Some(&ctx.window));
    entry.grab_focus();
    entry.select_region(0, -1);
}

/// Choose a playlist to add `ids` to, or make a new one.
pub fn add_to_playlist(ctx: &Ctx, ids: Vec<i64>) {
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        let all = match ctx.db.query(|lib| lib.playlists()).await {
            Ok(v) => v,
            Err(e) => return ctx.error("Could not list playlists", &e),
        };
        let lists: Vec<PlaylistSummary> = all.into_iter().filter(|p| !p.smart).collect();
        if lists.is_empty() {
            return new_playlist(&ctx, ids, false);
        }
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        let dialog = adw::Dialog::builder()
            .title(crate::i18n::trf(
                "Add {0} to Playlist",
                &[("0", &format::count(ids.len() as u32, "Track"))],
            ))
            .content_width(420)
            .build();
        let new_row = adw::ActionRow::builder()
            .title(tr("New Playlist…"))
            .activatable(true)
            .build();
        new_row.add_prefix(&gtk::Image::from_icon_name("list-add-symbolic"));
        {
            let (ctx, ids, d) = (ctx.clone(), ids.clone(), dialog.clone());
            new_row.connect_activated(move |_| {
                d.close();
                new_playlist(&ctx, ids.clone(), false);
            });
        }
        list.append(&new_row);
        for p in lists {
            let row = adw::ActionRow::builder()
                .title(esc(&p.name))
                .subtitle(describe(&p))
                .activatable(true)
                .build();
            row.add_prefix(&gtk::Image::from_icon_name("view-list-bullet-symbolic"));
            let (ctx, ids, d) = (ctx.clone(), ids.clone(), dialog.clone());
            row.connect_activated(move |_| {
                d.close();
                let (ctx, ids, name) = (ctx.clone(), ids.clone(), p.name.clone());
                let id = p.id;
                glib::spawn_future_local(async move {
                    match ctx.db.write(move |lib| lib.add_to_playlist(id, &ids)).await {
                        Ok(n) => {
                            changed(&ctx);
                            let toast = adw::Toast::builder()
                                .title(crate::i18n::trf(
                                    "Added {0} to {1}",
                                    &[("0", &format::count(n as u32, "track")), ("1", &esc(&name))],
                                ))
                                .button_label(tr("Open"))
                                .build();
                            let c = ctx.clone();
                            toast.connect_button_clicked(move |_| open_playlist(&c, id));
                            crate::ctx::add_toast(&ctx, toast);
                        }
                        Err(e) => ctx.error("Could not add to the playlist", &e),
                    }
                });
            });
            list.append(&row);
        }
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(480)
            .child(
                &adw::Clamp::builder()
                    .margin_top(12)
                    .margin_bottom(18)
                    .margin_start(12)
                    .margin_end(12)
                    .child(&list)
                    .build(),
            )
            .build();
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.set_content(Some(&scroll));
        dialog.set_child(Some(&view));
        dialog.present(Some(&ctx.window));
    });
}

fn rename(ctx: &Ctx, id: i64, current: &str) {
    let entry = gtk::Entry::builder()
        .text(current)
        .activates_default(true)
        .build();
    let dialog = adw::AlertDialog::builder()
        .heading(tr("Rename Playlist"))
        .extra_child(&entry)
        .close_response("cancel")
        .default_response("rename")
        .build();
    dialog.add_responses(&[
        ("cancel", tr("Cancel").as_str()),
        ("rename", tr("Rename").as_str()),
    ]);
    dialog.set_response_appearance("rename", adw::ResponseAppearance::Suggested);
    {
        let d = dialog.clone();
        entry.connect_changed(move |e| {
            d.set_response_enabled("rename", !e.text().trim().is_empty());
        });
    }
    let ctx2 = ctx.clone();
    let e = entry.clone();
    dialog.connect_response(None, move |_, r| {
        if r != "rename" {
            return;
        }
        let name = e.text().trim().to_owned();
        let ctx = ctx2.clone();
        glib::spawn_future_local(async move {
            match ctx
                .db
                .write(move |lib| lib.rename_playlist(id, &name))
                .await
            {
                Ok(()) => changed(&ctx),
                Err(e) => ctx.error("Could not rename the playlist", &e),
            }
        });
    });
    dialog.present(Some(&ctx.window));
    entry.grab_focus();
}

fn delete(ctx: &Ctx, id: i64, name: &str) {
    let dialog = adw::AlertDialog::builder()
        .heading(tr("Delete Playlist?"))
        .body(crate::i18n::trf(
            "“{0}” will be deleted. The music in it is not touched.",
            &[("0", &esc(name))],
        ))
        .body_use_markup(true)
        .close_response("cancel")
        .default_response("cancel")
        .build();
    dialog.add_responses(&[
        ("cancel", tr("Cancel").as_str()),
        ("delete", tr("Delete").as_str()),
    ]);
    dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    let ctx2 = ctx.clone();
    dialog.connect_response(None, move |_, r| {
        if r != "delete" {
            return;
        }
        let ctx = ctx2.clone();
        glib::spawn_future_local(async move {
            match ctx.db.write(move |lib| lib.delete_playlist(id)).await {
                Ok(()) => changed(&ctx),
                Err(e) => ctx.error("Could not delete the playlist", &e),
            }
        });
    });
    dialog.present(Some(&ctx.window));
}

// ---------------------------------------------------------------- smart rules

const FORMATS: [(SmartFormat, &str); 5] = [
    (SmartFormat::Any, N_("Any")),
    (SmartFormat::HiRes, N_("Hi-Res")),
    (SmartFormat::Cd, N_("CD Quality")),
    (SmartFormat::Lossless, N_("Lossless")),
    (SmartFormat::Lossy, N_("Lossy")),
];
const ADDED: [(Option<u32>, &str); 5] = [
    (None, N_("Any Time")),
    (Some(7), N_("In the Last Week")),
    (Some(30), N_("In the Last Month")),
    (Some(90), N_("In the Last 3 Months")),
    (Some(365), N_("In the Last Year")),
];
const SORTS: [(SmartSort, &str); 6] = [
    (SmartSort::RecentlyAdded, N_("Recently Added")),
    (SmartSort::Album, N_("Artist and Album")),
    (SmartSort::Title, N_("Title")),
    (SmartSort::MostPlayed, N_("Most Played")),
    (SmartSort::RecentlyPlayed, N_("Recently Played")),
    (SmartSort::Random, N_("Random")),
];

fn combo(title: &str, names: &[&str], selected: usize) -> adw::ComboRow {
    let names: Vec<String> = names.iter().map(|n| tr(n)).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let row = adw::ComboRow::builder()
        .title(tr(title))
        .model(&gtk::StringList::new(&names))
        .build();
    row.set_selected(selected as u32);
    row
}

fn text(e: &adw::EntryRow) -> Option<String> {
    let t = e.text().trim().to_owned();
    (!t.is_empty()).then_some(t)
}

/// Create (`existing` = None) or edit a smart playlist.
pub fn smart_dialog(ctx: &Ctx, existing: Option<(i64, String, SmartRule)>) {
    let (name, rule) = match &existing {
        Some((_, n, r)) => (n.clone(), r.clone()),
        None => (
            "Hi-Res Added This Month".to_owned(),
            SmartRule {
                format: SmartFormat::HiRes,
                added_within_days: Some(30),
                ..Default::default()
            },
        ),
    };
    let name_row = adw::EntryRow::builder()
        .title(tr("Name"))
        .text(&name)
        .build();
    let format_row = combo(
        "Format",
        &FORMATS.map(|(_, n)| n),
        FORMATS
            .iter()
            .position(|(f, _)| *f == rule.format)
            .unwrap_or(0),
    );
    let added_row = combo(
        "Added",
        &ADDED.map(|(_, n)| n),
        ADDED
            .iter()
            .position(|(d, _)| *d == rule.added_within_days)
            .unwrap_or(0),
    );
    let entry = |title: &str, v: &Option<String>| {
        adw::EntryRow::builder()
            .title(title)
            .text(v.as_deref().unwrap_or(""))
            .build()
    };
    let genre = entry("Genre Contains", &rule.genre);
    let artist = entry("Artist Contains", &rule.artist);
    let composer = entry("Composer Contains", &rule.composer);
    let year = |title: &str, v: Option<i32>| {
        adw::EntryRow::builder()
            .title(title)
            .text(v.map(|y| y.to_string()).unwrap_or_default())
            .input_purpose(gtk::InputPurpose::Digits)
            .build()
    };
    let from = year("From Year", rule.year_from);
    let to = year("To Year", rule.year_to);
    let favourites = adw::SwitchRow::builder()
        .title(tr("Favourites Only"))
        .active(rule.favourites)
        .build();
    let plays = adw::SpinRow::with_range(0.0, 10_000.0, 1.0);
    plays.set_title(&tr("Played at Least"));
    plays.set_subtitle(&tr("Times; 0 for any"));
    plays.set_value(f64::from(rule.min_plays.unwrap_or(0)));
    let sort_row = combo(
        "Sort By",
        &SORTS.map(|(_, n)| n),
        SORTS.iter().position(|(s, _)| *s == rule.sort).unwrap_or(0),
    );
    let limit = adw::SpinRow::with_range(0.0, 10_000.0, 10.0);
    limit.set_title(&tr("At Most"));
    limit.set_subtitle(&tr("Tracks; 0 for no limit"));
    limit.set_value(f64::from(rule.limit.unwrap_or(0)));

    let matches = adw::PreferencesGroup::builder().title(tr("Match")).build();
    for w in [
        format_row.upcast_ref::<gtk::Widget>(),
        added_row.upcast_ref(),
        genre.upcast_ref(),
        artist.upcast_ref(),
        composer.upcast_ref(),
        from.upcast_ref(),
        to.upcast_ref(),
        favourites.upcast_ref(),
        plays.upcast_ref(),
    ] {
        matches.add(w);
    }
    let naming = adw::PreferencesGroup::new();
    naming.add(&name_row);
    let order = adw::PreferencesGroup::builder().title(tr("Order")).build();
    order.add(&sort_row);
    order.add(&limit);
    let prefs = adw::PreferencesPage::new();
    prefs.add(&naming);
    prefs.add(&matches);
    prefs.add(&order);

    let cancel = gtk::Button::with_label(&tr("Cancel"));
    let save = gtk::Button::builder()
        .label(if existing.is_some() { "Save" } else { "Create" })
        .css_classes(["suggested-action"])
        .build();
    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .build();
    header.pack_start(&cancel);
    header.pack_end(&save);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&prefs));
    let dialog = adw::Dialog::builder()
        .title(if existing.is_some() {
            "Edit Smart Playlist"
        } else {
            "New Smart Playlist"
        })
        .content_width(520)
        .content_height(720)
        .child(&view)
        .build();
    {
        let d = dialog.clone();
        cancel.connect_clicked(move |_| {
            d.close();
        });
    }

    let read = {
        let (favourites, plays) = (favourites.clone(), plays.clone());
        let (format_row, added_row, genre, artist, composer, from, to, sort_row, limit) = (
            format_row.clone(),
            added_row.clone(),
            genre.clone(),
            artist.clone(),
            composer.clone(),
            from.clone(),
            to.clone(),
            sort_row.clone(),
            limit.clone(),
        );
        move || -> Result<SmartRule, String> {
            let year = |e: &adw::EntryRow| -> Result<Option<i32>, String> {
                match text(e) {
                    None => Ok(None),
                    Some(t) => t
                        .parse::<i32>()
                        .map(Some)
                        .map_err(|_| crate::i18n::trf("“{t}” isn’t a year", &[("t", &t)])),
                }
            };
            Ok(SmartRule {
                format: FORMATS[format_row.selected() as usize % FORMATS.len()].0,
                added_within_days: ADDED[added_row.selected() as usize % ADDED.len()].0,
                genre: text(&genre),
                artist: text(&artist),
                composer: text(&composer),
                year_from: year(&from)?,
                year_to: year(&to)?,
                favourites: favourites.is_active(),
                min_plays: Some(plays.value() as u32).filter(|n| *n > 0),
                sort: SORTS[sort_row.selected() as usize % SORTS.len()].0,
                limit: Some(limit.value() as u32).filter(|n| *n > 0),
            })
        }
    };
    let read = Rc::new(read);

    // Live count of what the rule matches.
    let generation = Rc::new(Cell::new(0u64));
    let update = {
        let (ctx, read, matches, save, name_row) = (
            ctx.clone(),
            read.clone(),
            matches.clone(),
            save.clone(),
            name_row.clone(),
        );
        move || {
            let ok_name = text(&name_row).is_some();
            match read() {
                Err(e) => {
                    matches.set_description(Some(&e));
                    save.set_sensitive(false);
                }
                Ok(rule) => {
                    save.set_sensitive(ok_name);
                    let g = generation.get() + 1;
                    generation.set(g);
                    let (ctx, matches, generation) =
                        (ctx.clone(), matches.clone(), generation.clone());
                    glib::spawn_future_local(async move {
                        let n = ctx
                            .db
                            .query(move |lib| lib.smart_track_ids(&rule))
                            .await
                            .map(|v| v.len());
                        if generation.get() != g {
                            return;
                        }
                        matches.set_description(Some(&match n {
                            Ok(n) => crate::i18n::trf(
                                "{0} now",
                                &[("0", &format::count(n as u32, "track"))],
                            ),
                            Err(e) => e.to_string(),
                        }));
                    });
                }
            }
        }
    };
    let update = Rc::new(update);
    for e in [&name_row, &genre, &artist, &composer, &from, &to] {
        let u = update.clone();
        e.connect_changed(move |_| u());
    }
    for c in [&format_row, &added_row, &sort_row] {
        let u = update.clone();
        c.connect_selected_notify(move |_| u());
    }
    {
        let u = update.clone();
        limit.connect_value_notify(move |_| u());
        let u = update.clone();
        plays.connect_value_notify(move |_| u());
        let u = update.clone();
        favourites.connect_active_notify(move |_| u());
    }
    update();

    {
        let (ctx, d) = (ctx.clone(), dialog.clone());
        let id = existing.as_ref().map(|(id, ..)| *id);
        save.connect_clicked(move |_| {
            let (Ok(rule), Some(name)) = (read(), text(&name_row)) else {
                return;
            };
            d.close();
            let ctx = ctx.clone();
            glib::spawn_future_local(async move {
                let r = ctx
                    .db
                    .write(move |lib| match id {
                        Some(id) => {
                            lib.rename_playlist(id, &name)?;
                            lib.set_playlist_rule(id, &rule)?;
                            Ok(id)
                        }
                        None => lib.create_playlist(&name, Some(&rule)),
                    })
                    .await;
                match r {
                    Ok(new_id) => {
                        changed(&ctx);
                        if id.is_none() {
                            open_playlist(&ctx, new_id);
                        }
                    }
                    Err(e) => ctx.error("Could not save the smart playlist", &e),
                }
            });
        });
    }
    dialog.present(Some(&ctx.window));
}

// ---------------------------------------------------------------- M3U

fn m3u_filter() -> gio::ListStore {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some("Playlists (M3U)"));
    filter.add_suffix("m3u");
    filter.add_suffix("m3u8");
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    filters
}

fn import_m3u(ctx: &Ctx) {
    let dialog = gtk::FileDialog::builder()
        .title(tr("Import Playlist"))
        .modal(true)
        .filters(&m3u_filter())
        .build();
    let ctx2 = ctx.clone();
    dialog.open(Some(&ctx.window), gio::Cancellable::NONE, move |r| {
        if let Some(path) = r.ok().and_then(|f| f.path()) {
            import_m3u_file(&ctx2, path);
        }
    });
}

pub fn import_m3u_file(ctx: &Ctx, path: PathBuf) {
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        let read = runtime().spawn_blocking(move || read_m3u(&path)).await;
        let m = match read {
            Ok(Ok(m)) => m,
            Ok(Err(e)) => return ctx.error("Could not read the playlist", &e.into()),
            Err(e) => return ctx.error("Could not read the playlist", &e.into()),
        };
        let r = ctx
            .db
            .write(move |lib| {
                let id = lib.create_playlist(&m.name, None)?;
                lib.set_playlist_paths(id, &m.paths)?;
                let d = lib.playlist(id)?;
                Ok((id, d))
            })
            .await;
        match r {
            Ok((id, Some(d))) => {
                changed(&ctx);
                let missing = d.items.iter().filter(|i| i.track.is_none()).count();
                let mut msg = crate::i18n::trf(
                    "Imported {0}: {1}",
                    &[
                        ("0", &d.name),
                        ("1", &format::count(d.items.len() as u32, "track")),
                    ],
                );
                if missing > 0 {
                    msg = crate::i18n::trf(
                        "{msg}, {missing} not in the library",
                        &[("msg", &msg), ("missing", &missing)],
                    );
                }
                ctx.toast(&esc(&msg));
                open_playlist(&ctx, id);
            }
            Ok((_, None)) => {}
            Err(e) => ctx.error("Could not import the playlist", &e),
        }
    });
}

fn export_m3u(ctx: &Ctx, d: &PlaylistDetail) {
    let dialog = gtk::FileDialog::builder()
        .title(tr("Export Playlist"))
        .modal(true)
        .initial_name(format!("{}.m3u8", d.name.replace('/', "-")))
        .filters(&m3u_filter())
        .build();
    let ctx2 = ctx.clone();
    let items = d.items.clone();
    dialog.save(Some(&ctx.window), gio::Cancellable::NONE, move |r| {
        let Some(path) = r.ok().and_then(|f| f.path()) else {
            return;
        };
        let (ctx, items) = (ctx2.clone(), items.clone());
        glib::spawn_future_local(async move {
            let p = path.clone();
            match runtime()
                .spawn_blocking(move || write_m3u(&p, &items))
                .await
            {
                Ok(Ok(())) => ctx.toast(&esc(&crate::i18n::trf(
                    "Saved {0}",
                    &[("0", &path.file_name().unwrap_or_default().to_string_lossy())],
                ))),
                Ok(Err(e)) => ctx.error("Could not save the playlist", &e.into()),
                Err(e) => ctx.error("Could not save the playlist", &e.into()),
            }
        });
    });
}
