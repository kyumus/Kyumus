//! A cover grid of albums, sortable and filterable by format. Used for the
//! Albums section and for genre pages.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use adw::prelude::*;
use adw::{gio, glib};
use kyumus_library::{AlbumQuery, AlbumScope, AlbumSort, AlbumSummary, FormatFilter};

use crate::ctx::{self, Ctx};
use crate::i18n::{N_, tr};
use crate::widgets::grid::{self, TILE};
use crate::widgets::tile::Tile;

const SORTS: [(&str, AlbumSort); 5] = [
    (N_("Artist"), AlbumSort::Artist),
    (N_("Title"), AlbumSort::Title),
    (N_("Year"), AlbumSort::Year),
    (N_("Recently Added"), AlbumSort::RecentlyAdded),
    (N_("Most Played"), AlbumSort::MostPlayed),
];

const FORMATS: [(&str, &str, FormatFilter); 4] = [
    ("all", N_("All"), FormatFilter::All),
    ("hires", N_("Hi-Res"), FormatFilter::HiRes),
    ("cd", N_("CD"), FormatFilter::Cd),
    ("lossy", N_("Lossy"), FormatFilter::Lossy),
];

pub fn page(ctx: &Ctx, scope: AlbumScope, title: &str, tag: &str) -> adw::NavigationPage {
    page_with(ctx, scope, title, tag, None)
}

/// [`page`], with an extra button in the header.
pub fn page_with(
    ctx: &Ctx,
    scope: AlbumScope,
    title: &str,
    tag: &str,
    extra: Option<&gtk::Widget>,
) -> adw::NavigationPage {
    let store = gio::ListStore::new::<glib::BoxedAnyObject>();
    let open = {
        let ctx = ctx.clone();
        move |a: &AlbumSummary| ctx::open_album(&ctx, a.id)
    };
    let grid = grid::grid_view(&store, TILE, false, Tile::show_album, open);
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&grid)
        .vexpand(true)
        .build();

    let empty = adw::StatusPage::builder()
        .icon_name("media-optical-cd-audio-symbolic")
        .title(tr("No Albums"))
        .description(tr("Nothing here matches the chosen format"))
        .build();
    let stack = gtk::Stack::new();
    stack.add_named(&scroller, Some("grid"));
    stack.add_named(&empty, Some("empty"));

    // Controls: format toggles and sort order.
    let formats = adw::ToggleGroup::builder()
        .css_classes(["round"])
        .valign(gtk::Align::Center)
        .build();
    for (name, label, _) in FORMATS {
        formats.add(adw::Toggle::builder().name(name).label(tr(label)).build());
    }
    formats.set_active_name(Some("all"));
    let sort =
        gtk::DropDown::from_strings(&SORTS.map(|(l, _)| tr(l)).each_ref().map(String::as_str));
    sort.set_valign(gtk::Align::Center);
    sort.set_tooltip_text(Some(&tr("Sort Albums")));

    let heading = adw::WindowTitle::new(title, "");
    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&heading));
    header.pack_end(&sort);
    if let Some(w) = extra {
        header.pack_end(w);
    }
    let controls = gtk::CenterBox::builder()
        .center_widget(&formats)
        .css_classes(["toolbar", "grid-controls"])
        .build();

    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.add_top_bar(&controls);
    view.set_content(Some(&stack));

    let page = adw::NavigationPage::builder()
        .title(title)
        .tag(tag)
        .child(&view)
        .build();

    let query = Rc::new(Cell::new(AlbumQuery {
        scope,
        ..Default::default()
    }));
    let generation = Rc::new(Cell::new(0u64));
    let reload = {
        let ctx = ctx.clone();
        let store = store.clone();
        let query = query.clone();
        let stack = stack.clone();
        let heading = heading.downgrade();
        let scroller = scroller.downgrade();
        Rc::new(move || {
            let q = query.get();
            let g = generation.get() + 1;
            generation.set(g);
            let generation = generation.clone();
            let ctx = ctx.clone();
            let store = store.clone();
            let stack = stack.clone();
            let heading = heading.clone();
            let scroller = scroller.clone();
            glib::spawn_future_local(async move {
                let start = Instant::now();
                let albums = match ctx.db.query(move |lib| lib.album_list(&q)).await {
                    Ok(a) => a,
                    Err(e) => return ctx.error("Could not list albums", &e),
                };
                if generation.get() != g {
                    return; // a newer reload superseded this one
                }
                ctx::debug_timing("album grid query", start);
                let n = albums.len();
                grid::fill(&store, albums);
                stack.set_visible_child_name(if n == 0 { "empty" } else { "grid" });
                if let Some(h) = heading.upgrade() {
                    h.set_subtitle(&crate::format::count(n as u32, "album"));
                }
                if let Some(s) = scroller.upgrade() {
                    s.vadjustment().set_value(0.0);
                }
                ctx::debug_timing("album grid", start);
            });
        })
    };

    {
        let query = query.clone();
        let reload = reload.clone();
        formats.connect_active_name_notify(move |f| {
            let name = f.active_name();
            let filter = FORMATS
                .iter()
                .find(|(n, _, _)| Some(*n) == name.as_deref())
                .map_or(FormatFilter::All, |(_, _, f)| *f);
            query.set(AlbumQuery {
                filter,
                ..query.get()
            });
            reload();
        });
    }
    {
        let query = query.clone();
        let reload = reload.clone();
        sort.connect_selected_notify(move |d| {
            let sort = SORTS
                .get(d.selected() as usize)
                .map_or(AlbumSort::Artist, |(_, s)| *s);
            query.set(AlbumQuery {
                sort,
                ..query.get()
            });
            reload();
        });
    }
    {
        let page = page.downgrade();
        let reload = reload.clone();
        ctx.on_library_changed(move || {
            let alive = page.upgrade().is_some();
            if alive {
                reload();
            }
            alive
        });
    }
    reload();
    page
}
