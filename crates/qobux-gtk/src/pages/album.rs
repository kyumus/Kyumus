//! The album page: blurred-cover backdrop, hero cover, details and badges,
//! a switch between copies (variants) and the track list.

use std::path::Path;
use std::rc::Rc;

use adw::prelude::*;
use adw::{gio, glib};
use qobux_library::{AlbumDetail, VariantDetail};

use crate::accent;
use crate::covers::covers;
use crate::ctx::{self, Ctx};
use crate::format;
use crate::widgets::backdrop::Backdrop;
use crate::widgets::cover::CoverImage;

const HERO: i32 = 260;

pub fn page(ctx: &Ctx, d: AlbumDetail) -> adw::NavigationPage {
    let a = &d.summary;

    // Hero: cover beside the details.
    let cover = CoverImage::new(HERO);
    cover.add_css_class("hero-cover");
    cover.set_valign(gtk::Align::End);
    cover.set_art(a.art.as_ref());

    let info = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .valign(gtk::Align::End)
        .hexpand(true)
        .build();
    let kind = gtk::Label::builder()
        .label(kind_label(&d).to_uppercase())
        .xalign(0.0)
        .css_classes(["caption-heading", "dim-label"])
        .build();
    let title = gtk::Label::builder()
        .label(&a.title)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(true)
        .css_classes(["title-1", "album-title"])
        .build();
    info.append(&kind);
    info.append(&title);
    info.append(&artist_links(ctx, &d));

    let mut meta: Vec<String> = Vec::new();
    if let Some(y) = a.year {
        meta.push(y.to_string());
    }
    if !d.genres.is_empty() {
        meta.push(
            d.genres
                .iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join(", "),
        );
    }
    if let Some(best) = d.variants.first() {
        meta.push(format::count(best.tracks.len() as u32, "track"));
        meta.push(format::total_time(
            best.tracks.iter().map(|t| t.duration_ms).sum(),
        ));
    }
    info.append(
        &gtk::Label::builder()
            .label(meta.join(" · "))
            .xalign(0.0)
            .wrap(true)
            .css_classes(["dim-label"])
            .build(),
    );
    info.append(&badges(&d));

    let hero = gtk::Box::builder()
        .spacing(28)
        .css_classes(["album-hero"])
        .build();
    hero.append(&cover);
    hero.append(&info);

    // Tracks, one list per copy; a toggle group picks the copy.
    let tracks = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .vhomogeneous(false)
        .build();
    let footer = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let folder = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::Middle)
        .css_classes(["dim-label", "caption"])
        .build();
    let open_folder = gtk::Button::builder()
        .icon_name("folder-open-symbolic")
        .tooltip_text("Open Folder")
        .css_classes(["flat", "circular"])
        .build();
    footer.append(&folder);
    footer.append(&open_folder);
    let dirs: Rc<Vec<std::path::PathBuf>> =
        Rc::new(d.variants.iter().map(|v| v.dir.clone()).collect());

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .css_classes(["album-content"])
        .build();
    content.append(&hero);

    let show_variant = {
        let tracks = tracks.clone();
        let folder = folder.clone();
        let dirs = dirs.clone();
        move |i: usize| {
            tracks.set_visible_child_name(&i.to_string());
            if let Some(dir) = dirs.get(i) {
                folder.set_label(&dir.to_string_lossy());
                folder.set_tooltip_text(Some(&dir.to_string_lossy()));
            }
        }
    };

    for (i, v) in d.variants.iter().enumerate() {
        tracks.add_named(&track_list(&d, v), Some(&i.to_string()));
    }
    if d.variants.len() > 1 {
        let group = adw::ToggleGroup::builder()
            .halign(gtk::Align::Start)
            .css_classes(["round"])
            .build();
        for (i, v) in d.variants.iter().enumerate() {
            let toggle = adw::Toggle::builder()
                .name(i.to_string())
                .label(v.quality.to_string())
                .tooltip(v.dir.to_string_lossy().as_ref())
                .build();
            group.add(toggle);
        }
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        row.append(
            &gtk::Label::builder()
                .label("Copies")
                .css_classes(["heading"])
                .build(),
        );
        row.append(&group);
        content.append(&row);
        let show = show_variant.clone();
        group.connect_active_notify(move |g| show(g.active() as usize));
        group.set_active(0);
    }
    show_variant(0);
    content.append(&tracks);
    content.append(&footer);

    {
        let folder = folder.clone();
        let ctx = ctx.clone();
        open_folder.connect_clicked(move |b| {
            let path = folder.label();
            let file = gio::File::for_path(Path::new(path.as_str()));
            let launcher = gtk::FileLauncher::new(Some(&file));
            let window = b.root().and_downcast::<gtk::Window>();
            let ctx = ctx.clone();
            launcher.launch(window.as_ref(), gio::Cancellable::NONE, move |r| {
                if let Err(e) = r {
                    ctx.toast(&format!("Could not open the folder: {e}"));
                }
            });
        });
    }

    let clamp = adw::Clamp::builder()
        .maximum_size(1000)
        .tightening_threshold(700)
        .child(&content)
        .build();

    // The backdrop sits under the content and scrolls with it.
    let backdrop = Backdrop::default();
    let overlay = gtk::Overlay::builder().child(&backdrop).build();
    overlay.add_overlay(&clamp);
    overlay.set_measure_overlay(&clamp, true);
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&overlay)
        .vexpand(true)
        .build();

    let header = adw::HeaderBar::builder().show_title(false).build();
    let view = adw::ToolbarView::builder()
        .top_bar_style(adw::ToolbarStyle::Flat)
        .extend_content_to_top_edge(true)
        .content(&scroller)
        .build();
    view.add_top_bar(&header);

    // Show the title in the header once the hero scrolls away.
    {
        let header = header.clone();
        scroller.vadjustment().connect_value_changed(move |adj| {
            header.set_show_title(adj.value() > (HERO as f64) + 40.0);
        });
    }

    let page = adw::NavigationPage::builder()
        .title(&a.title)
        .tag(format!("album-{}", a.id))
        .child(&view)
        .css_classes(["album-page"])
        .build();
    if let Some(class) = a
        .art
        .as_ref()
        .and_then(|art| accent::class_for(&art.palette))
    {
        page.add_css_class(&class);
    }

    if let Some(art) = a.art.clone() {
        let style = adw::StyleManager::default();
        backdrop.set_strength(if style.is_dark() { 0.6 } else { 0.42 });
        let weak = backdrop.downgrade();
        glib::spawn_future_local(async move {
            let texture = covers().load(art.hash, 256).await;
            if let Some(b) = weak.upgrade() {
                b.set_texture(texture);
            }
        });
    }
    page
}

