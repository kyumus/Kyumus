//! An artist's page: their albums, albums they appear on, and, for
//! composers, their works gathered across every recording.

use adw::prelude::*;
use kyumus_library::{AlbumQuery, AlbumScope, AlbumSort, AlbumSummary, Work};

use crate::ctx::{self, Ctx};
use crate::format;
use crate::widgets::cover::CoverImage;
use crate::widgets::grid::{self, SMALL_TILE};
use crate::widgets::tile::Tile;

struct Data {
    info: kyumus_library::ArtistInfo,
    albums: Vec<AlbumSummary>,
    appears_on: Vec<AlbumSummary>,
    works: Vec<Work>,
}

pub async fn page(ctx: &Ctx, id: i64) -> anyhow::Result<Option<adw::NavigationPage>> {
    let data = ctx
        .db
        .query(move |lib| {
            let Some(info) = lib.artist(id)? else {
                return Ok(None);
            };
            let by_year = |scope| AlbumQuery {
                sort: AlbumSort::Year,
                scope,
                ..Default::default()
            };
            let mut albums = lib.album_list(&by_year(AlbumScope::Artist(id)))?;
            let mut appears_on = lib.album_list(&by_year(AlbumScope::AppearsOn(id)))?;
            // Oldest first reads as a discography.
            albums.reverse();
            appears_on.reverse();
            let works = if info.composed_tracks > 0 {
                lib.works(id)?
            } else {
                Vec::new()
            };
            Ok(Some(Data {
                info,
                albums,
                appears_on,
                works,
            }))
        })
        .await?;
    Ok(data.map(|d| build(ctx, d)))
}

fn build(ctx: &Ctx, d: Data) -> adw::NavigationPage {
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .css_classes(["artist-content"])
        .build();

    // Header: the newest cover as a round portrait, name, counts.
    let portrait = CoverImage::new(140);
    portrait.set_round(true);
    portrait.set_art(
        d.albums
            .iter()
            .chain(&d.appears_on)
            .rev()
            .find_map(|a| a.art.as_ref()),
    );
    let mut counts = Vec::new();
    if !d.albums.is_empty() {
        counts.push(format::count(d.albums.len() as u32, "album"));
    }
    if !d.appears_on.is_empty() {
        counts.push(crate::i18n::trf(
            "appears on {0}",
            &[("0", &d.appears_on.len())],
        ));
    }
    if !d.works.is_empty() {
        counts.push(format::count(d.works.len() as u32, "work"));
    }
    let names = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .valign(gtk::Align::Center)
        .spacing(4)
        .build();
    names.append(
        &gtk::Label::builder()
            .label(&d.info.name)
            .xalign(0.0)
            .wrap(true)
            .selectable(true)
            .css_classes(["title-1"])
            .build(),
    );
    names.append(
        &gtk::Label::builder()
            .label(counts.join(" · "))
            .xalign(0.0)
            .css_classes(["dim-label"])
            .build(),
    );
    let head = gtk::Box::builder().spacing(24).margin_bottom(12).build();
    head.append(&portrait);
    head.append(&names);
    content.append(&head);

    // Composers known mostly for their works lead with them.
    let works_first = d.albums.is_empty() && !d.works.is_empty();
    if works_first {
        content.append(&grid::section_title("Works"));
        content.append(&works(ctx, &d.works));
    }
    let open = |ctx: &Ctx| {
        let ctx = ctx.clone();
        move |a: &AlbumSummary| ctx::open_album(&ctx, a.id)
    };
    if !d.albums.is_empty() {
        content.append(&grid::section_title("Albums"));
        content.append(&grid::wrap(
            d.albums,
            SMALL_TILE,
            false,
            show_album_with_year,
            open(ctx),
        ));
    }
    if !d.works.is_empty() && !works_first {
        content.append(&grid::section_title("Works"));
        content.append(&works(ctx, &d.works));
    }
    if !d.appears_on.is_empty() {
        content.append(&grid::section_title("Appears On"));
        content.append(&grid::wrap(
            d.appears_on,
            SMALL_TILE,
            false,
            Tile::show_album,
            open(ctx),
        ));
    }

    let clamp = adw::Clamp::builder()
        .maximum_size(1200)
        .child(&content)
        .build();
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&clamp)
        .vexpand(true)
        .build();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&scroller));
    adw::NavigationPage::builder()
        .title(&d.info.name)
        .tag(format!("artist-{}", d.info.id))
        .child(&view)
        .build()
}

/// On an artist's own page the artist line is redundant; show the year.
fn show_album_with_year(tile: &Tile, a: &AlbumSummary) {
    let badge = a.best.is_hi_res().then(|| format::short_quality(&a.best));
    let year = a.year.map(|y| y.to_string()).unwrap_or_default();
    tile.show(&a.title, &year, a.art.as_ref(), badge.as_deref());
}

/// Works as expandable rows, each listing the albums that record it.
fn works(ctx: &Ctx, works: &[Work]) -> gtk::ListBox {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    for w in works {
        let n = w.recordings.len() as u32;
        let movements: u32 = w.recordings.iter().map(|r| r.tracks).max().unwrap_or(0);
        let mut sub = vec![format::count(n, "recording")];
        if w.multi_part && movements > 1 {
            sub.push(format::count(movements, "movement"));
        }
        let row = adw::ExpanderRow::builder()
            .title(glib_escape(&w.title))
            .subtitle(sub.join(" · "))
            .build();
        let thumb = CoverImage::new(40);
        thumb.set_art(w.recordings.first().and_then(|r| r.art.as_ref()));
        thumb.set_valign(gtk::Align::Center);
        row.add_prefix(&thumb);
        // Recordings are built on first expand: a prolific composer has
        // hundreds of works and thousands of recordings.
        let recordings = std::cell::RefCell::new(Some(w.recordings.clone()));
        let ctx = ctx.clone();
        row.connect_expanded_notify(move |row| {
            let Some(recordings) = recordings.take() else {
                return;
            };
            for r in recordings {
                let rec = adw::ActionRow::builder()
                    .title(glib_escape(&r.album))
                    .subtitle(glib_escape(&match r.year {
                        Some(y) => format!("{} · {y}", r.artist),
                        None => r.artist.clone(),
                    }))
                    .activatable(true)
                    .build();
                let cover = CoverImage::new(36);
                cover.set_art(r.art.as_ref());
                cover.set_valign(gtk::Align::Center);
                rec.add_prefix(&cover);
                rec.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
                let ctx = ctx.clone();
                let album = r.album_id;
                rec.connect_activated(move |_| ctx::open_album(&ctx, album));
                row.add_row(&rec);
            }
        });
        list.append(&row);
    }
    list
}

/// Row titles are Pango markup; tags are user text.
pub fn glib_escape(s: &str) -> String {
    adw::glib::markup_escape_text(s).to_string()
}
