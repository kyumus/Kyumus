//! The main window: a sidebar of sections and search, beside a content
//! navigation stack. Also shows scan progress and the first-run page.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use adw::{gio, glib};
use kyumus_library::{ArtistRole, Phase, ScanReport, Stats};

use crate::ctx::{self, Ctx};
use crate::db::{Command, Db, Event, Scanner};
use crate::i18n::{N_, tr};
use crate::pages::{self, search::SearchPage};
use crate::playback::Playback;
use crate::player_ui;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Section {
    Albums,
    Artists,
    Composers,
    Genres,
    Tags,
    Tracks,
    Playlists,
    Import,
    Phone,
}

const SECTIONS: [(Section, &str, &str); 9] = [
    (
        Section::Albums,
        N_("Albums"),
        "media-optical-cd-audio-symbolic",
    ),
    (Section::Artists, N_("Artists"), "system-users-symbolic"),
    (
        Section::Composers,
        N_("Composers"),
        "document-edit-symbolic",
    ),
    (Section::Genres, N_("Genres"), "view-grid-symbolic"),
    (Section::Tags, N_("Tags"), "user-bookmarks-symbolic"),
    (Section::Tracks, N_("Tracks"), "audio-x-generic-symbolic"),
    (
        Section::Playlists,
        N_("Playlists"),
        "view-list-bullet-symbolic",
    ),
    (Section::Import, N_("Import"), "folder-download-symbolic"),
    // Shown once a phone is paired.
    (Section::Phone, N_("Phone"), "phone-symbolic"),
];

impl Section {
    pub fn from_name(name: &str) -> Option<Self> {
        SECTIONS
            .iter()
            .find(|(_, n, _)| n.eq_ignore_ascii_case(name))
            .map(|(s, _, _)| *s)
    }
}

pub struct Window {
    pub ctx: Ctx,
    pub search_entry: gtk::SearchEntry,
    split: adw::NavigationSplitView,
    sidebar: gtk::ListBox,
    pages: RefCell<HashMap<Section, adw::NavigationPage>>,
    current: Cell<Section>,
    search: Rc<SearchPage>,
    counts: HashMap<Section, gtk::Label>,
    scan_revealer: gtk::Revealer,
    scan_label: gtk::Label,
    scan_bar: gtk::ProgressBar,
    welcome: adw::NavigationPage,
    has_roots: Cell<Option<bool>>,
}