fn kind_label(d: &AlbumDetail) -> &'static str {
    let rt = d.release_type.as_deref().unwrap_or("").to_lowercase();
    if d.summary.is_compilation || rt.contains("compilation") {
        "Compilation"
    } else if rt.contains("live") {
        "Live Album"
    } else if rt.contains("ep") {
        "EP"
    } else if rt.contains("single") {
        "Single"
    } else if rt.contains("soundtrack") {
        "Soundtrack"
    } else {
        "Album"
    }
}

/// The album artists as links to their pages.
fn artist_links(ctx: &Ctx, d: &AlbumDetail) -> gtk::Widget {
    if d.artists.is_empty() {
        return gtk::Label::builder()
            .label(&d.summary.artist)
            .xalign(0.0)
            .css_classes(["title-4", "album-artist"])
            .build()
            .upcast();
    }
    let row = adw::WrapBox::builder().child_spacing(4).build();
    for (i, (id, name)) in d.artists.iter().enumerate() {
        if i > 0 {
            row.append(
                &gtk::Label::builder()
                    .label("·")
                    .css_classes(["title-4", "dim-label"])
                    .build(),
            );
        }
        let button = gtk::Button::builder()
            .label(name)
            .css_classes(["flat", "title-4", "album-artist", "artist-link"])
            .tooltip_text(format!("Go to {name}"))
            .build();
        let ctx = ctx.clone();
        let id = *id;
        button.connect_clicked(move |_| ctx::open_artist(&ctx, id));
        row.append(&button);
    }
    row.upcast()
}

