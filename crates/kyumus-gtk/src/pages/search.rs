//! Search results, updated as you type: artists, albums, then tracks.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use adw::glib;
use adw::prelude::*;
use kyumus_library::{SearchHit, SearchKind};

use crate::ctx::{self, Ctx};
use crate::i18n::tr;
use crate::widgets::cover::CoverImage;
use crate::widgets::grid;
use crate::widgets::tile::Tile;

const PER_KIND: u32 = 12;

pub struct SearchPage {
    pub page: adw::NavigationPage,
    ctx: Ctx,
    results: gtk::Box,
    stack: gtk::Stack,
    generation: Rc<Cell<u64>>,
}

impl SearchPage {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let results = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .css_classes(["search-results"])
            .build();
        let clamp = adw::Clamp::builder()
            .maximum_size(1100)
            .child(&results)
            .build();
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&clamp)
            .vexpand(true)
            .build();
        let none = adw::StatusPage::builder()
            .icon_name("system-search-symbolic")
            .title(tr("No Results"))
            .description(tr("Try a different search"))
            .build();
        let stack = gtk::Stack::new();
        stack.add_named(&scroller, Some("results"));
        stack.add_named(&none, Some("none"));

        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.set_content(Some(&stack));
        let page = adw::NavigationPage::builder()
            .title(tr("Search"))
            .tag("search")
            .child(&view)
            .build();
        Rc::new(Self {
            page,
            ctx: ctx.clone(),
            results,
            stack,
            generation: Rc::default(),
        })
    }

    pub fn search(self: &Rc<Self>, text: String) {
        let g = self.generation.get() + 1;
        self.generation.set(g);
        let this = self.clone();
        glib::spawn_future_local(async move {
            let start = Instant::now();
            let hits = match this
                .ctx
                .db
                .query(move |lib| lib.search(&text, PER_KIND))
                .await
            {
                Ok(h) => h,
                Err(e) => return this.ctx.error("Search failed", &e),
            };
            if this.generation.get() != g {
                return;
            }
            this.show(hits);
            ctx::debug_timing("search", start);
        });
    }

    fn show(&self, hits: Vec<SearchHit>) {
        while let Some(child) = self.results.first_child() {
            self.results.remove(&child);
        }
        self.stack
            .set_visible_child_name(if hits.is_empty() { "none" } else { "results" });
        let of = |kind| {
            hits.iter()
                .filter(|h| h.kind == kind)
                .cloned()
                .collect::<Vec<_>>()
        };
        let (artists, albums, tracks) = (
            of(SearchKind::Artist),
            of(SearchKind::Album),
            of(SearchKind::Track),
        );
        let ctx = &self.ctx;
        if !artists.is_empty() {
            self.results.append(&grid::section_title("Artists"));
            let ctx = ctx.clone();
            self.results.append(&grid::wrap(
                artists,
                110,
                true,
                show_hit,
                move |h: &SearchHit| ctx::open_artist(&ctx, h.id),
            ));
        }
        if !albums.is_empty() {
            self.results.append(&grid::section_title("Albums"));
            let ctx = ctx.clone();
            self.results.append(&grid::wrap(
                albums,
                140,
                false,
                show_hit,
                move |h: &SearchHit| ctx::open_album(&ctx, h.id),
            ));
        }
        if !tracks.is_empty() {
            self.results.append(&grid::section_title("Tracks"));
            let list = gtk::ListBox::builder()
                .selection_mode(gtk::SelectionMode::None)
                .css_classes(["boxed-list"])
                .build();
            for t in tracks {
                let row = adw::ActionRow::builder()
                    .title(super::artist::glib_escape(&t.label))
                    .subtitle(super::artist::glib_escape(&t.detail))
                    .activatable(true)
                    .build();
                let cover = CoverImage::new(40);
                cover.set_art(t.art.as_ref());
                cover.set_valign(gtk::Align::Center);
                row.add_prefix(&cover);
                let ctx = ctx.clone();
                let album = t.album_id;
                row.connect_activated(move |_| {
                    if let Some(id) = album {
                        ctx::open_album(&ctx, id);
                    }
                });
                list.append(&row);
            }
            self.results.append(&list);
        }
    }
}

fn show_hit(tile: &Tile, h: &SearchHit) {
    tile.show(&h.label, &h.detail, h.art.as_ref(), None);
}
