//! Qobux GTK application. Phase 0: a scrolling grid of album covers from a
//! local folder, to settle the Tokio ↔ GLib and GObject patterns.
//!
//! Usage: `qobux [MUSIC_FOLDER]` (defaults to `~/Music`).

mod album_object;

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use adw::prelude::*;
use adw::{gio, glib};
use gtk::gdk;
use qobux_art::Rgba;
use qobux_library::AlbumFolder;
use tokio::sync::Semaphore;

use crate::album_object::AlbumObject;

/// Placeholder ID until the project picks its own reverse-DNS name.
const APP_ID: &str = "io.github.qobux.Qobux";
/// Decoded cover size in pixels. 2× the tile size so HiDPI stays sharp.
const COVER_PX: u32 = 400;
const TILE_PX: i32 = 200;
/// Parallel cover decodes.
const DECODERS: usize = 8;

const CSS: &str = "
.album-cover {
    border-radius: 12px;
    background-color: alpha(currentColor, 0.08);
}
.album-tile { padding: 6px; }
";

enum Msg {
    Albums(Vec<AlbumFolder>, Duration),
    Cover(u32, Rgba),
    Done(Duration),
}

/// One Tokio runtime for background work. GTK owns the main thread; results
/// come back through an `async_channel` read by `glib::spawn_future_local`.
fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .thread_name("qobux-worker")
            .build()
            .expect("tokio runtime")
    })
}

fn main() -> glib::ExitCode {
    let root = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Music")))
        .unwrap_or_else(|| PathBuf::from("."));

    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_startup(|_| load_css());
    app.connect_activate(move |app| build_window(app, root.clone()));
    // Arguments are handled above, so GApplication doesn't need to see them.
    app.run_with_args::<&str>(&[])
}

fn load_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(CSS);
    gtk::style_context_add_provider_for_display(
        &gdk::Display::default().expect("display"),
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

fn build_window(app: &adw::Application, root: PathBuf) {
    let store = gio::ListStore::new::<AlbumObject>();
    let title = adw::WindowTitle::new("Albums", &root.to_string_lossy());

    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&title));

    let grid = gtk::GridView::builder()
        .model(&gtk::NoSelection::new(Some(store.clone())))
        .factory(&tile_factory())
        .min_columns(2)
        .max_columns(16)
        .build();
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&grid)
        .vexpand(true)
        .build();

    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&scroller));

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Qobux")
        .default_width(1280)
        .default_height(860)
        .content(&view)
        .build();
    window.present();

    let rx = spawn_scan(root);
    glib::spawn_future_local(async move {
        while let Ok(msg) = rx.recv().await {
            match msg {
                Msg::Albums(albums, took) => {
                    let items: Vec<AlbumObject> = albums
                        .iter()
                        .map(|a| {
                            let (artist, title) = a.guess_artist_title();
                            AlbumObject::new(&artist, &title)
                        })
                        .collect();
                    store.extend_from_slice(&items);
                    title.set_subtitle(&format!("{} albums", items.len()));
                    eprintln!("scan: {} album folders in {took:.2?}", items.len());
                }
                Msg::Cover(index, rgba) => {
                    if let Some(album) = store.item(index).and_downcast::<AlbumObject>() {
                        album.set_cover(Some(texture(rgba)));
                    }
                }
                Msg::Done(took) => eprintln!("covers: all decoded in {took:.2?}"),
            }
        }
    });
}

fn texture(rgba: Rgba) -> gdk::Texture {
    let stride = rgba.width as usize * 4;
    gdk::MemoryTexture::new(
        rgba.width as i32,
        rgba.height as i32,
        gdk::MemoryFormat::R8g8b8a8,
        &glib::Bytes::from_owned(rgba.pixels),
        stride,
    )
    .upcast()
}

/// Walk the folder, then decode covers in parallel. Runs entirely on the
/// Tokio runtime and reports back over the returned channel.
fn spawn_scan(root: PathBuf) -> async_channel::Receiver<Msg> {
    let (tx, rx) = async_channel::unbounded();
    runtime().spawn(async move {
        let start = Instant::now();
        let albums = tokio::task::spawn_blocking(move || qobux_library::album_folders(&root))
            .await
            .unwrap_or_default();
        if tx
            .send(Msg::Albums(albums.clone(), start.elapsed()))
            .await
            .is_err()
        {
            return;
        }

        let permits = Arc::new(Semaphore::new(DECODERS));
        let mut jobs = Vec::with_capacity(albums.len());
        for (i, album) in albums.into_iter().enumerate() {
            let Ok(permit) = permits.clone().acquire_owned().await else {
                break;
            };
            let tx = tx.clone();
            jobs.push(tokio::task::spawn_blocking(move || {
                let _permit = permit;
                match qobux_art::load_album_square(&album.path, &album.first_track, COVER_PX) {
                    Ok(rgba) => {
                        let _ = tx.send_blocking(Msg::Cover(i as u32, rgba));
                    }
                    Err(e) => eprintln!("cover: {}: {e:#}", album.name),
                }
            }));
        }
        for job in jobs {
            let _ = job.await;
        }
        let _ = tx.send(Msg::Done(start.elapsed())).await;
    });
    rx
}

fn tile_factory() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");

        let picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Cover)
            .can_shrink(true)
            .width_request(TILE_PX)
            .height_request(TILE_PX)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["album-cover"])
            .build();
        let title = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["heading"])
            .build();
        let artist = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["dim-label", "caption"])
            .build();

        let tile = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .css_classes(["album-tile"])
            .build();
        tile.append(&picture);
        tile.append(&title);
        tile.append(&artist);
        item.set_child(Some(&tile));

        // Expressions follow the item as the view recycles tiles, so there is
        // no manual bind/unbind bookkeeping.
        let album = item.property_expression("item");
        album
            .chain_property::<AlbumObject>("cover")
            .bind(&picture, "paintable", gtk::Widget::NONE);
        album
            .chain_property::<AlbumObject>("title")
            .bind(&title, "label", gtk::Widget::NONE);
        album
            .chain_property::<AlbumObject>("artist")
            .bind(&artist, "label", gtk::Widget::NONE);
    });
    factory
}
