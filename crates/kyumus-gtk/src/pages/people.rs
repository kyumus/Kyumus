//! Grids of artists, composers and genres.

use std::time::Instant;

use adw::prelude::*;
use adw::{gio, glib};
use kyumus_library::{ArtistRole, ArtistSummary, GenreSummary};

use crate::ctx::{self, Ctx};
use crate::widgets::grid::{self, SMALL_TILE};
use crate::widgets::tile::Tile;

pub fn artists_page(ctx: &Ctx, role: ArtistRole) -> adw::NavigationPage {
    let (title, tag) = match role {
        ArtistRole::AlbumArtist => ("Artists", "artists"),
        ArtistRole::Composer => ("Composers", "composers"),
    };
    let store = gio::ListStore::new::<glib::BoxedAnyObject>();
    let open = {
        let ctx = ctx.clone();
        move |a: &ArtistSummary| ctx::open_artist(&ctx, a.id)
    };
    let grid = grid::grid_view(&store, SMALL_TILE, true, Tile::show_artist, open);
    let (page, heading) = shell(title, tag, &grid);
    let load = {
        let ctx = ctx.clone();
        move || {
            let ctx = ctx.clone();
            let store = store.clone();
            let heading = heading.clone();
            glib::spawn_future_local(async move {
                let start = Instant::now();
                match ctx.db.query(move |lib| lib.artists(role)).await {
                    Ok(list) => {
                        heading.set_subtitle(&crate::format::count(list.len() as u32, "artist"));
                        grid::fill(&store, list);
                        ctx::debug_timing(tag, start);
                    }
                    Err(e) => ctx.error("Could not list artists", &e),
                }
            });
        }
    };
    reload_on_change(ctx, &page, load);
    page
}

pub fn genres_page(ctx: &Ctx) -> adw::NavigationPage {
    let store = gio::ListStore::new::<glib::BoxedAnyObject>();
    let open = {
        let ctx = ctx.clone();
        move |g: &GenreSummary| ctx::open_genre(&ctx, g.id, &g.name)
    };
    let grid = grid::grid_view(&store, SMALL_TILE, false, Tile::show_genre, open);
    let (page, heading) = shell("Genres", "genres", &grid);
    let load = {
        let ctx = ctx.clone();
        move || {
            let ctx = ctx.clone();
            let store = store.clone();
            let heading = heading.clone();
            glib::spawn_future_local(async move {
                match ctx.db.query(|lib| lib.genres()).await {
                    Ok(list) => {
                        heading.set_subtitle(&crate::format::count(list.len() as u32, "genre"));
                        grid::fill(&store, list);
                    }
                    Err(e) => ctx.error("Could not list genres", &e),
                }
            });
        }
    };
    reload_on_change(ctx, &page, load);
    page
}

fn shell(title: &str, tag: &str, grid: &gtk::GridView) -> (adw::NavigationPage, adw::WindowTitle) {
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(grid)
        .vexpand(true)
        .build();
    let heading = adw::WindowTitle::new(title, "");
    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&heading));
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&scroller));
    let page = adw::NavigationPage::builder()
        .title(title)
        .tag(tag)
        .child(&view)
        .build();
    (page, heading)
}

pub fn reload_on_change(ctx: &Ctx, page: &adw::NavigationPage, load: impl Fn() + 'static) {
    load();
    let page = page.downgrade();
    ctx.on_library_changed(move || {
        let alive = page.upgrade().is_some();
        if alive {
            load();
        }
        alive
    });
}