pub fn build(
    app: &adw::Application,
    db: Db,
    scanner: Scanner,
    player: Playback,
    data_dir: std::path::PathBuf,
) -> Rc<Window> {
    let nav = adw::NavigationView::new();
    let toasts = adw::ToastOverlay::new();

    // Sidebar: search, sections, scan status.
    let search_entry = gtk::SearchEntry::builder()
        .placeholder_text(tr("Search Library"))
        .margin_start(12)
        .margin_end(12)
        .margin_bottom(6)
        .build();
    search_entry.update_property(&[gtk::accessible::Property::Label("Search Library")]);
    let sidebar = gtk::ListBox::builder()
        .css_classes(["navigation-sidebar"])
        .build();
    let mut counts = HashMap::new();
    for (section, label, icon) in SECTIONS {
        let row = gtk::Box::builder().spacing(12).build();
        row.append(&gtk::Image::from_icon_name(icon));
        row.append(
            &gtk::Label::builder()
                .label(tr(label))
                .xalign(0.0)
                .hexpand(true)
                .build(),
        );
        let count = gtk::Label::builder()
            .css_classes(["dim-label", "caption", "numeric"])
            .build();
        row.append(&count);
        counts.insert(section, count);
        let item = gtk::ListBoxRow::builder().child(&row).build();
        item.update_property(&[gtk::accessible::Property::Label(&tr(label))]);
        sidebar.append(&item);
    }

    let scan_label = gtk::Label::builder()
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["caption"])
        .build();
    let scan_bar = gtk::ProgressBar::new();
    let scan_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_start(12)
        .margin_end(12)
        .margin_top(6)
        .margin_bottom(12)
        .build();
    scan_box.append(&scan_label);
    scan_box.append(&scan_bar);
    let scan_revealer = gtk::Revealer::builder()
        .child(&scan_box)
        .transition_type(gtk::RevealerTransitionType::SlideUp)
        .build();

    let menu = gio::Menu::new();
    menu.append(Some(&tr("_Add Music Folder…")), Some("win.add-folder"));
    menu.append(Some(&tr("_Music Folders")), Some("win.folders"));
    menu.append(Some(&tr("_Rescan Library")), Some("win.rescan"));
    let prefs_section = gio::Menu::new();
    prefs_section.append(Some(&tr("_Preferences")), Some("win.preferences"));
    menu.append_section(None, &prefs_section);
    let about = gio::Menu::new();
    about.append(
        Some(&tr("_Keyboard Shortcuts")),
        Some("win.show-help-overlay"),
    );
    about.append(Some(&tr("_About Kyumus")), Some("win.about"));
    menu.append_section(None, &about);
    let menu_button = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .menu_model(&menu)
        .primary(true)
        .tooltip_text(tr("Main Menu"))
        .build();
    let sidebar_header = adw::HeaderBar::new();
    sidebar_header.set_title_widget(Some(&adw::WindowTitle::new("Kyumus", "")));
    sidebar_header.pack_end(&menu_button);

    let sidebar_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&sidebar)
        .vexpand(true)
        .build();
    let sidebar_view = adw::ToolbarView::new();
    sidebar_view.add_top_bar(&sidebar_header);
    sidebar_view.add_top_bar(&search_entry);
    sidebar_view.set_content(Some(&sidebar_scroll));
    sidebar_view.add_bottom_bar(&scan_revealer);

    let split = adw::NavigationSplitView::builder()
        .sidebar(
            &adw::NavigationPage::builder()
                .title(tr("Kyumus"))
                .child(&sidebar_view)
                .build(),
        )
        .content(
            &adw::NavigationPage::builder()
                .title(tr("Library"))
                .child(&nav)
                .build(),
        )
        .min_sidebar_width(220.0)
        .max_sidebar_width(280.0)
        .build();
    // The player bar runs along the bottom and opens the now-playing sheet.
    let sheet = adw::BottomSheet::builder()
        .content(&split)
        .full_width(true)
        .show_drag_handle(true)
        .reveal_bottom_bar(false)
        .can_open(false)
        .build();
    // The bar is drawn over the content: lift the content clear of it, or it
    // hides the foot of the sidebar (scan and rip progress) and of each page.
    sheet
        .bind_property("bottom-bar-height", &split, "margin-bottom")
        .sync_create()
        .build();
    // Covers fly over everything (see widgets::flight).
    let flight = crate::widgets::flight::FlightLayer::default();
    crate::widgets::flight::init(&flight);
    let layers = gtk::Overlay::builder().child(&sheet).build();
    layers.add_overlay(&flight);
    toasts.set_child(Some(&layers));

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title(tr("Kyumus"))
        .default_width(1360)
        .default_height(880)
        .width_request(360)
        // The smallest size GNOME asks apps to support (phones, tiling).
        .height_request(294)
        .content(&toasts)
        .build();
    {
        // Lets the stylesheet drop faded text in high contrast.
        let style = adw::StyleManager::default();
        let mark = {
            let w = window.clone();
            move |s: &adw::StyleManager| {
                if s.is_high_contrast() {
                    w.add_css_class("high-contrast");
                } else {
                    w.remove_css_class("high-contrast");
                }
            }
        };
        mark(&style);
        style.connect_high_contrast_notify(mark);
    }
    let narrow = adw::Breakpoint::new(
        adw::BreakpointCondition::parse("max-width: 640sp").expect("valid condition"),
    );
    narrow.add_setter(&split, "collapsed", Some(&true.to_value()));
    search_entry.set_key_capture_widget(Some(&window));

    let ctx = ctx::new(
        db,
        scanner,
        player,
        data_dir,
        window.clone(),
        nav.clone(),
        toasts,
    );
    sidebar_view.add_bottom_bar(&crate::cd_ui::background_bar(&ctx));
    sidebar_view.add_bottom_bar(&crate::phone_ui::sending_bar(&ctx));
    let player_ui = player_ui::build(&ctx, &sheet);
    {
        // Ctrl+L: lyrics in the now-playing sheet, or close it again.
        let a = gio::SimpleAction::new("lyrics", None);
        let (sheet, pane) = (sheet.clone(), player_ui.pane.clone());
        a.connect_activate(move |_, _| {
            if !sheet.can_open() {
                return;
            }
            let showing = sheet.is_open() && pane.active_name().as_deref() == Some("lyrics");
            if showing {
                sheet.set_open(false);
            } else {
                pane.set_active_name(Some("lyrics"));
                sheet.set_open(true);
            }
        });
        window.add_action(&a);
    }
    sheet.set_bottom_bar(Some(&player_ui.bar));
    sheet.set_sheet(Some(&player_ui.sheet));
    narrow.add_setter(
        &player_ui.columns,
        "orientation",
        Some(&gtk::Orientation::Vertical.to_value()),
    );
    for w in &player_ui.wide_only {
        narrow.add_setter(w, "visible", Some(&false.to_value()));
    }
    for w in &player_ui.narrow_only {
        narrow.add_setter(w, "visible", Some(&true.to_value()));
    }
    // Narrow windows, and medium ones too narrow for the full-size cover
    // beside the queue, get the compact now-playing sheet. Only one
    // breakpoint applies at a time; the narrow one is added last so it wins.
    let medium = adw::Breakpoint::new(
        adw::BreakpointCondition::parse("max-width: 760sp").expect("valid condition"),
    );
    for bp in [&medium, &narrow] {
        let compact = player_ui.set_compact.clone();
        bp.connect_apply(move |_| compact(true));
        let compact = player_ui.set_compact.clone();
        bp.connect_unapply(move |_| compact(false));
    }
    window.add_breakpoint(medium);
    window.add_breakpoint(narrow);
    let search = SearchPage::new(&ctx);
    let welcome = welcome_page(&ctx);

    let win = Rc::new(Window {
        ctx,
        search_entry,
        split,
        sidebar,
        pages: RefCell::default(),
        current: Cell::new(Section::Albums),
        search,
        counts,
        scan_revealer,
        scan_label,
        scan_bar,
        welcome,
        has_roots: Cell::new(None),
    });
    win.connect();
    win.add_actions();
    win.refresh_counts();
    crate::phone_ui::start(&win.ctx);
    {
        // The Phone row, only with a phone paired.
        let this = Rc::downgrade(&win);
        let show = move || {
            let Some(this) = this.upgrade() else {
                return false;
            };
            let ctx = this.ctx.clone();
            glib::spawn_future_local(async move {
                let paired = ctx
                    .db
                    .query(|l| l.phones())
                    .await
                    .is_ok_and(|p| !p.is_empty());
                if let Some(row) = this.sidebar.row_at_index(SECTIONS.len() as i32 - 1) {
                    row.set_visible(paired);
                }
                if !paired && this.current.get() == Section::Phone {
                    this.show_section(Section::Albums);
                }
            });
            true
        };
        show();
        win.ctx.phones.on_changed(show);
    }
    {
        let this = Rc::downgrade(&win);
        win.ctx.on_tags_changed(move || {
            let Some(this) = this.upgrade() else {
                return false;
            };
            this.refresh_counts();
            true
        });
    }
    win
}

