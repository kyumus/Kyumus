//! Every track (from each album's best copy) in a sortable table.

use std::cmp::Ordering;
use std::time::Instant;

use adw::prelude::*;
use adw::{gio, glib};
use kyumus_library::TrackListRow;

use crate::ctx::{self, Ctx};
use crate::format;
use crate::i18n::tr;

const FIRST_CHUNK: usize = 400;
const CHUNK: usize = 10_000;

type Text = fn(&TrackListRow) -> String;
type Cmp = fn(&TrackListRow, &TrackListRow) -> Ordering;

fn by_key<K: Ord>(
    a: &TrackListRow,
    b: &TrackListRow,
    key: impl Fn(&TrackListRow) -> K,
) -> Ordering {
    key(a).cmp(&key(b))
}

pub fn page(ctx: &Ctx) -> adw::NavigationPage {
    let store = gio::ListStore::new::<glib::BoxedAnyObject>();
    let sorted = gtk::SortListModel::new(Some(store.clone()), None::<gtk::Sorter>);
    let selection = gtk::SingleSelection::builder()
        .model(&sorted)
        .autoselect(false)
        .can_unselect(true)
        .build();
    let table = gtk::ColumnView::builder()
        .model(&selection)
        .show_column_separators(false)
        .show_row_separators(false)
        .reorderable(false)
        .css_classes(["data-table", "track-table"])
        .build();
    sorted.set_sorter(table.sorter().as_ref());

    let columns: [(&str, bool, Text, Cmp); 6] = [
        (
            "Title",
            true,
            |t| t.title.clone(),
            |a, b| by_key(a, b, |t| t.title.to_lowercase()),
        ),
        (
            "Artist",
            true,
            |t| t.artist.clone(),
            |a, b| by_key(a, b, |t| t.artist.to_lowercase()),
        ),
        (
            "Album",
            true,
            |t| t.album.clone(),
            |a, b| by_key(a, b, |t| (t.album.to_lowercase(), t.disc, t.track)),
        ),
        (
            "Year",
            false,
            |t| t.year.map(|y| y.to_string()).unwrap_or_default(),
            |a, b| by_key(a, b, |t| t.year),
        ),
        (
            "Format",
            false,
            |t| {
                let q = format::short_quality(&t.quality);
                if t.preemphasis {
                    crate::i18n::trf("{q} · Pre-emphasis", &[("q", &q)])
                } else {
                    q
                }
            },
            |a, b| {
                by_key(a, b, |t| {
                    (
                        t.quality.lossless,
                        t.quality.bit_depth,
                        t.quality.sample_rate,
                    )
                })
            },
        ),
        (
            "Time",
            false,
            |t| format::track_time(t.duration_ms),
            |a, b| by_key(a, b, |t| t.duration_ms),
        ),
    ];
    for (title, expand, text, cmp) in columns {
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(move |_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
            let label = gtk::Label::builder()
                .xalign(if expand { 0.0 } else { 1.0 })
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build();
            if !expand {
                label.add_css_class("numeric");
                label.add_css_class("dim-label");
            }
            item.set_child(Some(&label));
        });
        factory.connect_bind(move |_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
            if let (Some(label), Some(obj)) = (
                item.child().and_downcast::<gtk::Label>(),
                item.item().and_downcast::<glib::BoxedAnyObject>(),
            ) {
                label.set_label(&text(&obj.borrow::<TrackListRow>()));
            }
        });
        let sorter = gtk::CustomSorter::new(move |a, b| {
            let a = a.downcast_ref::<glib::BoxedAnyObject>().expect("row");
            let b = b.downcast_ref::<glib::BoxedAnyObject>().expect("row");
            cmp(&a.borrow::<TrackListRow>(), &b.borrow::<TrackListRow>()).into()
        });
        let column = gtk::ColumnViewColumn::builder()
            .title(title)
            .factory(&factory)
            .sorter(&sorter)
            .expand(expand)
            .resizable(true)
            .build();
        table.append_column(&column);
    }
    {
        let ctx = ctx.clone();
        // Play from this track on, down the list as currently sorted.
        table.connect_activate(move |table, pos| {
            let Some(model) = table.model() else { return };
            let end = model.n_items().min(pos + 1000);
            let ids: Vec<i64> = (pos..end)
                .filter_map(|i| model.item(i).and_downcast::<glib::BoxedAnyObject>())
                .map(|o| o.borrow::<TrackListRow>().id)
                .collect();
            let p = ctx.player.clone();
            let shuffle = p.engine().shuffle();
            let ctx = ctx.clone();
            glib::spawn_future_local(async move {
                if let Err(e) = p.play(ids, Some(0), shuffle).await {
                    ctx.error("Could not play", &e);
                }
            });
        });
    }

    // The table scrolls sideways on windows narrower than its columns.
    let scroller = gtk::ScrolledWindow::builder()
        .child(&table)
        .vexpand(true)
        .build();
    let heading = adw::WindowTitle::new("Tracks", "");
    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&heading));
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&scroller));
    let page = adw::NavigationPage::builder()
        .title(tr("Tracks"))
        .tag("tracks")
        .child(&view)
        .build();

    let load = {
        let ctx = ctx.clone();
        move || {
            let ctx = ctx.clone();
            let store = store.clone();
            let heading = heading.clone();
            glib::spawn_future_local(async move {
                let start = Instant::now();
                // First screenful now, the rest after, in chunks, so the
                // page fills at once even with 100k tracks.
                let first = FIRST_CHUNK as u32;
                match ctx
                    .db
                    .query(move |lib| lib.track_list(0, Some(first)))
                    .await
                {
                    Ok(rows) => {
                        crate::widgets::grid::fill(&store, rows);
                        ctx::debug_timing("track list", start);
                    }
                    Err(e) => return ctx.error("Could not list tracks", &e),
                }
                match ctx.db.query(move |lib| lib.track_list(first, None)).await {
                    Ok(rows) => {
                        let total = store.n_items() + rows.len() as u32;
                        heading.set_subtitle(&format::count(total, "track"));
                        let mut rows = rows.into_iter();
                        loop {
                            let chunk: Vec<glib::BoxedAnyObject> = rows
                                .by_ref()
                                .take(CHUNK)
                                .map(glib::BoxedAnyObject::new)
                                .collect();
                            if chunk.is_empty() {
                                break;
                            }
                            store.extend_from_slice(&chunk);
                            glib::timeout_future(std::time::Duration::ZERO).await;
                        }
                        ctx::debug_timing("track list complete", start);
                    }
                    Err(e) => ctx.error("Could not list tracks", &e),
                }
            });
        }
    };
    super::people::reload_on_change(ctx, &page, load);
    page
}
