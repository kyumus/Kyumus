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

/// Hits shown per kind until "Show All" is pressed.
const SHOWN: usize = 12;
/// Hits fetched per kind: enough for any one artist's albums.
const FETCH: u32 = 500;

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
            let hits = match this.ctx.db.query(move |lib| lib.search(&text, FETCH)).await {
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
        {
            let ctx = ctx.clone();
            self.section("Artists", artists, move |items| {
                let ctx = ctx.clone();
                grid::wrap(items, 110, true, show_hit, move |h: &SearchHit| {
                    ctx::open_artist(&ctx, h.id)
                })
                .upcast()
            });
        }
        {
            let ctx = ctx.clone();
            self.section("Albums", albums, move |items| {
                let ctx = ctx.clone();
                grid::wrap(items, 140, false, show_hit, move |h: &SearchHit| {
                    ctx::open_album(&ctx, h.id)
                })
                .upcast()
            });
        }
        {
            let ctx = ctx.clone();
            self.section("Tracks", tracks, move |items| track_list(&ctx, items));
        }
    }

    /// A titled section showing the first [`SHOWN`] hits, with "Show All"
    /// when there are more.
    fn section(
        &self,
        title: &str,
        hits: Vec<SearchHit>,
        build: impl Fn(Vec<SearchHit>) -> gtk::Widget + 'static,
    ) {
        if hits.is_empty() {
            return;
        }
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let label = grid::section_title(&tr(title));
        label.set_hexpand(true);
        header.append(&label);
        self.results.append(&header);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        self.results.append(&body);
        if hits.len() <= SHOWN {
            body.append(&build(hits));
            return;
        }
        body.append(&build(hits[..SHOWN].to_vec()));
        let more = gtk::Button::builder()
            .label(crate::i18n::trf(
                "Show All {count}",
                &[("count", &hits.len().to_string())],
            ))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        header.append(&more);
        more.connect_clicked(move |b| {
            b.set_visible(false);
            if let Some(child) = body.first_child() {
                body.remove(&child);
            }
            body.append(&build(hits.clone()));
        });
    }
}

fn track_list(ctx: &Ctx, tracks: Vec<SearchHit>) -> gtk::Widget {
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
        // Format and length, as on the album page and in Tracks.
        if let Some(q) = &t.quality {
            row.add_suffix(
                &gtk::Label::builder()
                    .label(crate::format::short_quality(q))
                    .tooltip_text(q.to_string())
                    .css_classes(["dim-label", "caption", "numeric"])
                    .build(),
            );
        }
        if let Some(ms) = t.duration_ms {
            row.add_suffix(
                &gtk::Label::builder()
                    .label(crate::format::track_time(ms))
                    .width_chars(5)
                    .xalign(1.0)
                    .css_classes(["dim-label", "numeric"])
                    .build(),
            );
        }
        let ctx = ctx.clone();
        let album = t.album_id;
        row.connect_activated(move |_| {
            if let Some(id) = album {
                ctx::open_album(&ctx, id);
            }
        });
        list.append(&row);
    }
    list.upcast()
}

fn show_hit(tile: &Tile, h: &SearchHit) {
    tile.show(&h.label, &h.detail, h.art.as_ref(), None);
}