impl Window {
    fn connect(self: &Rc<Self>) {
        let this = Rc::downgrade(self);
        self.sidebar.connect_row_activated(move |_, row| {
            let Some(this) = this.upgrade() else { return };
            if let Some((section, _, _)) = SECTIONS.get(row.index() as usize) {
                this.search_entry.set_text("");
                this.show_section(*section);
                this.split.set_show_content(true);
            }
        });

        let this = Rc::downgrade(self);
        self.search_entry.connect_search_changed(move |e| {
            let Some(this) = this.upgrade() else { return };
            let text = e.text().trim().to_owned();
            if text.is_empty() {
                this.show_section(this.current.get());
            } else {
                if this.ctx.nav.navigation_stack().n_items() != 1
                    || this.ctx.nav.visible_page().and_then(|p| p.tag()).as_deref()
                        != Some("search")
                {
                    this.ctx
                        .nav
                        .replace(std::slice::from_ref(&this.search.page));
                }
                // Results span every section: none is current. Clearing
                // the search selects the remembered one again.
                this.sidebar.select_row(None::<&gtk::ListBoxRow>);
                this.split.set_show_content(true);
                this.search.search(text);
            }
        });
        let this = Rc::downgrade(self);
        self.search_entry.connect_stop_search(move |e| {
            e.set_text("");
            if let Some(this) = this.upgrade() {
                this.show_section(this.current.get());
            }
        });
        let ctx = self.ctx.clone();
        self.search_entry.connect_activate(move |_| {
            // Enter opens the first album hit, if any.
            if let Some(w) = ctx.nav.visible_page() {
                w.child_focus(gtk::DirectionType::TabForward);
            }
        });
    }