fn badges(d: &AlbumDetail) -> gtk::Box {
    let row = gtk::Box::builder()
        .spacing(6)
        .margin_top(6)
        .css_classes(["badges"])
        .build();
    let best = &d.summary.best;
    if best.is_hi_res() {
        row.append(
            &gtk::Label::builder()
                .label("Hi-Res")
                .css_classes(["quality-badge", "hires"])
                .build(),
        );
    }
    row.append(
        &gtk::Label::builder()
            .label(best.to_string())
            .css_classes(["quality-badge"])
            .tooltip_text(if best.lossless { "Lossless" } else { "Lossy" })
            .build(),
    );
    if d.variants.len() > 1 {
        row.append(
            &gtk::Label::builder()
                .label(format::count(d.variants.len() as u32, "copy").replace("copys", "copies"))
                .css_classes(["quality-badge", "outline"])
                .build(),
        );
    }
    row
}

fn track_list(d: &AlbumDetail, v: &VariantDetail) -> gtk::Box {
    let column = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .build();
    let discs: Vec<Option<u32>> = {
        let mut ds: Vec<Option<u32>> = v.tracks.iter().map(|t| t.disc).collect();
        ds.dedup();
        ds
    };
    let multi_disc = discs.iter().flatten().count() > 1;
    let mut list: Option<gtk::ListBox> = None;
    let mut current_disc = None;
    for (i, t) in v.tracks.iter().enumerate() {
        if list.is_none() || (multi_disc && t.disc != current_disc) {
            current_disc = t.disc;
            if multi_disc {
                column.append(
                    &gtk::Label::builder()
                        .label(t.disc.map_or("Other".to_owned(), |n| format!("Disc {n}")))
                        .xalign(0.0)
                        .margin_top(if i == 0 { 0 } else { 12 })
                        .css_classes(["heading", "disc-heading"])
                        .build(),
                );
            }
            let l = gtk::ListBox::builder()
                .selection_mode(gtk::SelectionMode::None)
                .css_classes(["boxed-list", "track-list"])
                .build();
            column.append(&l);
            list = Some(l);
        }
        let row = gtk::Box::builder()
            .spacing(14)
            .css_classes(["track-row"])
            .build();
        row.append(
            &gtk::Label::builder()
                .label(t.track.map_or(String::new(), |n| n.to_string()))
                .width_chars(2)
                .xalign(1.0)
                .css_classes(["dim-label", "numeric", "track-number"])
                .build(),
        );
        let names = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .build();
        names.append(
            &gtk::Label::builder()
                .label(&t.title)
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .tooltip_text(&t.title)
                .build(),
        );
        let mut credit = Vec::new();
        if t.artist != d.summary.artist && !t.artist.is_empty() {
            credit.push(t.artist.clone());
        }
        if let Some(c) = t.composer.as_ref().filter(|_| is_classical(d)) {
            credit.push(c.clone());
        }
        if !credit.is_empty() {
            names.append(
                &gtk::Label::builder()
                    .label(credit.join(" · "))
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["dim-label", "caption"])
                    .build(),
            );
        }
        row.append(&names);
        let q = &t.quality;
        let quality = gtk::Label::builder()
            .label(format::short_quality(q))
            .css_classes(["dim-label", "caption", "numeric", "track-quality"])
            .tooltip_text(q.to_string())
            .build();
        if q.is_hi_res() {
            quality.add_css_class("hires-text");
        }
        row.append(&quality);
        row.append(
            &gtk::Label::builder()
                .label(format::track_time(t.duration_ms))
                .width_chars(5)
                .xalign(1.0)
                .css_classes(["dim-label", "numeric"])
                .build(),
        );
        if let Some(l) = &list {
            let r = gtk::ListBoxRow::builder()
                .child(&row)
                .activatable(false)
                .build();
            l.append(&r);
        }
    }
    column
}

fn is_classical(d: &AlbumDetail) -> bool {
    d.genres
        .iter()
        .any(|g| g.to_lowercase().contains("classical") || g.to_lowercase().contains("classique"))
}