    fn add_actions(self: &Rc<Self>) {
        let window = &self.ctx.window;

        let add = gio::SimpleAction::new("add-folder", None);
        let ctx = self.ctx.clone();
        add.connect_activate(move |_, _| choose_folder(&ctx));
        window.add_action(&add);

        let folders = gio::SimpleAction::new("folders", None);
        let ctx = self.ctx.clone();
        folders.connect_activate(move |_, _| folders_dialog(&ctx));
        window.add_action(&folders);

        let rescan = gio::SimpleAction::new("rescan", None);
        let ctx = self.ctx.clone();
        rescan.connect_activate(move |_, _| ctx.scanner.send(Command::ScanAll));
        window.add_action(&rescan);

        // Show a section, as if its sidebar row were clicked; for pages
        // that open something belonging to another section.
        let section = gio::SimpleAction::new("section", Some(glib::VariantTy::STRING));
        let this = Rc::downgrade(self);
        section.connect_activate(move |_, arg| {
            let Some(this) = this.upgrade() else { return };
            let name = arg.and_then(|a| a.str()).unwrap_or_default();
            match Section::from_name(name) {
                Some(s) => {
                    this.show_section(s);
                    this.show_content();
                }
                None => eprintln!("unknown section {name}"),
            }
        });
        window.add_action(&section);

        let search = gio::SimpleAction::new("search", None);
        let entry = self.search_entry.clone();
        search.connect_activate(move |_, _| {
            entry.grab_focus();
        });
        window.add_action(&search);

        let about = gio::SimpleAction::new("about", None);
        let c = self.ctx.clone();
        about.connect_activate(move |_, _| crate::about::show(&c));
        window.add_action(&about);

        let keys = gio::SimpleAction::new("show-help-overlay", None);
        let w = window.clone();
        keys.connect_activate(move |_, _| crate::shortcuts::show(&w));
        window.add_action(&keys);

        let prefs = gio::SimpleAction::new("preferences", None);
        let ctx = self.ctx.clone();
        prefs.connect_activate(move |_, _| crate::prefs::show(&ctx, None));
        window.add_action(&prefs);

        let player = &self.ctx.player;
        for (name, f) in [
            (
                "play-pause",
                (|p: &Playback| p.engine().toggle()) as fn(&Playback),
            ),
            ("next", |p| p.engine().next()),
            ("previous", |p| p.engine().previous()),
        ] {
            let a = gio::SimpleAction::new(name, None);
            let p = player.clone();
            a.connect_activate(move |_, _| f(&p));
            window.add_action(&a);
        }

        if let Some(app) = window.application() {
            app.set_accels_for_action("win.search", &["<Ctrl>f"]);
            app.set_accels_for_action("win.rescan", &["<Ctrl>r"]);
            app.set_accels_for_action("win.add-folder", &["<Ctrl>o"]);
            app.set_accels_for_action("window.close", &["<Ctrl>w"]);
            app.set_accels_for_action("win.preferences", &["<Ctrl>comma"]);
            app.set_accels_for_action("win.play-pause", &["<Ctrl>space", "AudioPlay"]);
            app.set_accels_for_action("win.next", &["<Ctrl>n", "AudioNext"]);
            app.set_accels_for_action("win.previous", &["<Ctrl>b", "AudioPrev"]);
            app.set_accels_for_action("win.lyrics", &["<Ctrl>l"]);
            app.set_accels_for_action("win.show-help-overlay", &["<Ctrl>question"]);
        }
    }

    pub fn present(&self) {
        self.ctx.window.present();
    }

    /// On a narrow window, show the content pane instead of the sidebar.
    pub fn show_content(&self) {
        self.split.set_show_content(true);
    }

    pub fn show_section(&self, section: Section) {
        self.current.set(section);
        if self.has_roots.get() == Some(false) {
            self.ctx.nav.replace(std::slice::from_ref(&self.welcome));
            return;
        }
        if let Some(row) = self.sidebar.row_at_index(
            SECTIONS
                .iter()
                .position(|(s, _, _)| *s == section)
                .unwrap_or(0) as i32,
        ) {
            self.sidebar.select_row(Some(&row));
        }
        let page = self
            .pages
            .borrow_mut()
            .entry(section)
            .or_insert_with(|| self.make_page(section))
            .clone();
        self.ctx.nav.replace(&[page]);
    }

    fn make_page(&self, section: Section) -> adw::NavigationPage {
        let ctx = &self.ctx;
        match section {
            Section::Albums => {
                pages::albums::page(ctx, kyumus_library::AlbumScope::All, "Albums", "albums")
            }
            Section::Artists => pages::people::artists_page(ctx, ArtistRole::AlbumArtist),
            Section::Composers => pages::people::artists_page(ctx, ArtistRole::Composer),
            Section::Genres => pages::people::genres_page(ctx),
            Section::Tags => crate::user_tags_ui::tags_page(ctx),
            Section::Tracks => pages::tracks::page(ctx),
            Section::Playlists => pages::playlists::page(ctx),
            Section::Import => pages::import::page(ctx),
            Section::Phone => crate::phone_ui::page(ctx),
        }
    }

    pub fn handle(self: &Rc<Self>, event: Event) {
        match event {
            Event::Roots(roots) => {
                let had = self.has_roots.replace(Some(!roots.is_empty()));
                if had != Some(!roots.is_empty()) {
                    self.show_section(self.current.get());
                }
            }
            Event::Progress(p) => {
                let what = match p.phase {
                    Phase::Walking => "Finding music",
                    Phase::Reading => "Reading tags",
                    Phase::Writing => "Updating library",
                    Phase::Artwork => "Caching covers",
                };
                if p.total > 0 {
                    self.scan_label
                        .set_label(&format!("{what} · {} of {}", p.done, p.total));
                    self.scan_bar.set_fraction(p.done as f64 / p.total as f64);
                } else {
                    self.scan_label.set_label(what);
                    self.scan_bar.pulse();
                }
                // Only show progress for scans long enough to notice.
                if p.total > 200 || p.phase == Phase::Artwork {
                    self.scan_revealer.set_reveal_child(true);
                }
            }
            Event::Finished(report) => {
                self.scan_revealer.set_reveal_child(false);
                if report.changed() || report.art_updated > 0 {
                    self.ctx.library_changed();
                    self.refresh_counts();
                    if let Some(text) = summary(&report) {
                        self.ctx.toast(&text);
                    }
                }
            }
            Event::Error(msg) => {
                self.scan_revealer.set_reveal_child(false);
                self.ctx.toast(&msg);
            }
        }
    }

    fn refresh_counts(self: &Rc<Self>) {
        let this = Rc::downgrade(self);
        let ctx = self.ctx.clone();
        glib::spawn_future_local(async move {
            let Ok(s) = ctx.db.query(|lib| lib.stats()).await else {
                return;
            };
            let Some(this) = this.upgrade() else { return };
            let n = |s: &Stats, sec: Section| -> Option<u64> {
                Some(match sec {
                    Section::Albums => s.albums,
                    Section::Artists => s.artists,
                    Section::Composers => s.composers,
                    Section::Genres => s.genres,
                    Section::Tags => s.user_tags,
                    Section::Tracks => s.tracks,
                    _ => return None,
                })
            };
            for (sec, label) in &this.counts {
                label.set_label(&n(&s, *sec).map(|v| v.to_string()).unwrap_or_default());
            }
            // Tags appears with the first tag (added from an album's menu),
            // not as an empty section; it stays while it's the one shown.
            let tags = SECTIONS
                .iter()
                .position(|(sec, _, _)| *sec == Section::Tags);
            if let Some(row) = tags.and_then(|i| this.sidebar.row_at_index(i as i32)) {
                row.set_visible(s.user_tags > 0 || this.current.get() == Section::Tags);
            }
        });
    }
}

fn summary(r: &ScanReport) -> Option<String> {
    let mut parts = Vec::new();
    if r.added > 0 {
        parts.push(crate::format::count(r.added as u32, "track") + " added");
    }
    if r.removed > 0 {
        parts.push(crate::format::count(r.removed as u32, "track") + " removed");
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

fn choose_folder(ctx: &Ctx) {
    let dialog = gtk::FileDialog::builder()
        .title(tr("Add Music Folder"))
        .modal(true)
        .build();
    if let Some(music) = glib::user_special_dir(glib::UserDirectory::Music) {
        dialog.set_initial_folder(Some(&gio::File::for_path(music)));
    }
    let ctx = ctx.clone();
    dialog.select_folder(
        Some(&ctx.window.clone()),
        gio::Cancellable::NONE,
        move |r| {
            if let Ok(path) = r.map(|f| f.path())
                && let Some(path) = path
            {
                ctx.scanner.send(Command::AddRoot(path));
            }
        },
    );
}

/// The library's folders, each removable, plus an add button.
fn folders_dialog(ctx: &Ctx) {
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        let roots = match ctx.db.query(|lib| lib.roots()).await {
            Ok(r) => r,
            Err(e) => return ctx.error("Could not list music folders", &e),
        };
        let group = adw::PreferencesGroup::builder()
            .title(tr("Music Folders"))
            .description(tr("Kyumus indexes these folders and watches them for changes. Removing a folder only removes it from the library; no files are touched."))
            .build();
        let dialog = adw::PreferencesDialog::builder()
            .title(tr("Music Folders"))
            .content_width(560)
            .build();
        for root in roots {
            let row = adw::ActionRow::builder()
                .title(pages::artist::glib_escape(&root.to_string_lossy()))
                .build();
            row.add_prefix(&gtk::Image::from_icon_name("folder-music-symbolic"));
            let remove = gtk::Button::builder()
                .icon_name("user-trash-symbolic")
                .tooltip_text(tr("Remove from Library"))
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            let ctx2 = ctx.clone();
            let group2 = group.clone();
            let row2 = row.clone();
            remove.connect_clicked(move |_| {
                ctx2.scanner.send(Command::RemoveRoot(root.clone()));
                group2.remove(&row2);
            });
            row.add_suffix(&remove);
            group.add(&row);
        }
        let add = gtk::Button::builder()
            .label(tr("Add Folder…"))
            .halign(gtk::Align::Start)
            .margin_top(12)
            .css_classes(["pill"])
            .build();
        let ctx2 = ctx.clone();
        let d2 = dialog.clone();
        add.connect_clicked(move |_| {
            d2.close();
            choose_folder(&ctx2);
        });
        let page = adw::PreferencesPage::new();
        page.add(&group);
        let extra = adw::PreferencesGroup::new();
        extra.add(&add);
        page.add(&extra);
        dialog.add(&page);
        dialog.present(Some(&ctx.window));
    });
}

fn welcome_page(ctx: &Ctx) -> adw::NavigationPage {
    let add = gtk::Button::builder()
        .label(tr("Add Music Folder…"))
        .halign(gtk::Align::Center)
        .css_classes(["pill", "suggested-action"])
        .build();
    let ctx2 = ctx.clone();
    add.connect_clicked(move |_| choose_folder(&ctx2));
    let music_default: Option<PathBuf> =
        glib::user_special_dir(glib::UserDirectory::Music).filter(|p| p.is_dir());
    let buttons = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .build();
    buttons.append(&add);
    if let Some(music) = music_default {
        let use_music = gtk::Button::builder()
            .label(crate::i18n::trf("Use {0}", &[("0", &music.display())]))
            .halign(gtk::Align::Center)
            .css_classes(["pill"])
            .build();
        let ctx = ctx.clone();
        use_music.connect_clicked(move |_| ctx.scanner.send(Command::AddRoot(music.clone())));
        buttons.append(&use_music);
    }
    let status = adw::StatusPage::builder()
        .icon_name("folder-music-symbolic")
        .title(tr("Welcome to Kyumus"))
        .description(tr("Add the folders where your music lives. Kyumus indexes them, keeps watching for changes, and never modifies your files."))
        .child(&buttons)
        .build();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&status));
    adw::NavigationPage::builder()
        .title(tr("Welcome"))
        .tag("welcome")
        .child(&view)
        .build()
}
