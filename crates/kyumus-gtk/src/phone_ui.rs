//! Syncing with phones: the sync server, pairing (Preferences → Phones),
//! "Send to <phone>" in album, track and playlist menus, and the Phone
//! page (with each phone's copies setting: smaller copies are made here,
//! with GStreamer, and cached).
//!
//! The server runs only while a phone is paired or a pairing code is on
//! show, so nothing listens on the network for people who don't sync.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use adw::prelude::*;
use adw::{gio, glib};
use kyumus_library::{Copies, SyncEntry, SyncItem, SyncPhone};
use kyumus_sync::copies::{Converter, Target};
use kyumus_sync::server::{Event, Server};
use kyumus_sync::session::Progress;
use kyumus_sync::{DeviceId, Identity};

use crate::ctx::{Ctx, Inner};
use crate::i18n::{tr, trf};

/// How long a pairing code works.
const PAIRING_SECS: i64 = 300;

/// Told the name of a phone that paired.
type OnPaired = Box<dyn Fn(&str)>;

/// What is known of a phone right now.
#[derive(Debug, Clone, Default)]
pub struct Status {
    /// Connected on the network, waiting for more.
    pub connected: bool,
    /// Plugged in by cable, and Kyumus there has the cable.
    pub cable: bool,
    pub syncing: bool,
    pub progress: Option<Progress>,
    pub error: Option<String>,
}

impl Status {
    /// Whether what's sent goes to it at once.
    pub fn is_connected(&self) -> bool {
        self.connected || self.cable
    }
}

#[derive(Default)]
pub struct Phones {
    server: RefCell<Option<Server>>,
    status: RefCell<HashMap<String, Status>>,
    listeners: RefCell<Vec<Box<dyn Fn() -> bool>>>,
    /// The pairing dialog, told when a phone pairs.
    on_paired: RefCell<Option<OnPaired>>,
    /// Smaller copies still to make.
    copying: Cell<usize>,
    /// Phones' names, for what's shown while sending.
    names: RefCell<HashMap<String, String>>,
    /// Phones told "Sending to…": told again when it's done.
    sending: RefCell<HashMap<String, Progress>>,
    /// When progress was last shown: it comes with every block sent.
    shown: Cell<Option<Instant>>,
    /// Albums waiting for room on each phone, as last told.
    waiting: RefCell<HashMap<String, u32>>,
}

/// How often progress is shown while files are on their way.
const PROGRESS_EVERY: Duration = Duration::from_millis(250);

impl Phones {
    /// Call `f` when phones pair or go, sync, or what's sent changes,
    /// until it returns false.
    pub fn on_changed(&self, f: impl Fn() -> bool + 'static) {
        self.listeners.borrow_mut().push(Box::new(f));
    }

    fn changed(&self) {
        let current = self.listeners.take();
        let kept: Vec<_> = current.into_iter().filter(|f| f()).collect();
        let mut listeners = self.listeners.borrow_mut();
        let added = std::mem::replace(&mut *listeners, kept);
        listeners.extend(added);
    }

    pub fn status(&self, phone: &str) -> Status {
        self.status.borrow().get(phone).cloned().unwrap_or_default()
    }

    /// A phone's name, as last read; its ID until then.
    fn name(&self, phone: &str) -> String {
        self.names
            .borrow()
            .get(phone)
            .cloned()
            .unwrap_or_else(|| phone.to_owned())
    }
}

/// Reads the phones' names again.
fn refresh_names(ctx: &Ctx) {
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        if let Ok(phones) = ctx.db.query(|l| l.phones()).await {
            *ctx.phones.names.borrow_mut() = phones.into_iter().map(|p| (p.id, p.name)).collect();
            ctx.phones.changed();
        }
    });
}

/// At start: serve if any phone is paired.
/// Screenshots show paired phones without the sync server: nothing
/// listens, announces itself on the network, or watches for cables.
pub static NO_SERVER: AtomicBool = AtomicBool::new(false);

pub fn start(ctx: &Ctx) {
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        if let Ok(phones) = ctx.db.query(|l| l.phones()).await
            && !phones.is_empty()
        {
            *ctx.phones.names.borrow_mut() = phones.into_iter().map(|p| (p.id, p.name)).collect();
            if !NO_SERVER.load(Ordering::Relaxed) {
                ensure_server(&ctx);
            }
        }
    });
}

fn ensure_server(ctx: &Ctx) -> bool {
    if ctx.phones.server.borrow().is_some() {
        return true;
    }
    let identity = match Identity::load_or_create(&ctx.data_dir.join("sync")) {
        Ok(i) => i,
        Err(e) => {
            ctx.error("Could not start syncing", &e.into());
            return false;
        }
    };
    let (tx, rx) = async_channel::unbounded();
    let name = glib::host_name().to_string();
    match Server::start(ctx.db.shared(), identity, &name, true, move |e| {
        let _ = tx.send_blocking(e);
    }) {
        Ok(server) => {
            server.make_copies(
                Arc::new(GstConverter),
                glib::user_cache_dir().join("kyumus/copies"),
            );
            server.watch_cables();
            *ctx.phones.server.borrow_mut() = Some(server);
        }
        Err(e) => {
            ctx.error("Could not start syncing", &e.into());
            return false;
        }
    }
    let weak = Rc::downgrade(ctx);
    glib::spawn_future_local(async move {
        while let Ok(e) = rx.recv().await {
            let Some(ctx) = weak.upgrade() else { break };
            handle(&ctx, e);
        }
    });
    true
}

/// Smaller copies, made with GStreamer.
struct GstConverter;

impl Converter for GstConverter {
    fn convert(&self, src: &Path, target: Target, dst: &Path) -> Result<(), String> {
        use kyumus_player::convert::{Copy, convert};
        let copy = match target {
            Target::Flac16 { rate } => Copy::Flac16 { rate },
            Target::Opus { kbps } => Copy::Opus { kbps },
        };
        convert(src, copy, dst).map_err(|e| e.to_string())
    }
}

fn stop_server_if_unused(ctx: &Ctx) {
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        if let Ok(phones) = ctx.db.query(|l| l.phones()).await
            && phones.is_empty()
            && ctx.phones.on_paired.borrow().is_none()
        {
            ctx.phones.server.borrow_mut().take();
            ctx.phones.status.borrow_mut().clear();
        }
    });
}

fn handle(ctx: &Ctx, e: Event) {
    let phones = &ctx.phones;
    let mut finished = false;
    // Progress comes with every block: shown now and then, and when a file
    // is done.
    let mut show = true;
    let mut notices = Vec::new();
    {
        let mut status = phones.status.borrow_mut();
        fn st<'a>(status: &'a mut HashMap<String, Status>, p: &DeviceId) -> &'a mut Status {
            status.entry(p.as_str().to_owned()).or_default()
        }
        match &e {
            Event::Paired { phone, name } => {
                phones
                    .names
                    .borrow_mut()
                    .insert(phone.as_str().to_owned(), name.clone());
                ctx.toasts
                    .add_toast(adw::Toast::new(&trf("Paired with {0}", &[("0", name)])));
                // Out of its cell first: it closes the pairing dialog, whose
                // close handler clears the cell.
                let f = phones.on_paired.borrow_mut().take();
                if let Some(f) = f {
                    f(name);
                }
            }
            Event::Syncing { phone } => {
                let s = st(&mut status, phone);
                s.connected = true;
                s.syncing = true;
                s.error = None;
            }
            Event::Progress { phone, progress } => {
                let s = st(&mut status, phone);
                let file_done = s
                    .progress
                    .as_ref()
                    .is_none_or(|p| p.files_done != progress.files_done);
                s.progress = Some(progress.clone());
                let id = phone.as_str();
                if progress.files_total > 0 && !phones.sending.borrow().contains_key(id) {
                    phones
                        .sending
                        .borrow_mut()
                        .insert(id.to_owned(), progress.clone());
                    notices.push((id.to_owned(), Notice::Started(progress.clone())));
                }
                let due = phones
                    .shown
                    .get()
                    .is_none_or(|t| t.elapsed() >= PROGRESS_EVERY);
                show = file_done || due;
            }
            Event::Synced { phone, summary } => {
                let s = st(&mut status, phone);
                s.syncing = false;
                s.progress = None;
                finished = summary.events > 0 || summary.sent > 0 || summary.deleted > 0;
                let id = phone.as_str();
                let was_sending = phones.sending.borrow_mut().remove(id).is_some();
                // Albums waiting: told when that changes, not every sync.
                let told = phones
                    .waiting
                    .borrow_mut()
                    .insert(id.to_owned(), summary.waiting.albums);
                let new_waiting =
                    summary.waiting.albums > 0 && told.is_none_or(|n| n != summary.waiting.albums);
                if was_sending || summary.deleted > 0 || new_waiting {
                    notices.push((
                        id.to_owned(),
                        Notice::Finished {
                            sent: summary.sent,
                            bytes: summary.bytes,
                            failed: summary.failed.len(),
                            deleted: summary.deleted,
                            waiting: summary.waiting,
                        },
                    ));
                }
            }
            Event::Waiting { phone, waiting } => st(&mut status, phone).connected = *waiting,
            Event::Cable { phone, connected } => {
                let s = st(&mut status, phone);
                s.cable = *connected;
                if *connected {
                    s.error = None;
                }
            }
            Event::Failed { phone, error } => {
                crate::diag::error(&format!("sync: {error}"));
                if let Some(p) = phone {
                    let s = st(&mut status, p);
                    s.syncing = false;
                    s.connected = false;
                    s.progress = None;
                    s.error = Some(error.clone());
                    let id = p.as_str();
                    if phones.sending.borrow_mut().remove(id).is_some() {
                        notices.push((id.to_owned(), Notice::Stopped(error.clone())));
                    }
                }
            }
            Event::Copying { left } => phones.copying.set(*left),
        }
    }
    if finished {
        // Plays, favourites and playlists may have come back.
        ctx.library_changed();
        ctx.playlists_changed();
    }
    for (phone, what) in notices {
        notice(ctx, &phone, what);
    }
    if matches!(e, Event::Syncing { .. }) {
        refresh_names(ctx);
    }
    if show {
        phones.shown.set(Some(Instant::now()));
        phones.changed();
    }
}

/// What a notice says.
enum Notice {
    Started(Progress),
    Finished {
        sent: usize,
        bytes: u64,
        failed: usize,
        deleted: usize,
        waiting: kyumus_sync::wire::Waiting,
    },
    Stopped(String),
}

/// Says that files are on their way to a phone, have arrived, or stopped:
/// as a toast while Kyumus's window is in front, otherwise as a desktop
/// notification (one per phone, each replacing the last).
fn notice(ctx: &Ctx, phone: &str, what: Notice) {
    use crate::i18n::ntr;
    let name = ctx.phones.name(phone);
    let (title, body) = match &what {
        Notice::Started(p) => (
            trf("Sending to {0}", &[("0", &name)]),
            format!(
                "{} · {}",
                ntr("{n} file", "{n} files", p.files_total as u32),
                glib::format_size(p.bytes_total)
            ),
        ),
        Notice::Finished {
            sent,
            bytes,
            failed,
            deleted,
            waiting,
        } => {
            let mut parts = Vec::new();
            if *sent > 0 {
                parts.push(format!(
                    "{} · {}",
                    ntr("{n} file sent", "{n} files sent", *sent as u32),
                    glib::format_size(*bytes)
                ));
            }
            if *deleted > 0 {
                parts.push(ntr(
                    "{n} file removed",
                    "{n} files removed",
                    *deleted as u32,
                ));
            }
            if waiting.albums > 0 {
                parts.push(format!(
                    "{} ({})",
                    ntr(
                        "no room for {n} album",
                        "no room for {n} albums",
                        waiting.albums
                    ),
                    glib::format_size(waiting.bytes)
                ));
            }
            if *failed > 0 {
                parts.push(ntr(
                    "{n} to send again",
                    "{n} to send again",
                    *failed as u32,
                ));
            }
            let title = if waiting.albums > 0 {
                trf("Not enough room on {0}", &[("0", &name)])
            } else {
                trf("{0} is up to date", &[("0", &name)])
            };
            (title, parts.join(" · "))
        }
        Notice::Stopped(e) => (
            trf("Sending to {0} stopped", &[("0", &name)]),
            trf("{0}. The rest goes next time.", &[("0", e)]),
        ),
    };
    let id = format!("sync-{phone}");
    let app = ctx.window.application();
    if ctx.window.is_active() {
        if let Some(app) = &app {
            app.withdraw_notification(&id);
        }
        let text = if body.is_empty() {
            title
        } else {
            format!("{title} · {body}")
        };
        let toast = adw::Toast::new(&glib::markup_escape_text(&text));
        if matches!(what, Notice::Started(_)) {
            toast.set_timeout(3);
        }
        ctx.toasts.add_toast(toast);
    } else if let Some(app) = app {
        let n = gio::Notification::new(&title);
        if !body.is_empty() {
            n.set_body(Some(&body));
        }
        n.set_default_action("app.show-phone");
        app.send_notification(Some(&id), &n);
    }
}

// ---------------------------------------------------------------- sidebar

/// At the foot of the sidebar: what's on its way to a phone, or smaller
/// copies being made, with Show to open the Phone page.
pub fn sending_bar(ctx: &Ctx) -> gtk::Revealer {
    let label = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["caption"])
        .build();
    let spinner = adw::Spinner::builder().visible(false).build();
    let show = gtk::Button::builder()
        .label(tr("Show"))
        .valign(gtk::Align::Center)
        .action_name("win.section")
        .action_target(&"phone".to_variant())
        .css_classes(["flat", "caption"])
        .build();
    // Apart from the name, which may be cut short.
    let count = gtk::Label::builder()
        .css_classes(["caption", "dim-label", "numeric"])
        .build();
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.append(&spinner);
    top.append(&label);
    top.append(&count);
    top.append(&show);
    let bar = gtk::ProgressBar::new();
    bar.update_property(&[gtk::accessible::Property::Label(&tr("Sync progress"))]);
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_start(12)
        .margin_end(12)
        .margin_top(6)
        .margin_bottom(12)
        .build();
    content.append(&top);
    content.append(&bar);
    let revealer = gtk::Revealer::builder()
        .child(&content)
        .transition_type(gtk::RevealerTransitionType::SlideUp)
        .build();
    if let Some(app) = ctx.window.application() {
        // For notifications, which can only ask the app.
        let a = gio::SimpleAction::new("show-phone", None);
        let window = ctx.window.downgrade();
        a.connect_activate(move |_, _| {
            if let Some(w) = window.upgrade() {
                w.present();
                gio::prelude::ActionGroupExt::activate_action(
                    &w,
                    "section",
                    Some(&"phone".to_variant()),
                );
            }
        });
        app.add_action(&a);
    }
    let update = {
        let (ctx, revealer) = (Rc::downgrade(ctx), revealer.downgrade());
        move || {
            let (Some(ctx), Some(revealer)) = (ctx.upgrade(), revealer.upgrade()) else {
                return false;
            };
            let phones = &ctx.phones;
            let sending = phones
                .status
                .borrow()
                .iter()
                .filter(|(_, s)| s.syncing)
                .find_map(|(id, s)| {
                    let p = s.progress.as_ref().filter(|p| p.files_total > 0)?;
                    Some((id.clone(), p.clone(), s.cable))
                });
            let copying = phones.copying.get();
            if let Some((id, p, cable)) = &sending {
                let name = phones.name(id);
                label.set_label(&if *cable {
                    trf("Sending to {0} by cable", &[("0", &name)])
                } else {
                    trf("Sending to {0}", &[("0", &name)])
                });
                label.set_tooltip_text(Some(label.label().as_str()));
                let args: [(&str, &dyn std::fmt::Display); 2] = [
                    ("0", &(p.files_done + 1).min(p.files_total)),
                    ("1", &p.files_total),
                ];
                count.set_label(&trf("{0} of {1}", &args));
                let sizes = format!(
                    "{} / {}",
                    glib::format_size(p.bytes_done),
                    glib::format_size(p.bytes_total)
                );
                bar.set_tooltip_text(Some(&sizes));
                bar.set_fraction(if p.bytes_total > 0 {
                    p.bytes_done as f64 / p.bytes_total as f64
                } else {
                    p.files_done as f64 / p.files_total as f64
                });
            } else if copying > 0 {
                label.set_label(&trf("Making smaller copies · {0} left", &[("0", &copying)]));
            }
            bar.set_visible(sending.is_some());
            count.set_visible(sending.is_some());
            spinner.set_visible(sending.is_none() && copying > 0);
            revealer.set_reveal_child(sending.is_some() || copying > 0);
            true
        }
    };
    update();
    ctx.phones.on_changed(update);
    revealer
}

/// Tells a phone waiting on its connection that what it should have
/// changed.
fn tell(ctx: &Ctx, phone: &str) {
    if let Some(s) = ctx.phones.server.borrow().as_ref()
        && let Ok(d) = phone.parse::<DeviceId>()
    {
        s.changed(Some(&d));
    }
}

/// Sets how copies are made for `phone` (`item: None`), or for one of
/// its entries (`copies: None` there follows the phone).
fn set_copies(ctx: &Ctx, phone: &str, item: Option<SyncItem>, copies: Option<Copies>) {
    let (ctx, phone) = (ctx.clone(), phone.to_owned());
    glib::spawn_future_local(async move {
        let id = phone.clone();
        let r = ctx
            .db
            .query(move |l| match item {
                None => l.set_phone_copies(&id, copies.unwrap_or_default()),
                Some(item) => l.set_entry_copies(&id, &item, copies),
            })
            .await;
        if let Err(e) = r {
            ctx.error("Could not change the copies setting", &e);
            return;
        }
        tell(&ctx, &phone);
        ctx.phones.changed();
    });
}

/// Sends `item` to `phone`, or stops sending it.
pub fn keep(ctx: &Ctx, phone: &SyncPhone, item: SyncItem, on: bool) {
    let (ctx, id, name) = (ctx.clone(), phone.id.clone(), phone.name.clone());
    glib::spawn_future_local(async move {
        let i = id.clone();
        let r = ctx
            .db
            .query(move |l| {
                if on {
                    l.send_to_phone(&i, &item)
                } else {
                    l.unsend(&i, &item)
                }
            })
            .await;
        if let Err(e) = r {
            ctx.error("Could not change what's on the phone", &e);
            return;
        }
        let connected = ctx.phones.status(&id).is_connected();
        tell(&ctx, &id);
        if !connected {
            ctx.toasts.add_toast(adw::Toast::new(&if on {
                trf("It goes to {0} when it next connects", &[("0", &name)])
            } else {
                trf("It goes from {0} when it next connects", &[("0", &name)])
            }));
        }
        ctx.phones.changed();
    });
}

// ---------------------------------------------------------------- menus

/// A menu section with a "Send to <phone>" check item per paired phone,
/// for `item`; its actions go in `group` (as `keep-phone-<n>`). It follows
/// phones pairing and going, and what is sent.
pub fn menu_section(
    ctx: &Ctx,
    group: &gio::SimpleActionGroup,
    prefix: &str,
    item: SyncItem,
) -> gio::Menu {
    let section = gio::Menu::new();
    let state = Rc::new(Refresher {
        ctx: Rc::downgrade(ctx),
        group: group.downgrade(),
        section: section.clone(),
        prefix: prefix.to_owned(),
        item,
        made: RefCell::new(0),
    });
    state.refresh();
    let weak = Rc::downgrade(&state);
    ctx.phones.on_changed(move || match weak.upgrade() {
        Some(s) if s.group.upgrade().is_some() => {
            s.refresh();
            true
        }
        _ => false,
    });
    keep_alive(group, state);
    section
}

/// Keeps `state` alive as long as `group`, in a disabled action.
fn keep_alive(group: &gio::SimpleActionGroup, state: Rc<Refresher>) {
    let holder = gio::SimpleAction::new("keep-phone-holder", None);
    holder.set_enabled(false);
    holder.connect_activate(move |_, _| {
        let _ = &state;
    });
    group.add_action(&holder);
}

struct Refresher {
    ctx: Weak<Inner>,
    group: glib::WeakRef<gio::SimpleActionGroup>,
    section: gio::Menu,
    prefix: String,
    item: SyncItem,
    made: RefCell<usize>,
}

impl Refresher {
    fn refresh(self: &Rc<Self>) {
        let (Some(ctx), Some(_)) = (self.ctx.upgrade(), self.group.upgrade()) else {
            return;
        };
        let this = self.clone();
        let item = self.item.clone();
        glib::spawn_future_local(async move {
            let Ok(found) = ctx
                .db
                .query(move |l| {
                    let mut v = Vec::new();
                    for p in l.phones()? {
                        let sent = l.is_sent(&p.id, &item)?;
                        v.push((p, sent));
                    }
                    Ok(v)
                })
                .await
            else {
                return;
            };
            let Some(group) = this.group.upgrade() else {
                return;
            };
            for i in 0..*this.made.borrow() {
                group.remove_action(&format!("keep-phone-{i}"));
            }
            this.section.remove_all();
            for (i, (phone, sent)) in found.iter().enumerate() {
                let name = format!("keep-phone-{i}");
                let a = gio::SimpleAction::new_stateful(&name, None, &sent.to_variant());
                let (c, p, it) = (ctx.clone(), phone.clone(), this.item.clone());
                a.connect_change_state(move |a, v| {
                    let Some(on) = v.and_then(|v| v.get::<bool>()) else {
                        return;
                    };
                    a.set_state(&on.to_variant());
                    keep(&c, &p, it.clone(), on);
                });
                group.add_action(&a);
                this.section.append(
                    Some(&trf("Send to {0}", &[("0", &phone.name)])),
                    Some(&format!("{}.{name}", this.prefix)),
                );
            }
            *this.made.borrow_mut() = found.len();
        });
    }
}

// ---------------------------------------------------------------- pairing

fn qr(uri: &str) -> gtk::Widget {
    let Ok(code) = qrcode::QrCode::new(uri.as_bytes()) else {
        return gtk::Label::new(Some(uri)).upcast();
    };
    let width = code.width();
    let dark: Vec<bool> = code
        .to_colors()
        .into_iter()
        .map(|c| c == qrcode::Color::Dark)
        .collect();
    let area = gtk::DrawingArea::builder()
        .content_width(232)
        .content_height(232)
        .halign(gtk::Align::Center)
        .css_classes(["pairing-code"])
        .overflow(gtk::Overflow::Hidden)
        .build();
    area.set_draw_func(move |_, cr, w, h| {
        // Always dark on white, with a quiet zone: what scanners want.
        let quiet = 3.0;
        let side = f64::from(w.min(h));
        let m = side / (width as f64 + 2.0 * quiet);
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.paint().ok();
        cr.set_source_rgb(0.0, 0.0, 0.0);
        for (i, d) in dark.iter().enumerate() {
            if *d {
                let (x, y) = ((i % width) as f64, (i / width) as f64);
                cr.rectangle((x + quiet) * m, (y + quiet) * m, m + 0.3, m + 0.3);
            }
        }
        cr.fill().ok();
    });
    area.update_property(&[gtk::accessible::Property::Label(&tr("Pairing code"))]);
    area.upcast()
}

/// Shows a pairing code until a phone pairs, it expires, or it's closed.
pub fn pair_dialog(ctx: &Ctx, parent: &impl IsA<gtk::Widget>) {
    if !ensure_server(ctx) {
        return;
    }
    let dialog = adw::Dialog::builder()
        .title(tr("Pair a Phone"))
        .content_width(420)
        .build();
    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .vhomogeneous(false)
        .build();

    let code_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(12)
        .margin_bottom(24)
        .margin_start(24)
        .margin_end(24)
        .build();
    let code_slot = adw::Bin::new();
    code_box.append(&code_slot);
    code_box.append(
        &gtk::Label::builder()
            .label(tr(
                "In Kyumus on your phone, open Settings, choose Pair with a Computer, and scan this code.",
            ))
            .wrap(true)
            .justify(gtk::Justification::Center)
            .build(),
    );
    code_box.append(
        &gtk::Label::builder()
            .label(tr(
                "The code works once, for five minutes. The phone needs to be on the same network as this computer.",
            ))
            .wrap(true)
            .justify(gtk::Justification::Center)
            .css_classes(["dim-label", "caption"])
            .build(),
    );
    stack.add_named(&code_box, Some("code"));

    let again = gtk::Button::builder()
        .label(tr("Show a New Code"))
        .halign(gtk::Align::Center)
        .css_classes(["pill", "suggested-action"])
        .build();
    let expired = adw::StatusPage::builder()
        .icon_name("phone-symbolic")
        .title(tr("This Code Has Expired"))
        .description(tr("Show a new one to pair a phone."))
        .child(&again)
        .css_classes(["compact"])
        .build();
    stack.add_named(&expired, Some("expired"));

    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&stack));
    dialog.set_child(Some(&view));

    let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
    let show_code = {
        let (ctx, stack, timer) = (ctx.clone(), stack.clone(), timer.clone());
        move || {
            let Some(code) = ctx
                .phones
                .server
                .borrow()
                .as_ref()
                .map(|s| s.offer_pairing(PAIRING_SECS))
            else {
                return;
            };
            code_slot.set_child(Some(&qr(&code.to_uri())));
            stack.set_visible_child_name("code");
            let st = stack.clone();
            let ctx2 = ctx.clone();
            if let Some(old) = timer.replace(Some(glib::timeout_add_seconds_local_once(
                PAIRING_SECS as u32,
                move || {
                    if let Some(s) = ctx2.phones.server.borrow().as_ref() {
                        s.cancel_pairing();
                    }
                    st.set_visible_child_name("expired");
                },
            ))) {
                old.remove();
            }
        }
    };
    show_code();
    again.connect_clicked(move |_| show_code());
    {
        let d = dialog.downgrade();
        *ctx.phones.on_paired.borrow_mut() = Some(Box::new(move |_| {
            if let Some(d) = d.upgrade() {
                d.close();
            }
        }));
    }
    {
        let ctx = ctx.clone();
        dialog.connect_closed(move |_| {
            if let Some(t) = timer.take() {
                t.remove();
            }
            ctx.phones.on_paired.borrow_mut().take();
            if let Some(s) = ctx.phones.server.borrow().as_ref() {
                s.cancel_pairing();
            }
            stop_server_if_unused(&ctx);
        });
    }
    dialog.present(Some(parent));
}

// ---------------------------------------------------------------- status text

fn ago(at: i64) -> String {
    let now = glib::DateTime::now_local().map_or(0, |d| d.to_unix());
    let mins = (now - at).max(0) / 60;
    match mins {
        0 => tr("just now"),
        1..60 => crate::i18n::ntr("a minute ago", "{n} minutes ago", mins as u32)
            .replace("{n}", &mins.to_string()),
        60..1440 => {
            let h = mins / 60;
            crate::i18n::ntr("an hour ago", "{n} hours ago", h as u32)
                .replace("{n}", &h.to_string())
        }
        _ => glib::DateTime::from_unix_local(at)
            .and_then(|d| d.format("%x"))
            .map_or_else(|_| String::new(), |s| s.to_string()),
    }
}

/// "Syncing · 3 of 12", "Connected", "Last synced 5 minutes ago"…
pub fn status_text(phone: &SyncPhone, st: &Status) -> String {
    if st.syncing {
        return match &st.progress {
            Some(p) if p.files_total > 0 => {
                let args: [(&str, &dyn std::fmt::Display); 4] = [
                    ("0", &(p.files_done + 1).min(p.files_total)),
                    ("1", &p.files_total),
                    ("2", &glib::format_size(p.bytes_done)),
                    ("3", &glib::format_size(p.bytes_total)),
                ];
                if st.cable {
                    trf("Syncing by cable · {0} of {1} · {2} of {3}", &args)
                } else {
                    trf("Syncing · {0} of {1} · {2} of {3}", &args)
                }
            }
            _ if st.cable => tr("Syncing by cable…"),
            _ => tr("Syncing…"),
        };
    }
    if let Some(e) = &st.error {
        return trf("The last sync failed: {0}", &[("0", e)]);
    }
    if st.cable {
        return tr("Connected by cable · up to date");
    }
    if st.connected {
        return tr("Connected · up to date");
    }
    match phone.last_sync_at {
        Some(at) => trf("Not connected · last synced {0}", &[("0", &ago(at))]),
        None => tr("Not synced yet: open Kyumus on the phone"),
    }
}

// ---------------------------------------------------------------- preferences

/// Preferences → Phones: paired phones, and pairing another.
pub fn prefs_page(ctx: &Ctx) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .name("phones")
        .title(tr("Phones"))
        .icon_name("phone-symbolic")
        .build();
    let group = adw::PreferencesGroup::builder()
        .title(tr("Phones"))
        .description(tr(
            "Send albums, tracks and playlists to Kyumus on your Android phone over your home network, or by USB cable. Plays, favourites and playlists made on the phone come back here.",
        ))
        .build();
    let list = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    group.add(&list);
    let pair = adw::ButtonRow::builder()
        .title(tr("Pair a Phone…"))
        .start_icon_name("list-add-symbolic")
        .build();
    {
        let (ctx, page) = (ctx.clone(), page.clone());
        pair.connect_activated(move |_| pair_dialog(&ctx, &page));
    }
    page.add(&group);

    let fill = {
        let (ctx, list, pair) = (ctx.clone(), list.clone(), pair.clone());
        let page = page.downgrade();
        move || {
            let (ctx, list, pair, page) = (ctx.clone(), list.clone(), pair.clone(), page.clone());
            glib::spawn_future_local(async move {
                let Ok(phones) = ctx.db.query(|l| l.phones()).await else {
                    return;
                };
                list.remove_all();
                for p in phones {
                    let row = adw::ActionRow::builder()
                        .title(glib::markup_escape_text(&p.name))
                        .subtitle(status_text(&p, &ctx.phones.status(&p.id)))
                        .build();
                    row.add_prefix(&gtk::Image::from_icon_name("phone-symbolic"));
                    let forget = gtk::Button::builder()
                        .icon_name("user-trash-symbolic")
                        .tooltip_text(tr("Forget Phone"))
                        .valign(gtk::Align::Center)
                        .css_classes(["flat"])
                        .build();
                    {
                        let (ctx, page) = (ctx.clone(), page.clone());
                        forget.connect_clicked(move |_| {
                            if let Some(page) = page.upgrade() {
                                forget_phone(&ctx, &p, &page);
                            }
                        });
                    }
                    row.add_suffix(&forget);
                    list.append(&row);
                }
                list.append(&pair);
            });
        }
    };
    fill();
    let weak = page.downgrade();
    ctx.phones.on_changed(move || {
        if weak.upgrade().is_none() {
            return false;
        }
        fill();
        true
    });
    page
}

fn forget_phone(ctx: &Ctx, p: &SyncPhone, parent: &impl IsA<gtk::Widget>) {
    let dialog = adw::AlertDialog::builder()
        .heading(trf("Forget {0}?", &[("0", &p.name)]))
        .body(tr(
            "Kyumus here stops syncing with it, and forgets what was sent. Music already on the phone stays there. To sync again, pair it again.",
        ))
        .build();
    dialog.add_responses(&[("cancel", &tr("Cancel")), ("forget", &tr("Forget"))]);
    dialog.set_response_appearance("forget", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    let (ctx, id) = (ctx.clone(), p.id.clone());
    dialog.connect_response(Some("forget"), move |_, _| {
        let (ctx, id) = (ctx.clone(), id.clone());
        glib::spawn_future_local(async move {
            if let Err(e) = ctx.db.query(move |l| l.remove_phone(&id)).await {
                ctx.error("Could not forget the phone", &e);
                return;
            }
            ctx.phones.changed();
            stop_server_if_unused(&ctx);
        });
    });
    dialog.present(Some(parent));
}

// ---------------------------------------------------------------- copies

fn copies_name(c: Copies) -> String {
    match c {
        Copies::Original => tr("As They Are"),
        Copies::CdQuality => tr("CD Quality"),
        Copies::Smaller => tr("Smaller"),
    }
}

fn copies_explained(c: Copies) -> String {
    match c {
        Copies::Original => tr("Files go to the phone as they are."),
        Copies::CdQuality => {
            tr("Hi-res files go as 16-bit FLAC at 44.1 or 48 kHz. The rest go as they are.")
        }
        Copies::Smaller => tr(
            "Lossless files go as Opus at 160 kbit/s, about a fifth the size of CD-quality FLAC. Lossy files go as they are.",
        ),
    }
}

/// The phone's copies setting.
fn copies_row(ctx: &Ctx, phone: &SyncPhone) -> adw::ComboRow {
    let names: Vec<String> = Copies::ALL.iter().map(|c| copies_name(*c)).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let row = adw::ComboRow::builder()
        .title(tr("Copies"))
        .subtitle(copies_explained(phone.copies))
        .model(&gtk::StringList::new(&names))
        .selected(
            Copies::ALL
                .iter()
                .position(|c| *c == phone.copies)
                .unwrap_or(0) as u32,
        )
        .build();
    let (ctx, id) = (ctx.clone(), phone.id.clone());
    row.connect_selected_notify(move |r| {
        if let Some(c) = Copies::ALL.get(r.selected() as usize) {
            r.set_subtitle(&copies_explained(*c));
            set_copies(&ctx, &id, None, Some(*c));
        }
    });
    row
}

/// A menu for an entry's own copies setting, or the phone's.
fn entry_copies(ctx: &Ctx, phone: &SyncPhone, e: &SyncEntry) -> gtk::MenuButton {
    const FOLLOW: &str = "phone";
    let state = e.copies.map_or(FOLLOW, Copies::as_str);
    let group = gio::SimpleActionGroup::new();
    let action = gio::SimpleAction::new_stateful(
        "copies",
        Some(glib::VariantTy::STRING),
        &state.to_variant(),
    );
    let (c, id, item) = (ctx.clone(), phone.id.clone(), e.item.clone());
    action.connect_change_state(move |a, v| {
        let Some(v) = v.and_then(|v| v.get::<String>()) else {
            return;
        };
        a.set_state(&v.to_variant());
        let copies = (v != FOLLOW).then(|| Copies::parse(&v));
        set_copies(&c, &id, Some(item.clone()), copies);
    });
    group.add_action(&action);
    let menu = gio::Menu::new();
    let section = gio::Menu::new();
    let add = |label: &str, value: &str| {
        let i = gio::MenuItem::new(Some(label), None);
        i.set_action_and_target_value(Some("entry.copies"), Some(&value.to_variant()));
        section.append_item(&i);
    };
    add(&trf("As Set for {0}", &[("0", &phone.name)]), FOLLOW);
    for c in Copies::ALL {
        add(&copies_name(c), c.as_str());
    }
    menu.append_section(Some(&tr("Copies")), &section);
    let b = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .menu_model(&menu)
        .valign(gtk::Align::Center)
        .tooltip_text(trf("Copies of {0}", &[("0", &e.title)]))
        .css_classes(["flat"])
        .build();
    b.insert_action_group("entry", Some(&group));
    b
}

// ---------------------------------------------------------------- the Phone page

/// The Phone page: per phone, how it's doing and what's sent to it.
pub fn page(ctx: &Ctx) -> adw::NavigationPage {
    let prefs = adw::PreferencesPage::new();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&prefs));
    let page = adw::NavigationPage::builder()
        .title(tr("Phone"))
        .tag("phone")
        .child(&view)
        .build();

    let groups: Rc<RefCell<Vec<adw::PreferencesGroup>>> = Rc::default();
    let fill = {
        let (ctx, prefs) = (ctx.clone(), prefs.downgrade());
        move || {
            let (ctx, prefs, groups) = (ctx.clone(), prefs.clone(), groups.clone());
            glib::spawn_future_local(async move {
                let Ok(found) = ctx
                    .db
                    .query(|l| {
                        let mut v = Vec::new();
                        for p in l.phones()? {
                            let entries = l.sync_entries(&p.id)?;
                            // A copy's size where it's made; else the file's.
                            let mut size = 0;
                            for f in l.sync_files(&p.id)? {
                                let copy = match Target::for_file(&f) {
                                    Some(t) => {
                                        l.sync_copy(&f.sync_id, &t.kind(), f.size, f.mtime)?
                                    }
                                    None => None,
                                };
                                size += copy.map_or(f.size, |c| c.size);
                            }
                            v.push((p, entries, size));
                        }
                        Ok(v)
                    })
                    .await
                else {
                    return;
                };
                let Some(prefs) = prefs.upgrade() else { return };
                for g in groups.borrow_mut().drain(..) {
                    prefs.remove(&g);
                }
                for (phone, entries, size) in found {
                    let g = phone_group(&ctx, &phone, &entries, size);
                    prefs.add(&g);
                    groups.borrow_mut().push(g);
                }
            });
        }
    };
    fill();
    let weak = page.downgrade();
    ctx.phones.on_changed(move || {
        if weak.upgrade().is_none() {
            return false;
        }
        fill();
        true
    });
    page
}

fn phone_group(
    ctx: &Ctx,
    phone: &SyncPhone,
    entries: &[SyncEntry],
    size: u64,
) -> adw::PreferencesGroup {
    let st = ctx.phones.status(&phone.id);
    let mut description = status_text(phone, &st);
    if let Some(free) = phone.free_bytes {
        description.push('\n');
        description.push_str(&trf(
            "{0} free on the phone",
            &[("0", &glib::format_size(free))],
        ));
    }
    if phone.waiting_albums > 0 {
        description.push('\n');
        description.push_str(
            &crate::i18n::ntr(
                "No room for {n} album ({0}): it goes once there is. Remove something here, or on the phone from the album's menu.",
                "No room for {n} albums ({0}): they go once there is. Remove something here, or on the phone from the album's menu.",
                phone.waiting_albums,
            )
            .replace("{0}", &glib::format_size(phone.waiting_bytes)),
        );
    }
    let copying = ctx.phones.copying.get();
    if copying > 0 {
        description.push('\n');
        description.push_str(&trf("Making smaller copies · {0} left", &[("0", &copying)]));
    }
    let g = adw::PreferencesGroup::builder()
        .title(glib::markup_escape_text(&phone.name))
        .description(glib::markup_escape_text(&description))
        .build();
    if let Some(p) = st.progress.as_ref().filter(|_| st.syncing)
        && p.bytes_total > 0
    {
        let bar = gtk::ProgressBar::builder()
            .fraction(p.bytes_done as f64 / p.bytes_total as f64)
            .margin_bottom(12)
            .build();
        bar.update_property(&[gtk::accessible::Property::Label(&tr("Sync progress"))]);
        g.add(&bar);
    }
    g.add(&copies_row(ctx, phone));
    if entries.is_empty() {
        g.add(
            &adw::ActionRow::builder()
                .title(tr("Nothing sent yet"))
                .subtitle(trf(
                    "Choose Send to {0} in the menu of an album, a track or a playlist.",
                    &[("0", &phone.name)],
                ))
                .css_classes(["dim-label"])
                .build(),
        );
        return g;
    }
    g.set_header_suffix(Some(
        &gtk::Label::builder()
            .label(glib::format_size(size))
            .css_classes(["dim-label", "numeric"])
            .valign(gtk::Align::End)
            .build(),
    ));
    for e in entries {
        let (icon, kind) = match &e.item {
            SyncItem::Album(_) => ("media-optical-cd-audio-symbolic", tr("Album")),
            SyncItem::Track(_) => ("audio-x-generic-symbolic", tr("Track")),
            SyncItem::Playlist(_) => ("view-list-bullet-symbolic", tr("Playlist")),
        };
        let open = !matches!(e.item, SyncItem::Track(_));
        let subtitle = match e.copies {
            Some(c) => format!("{kind} · {}", copies_name(c)),
            None => kind,
        };
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&e.title))
            .subtitle(subtitle)
            .activatable(open)
            .build();
        row.add_prefix(&gtk::Image::from_icon_name(icon));
        if open {
            let (ctx, item) = (ctx.clone(), e.item.clone());
            row.connect_activated(move |_| match item {
                SyncItem::Album(id) => crate::ctx::open_album(&ctx, id),
                SyncItem::Playlist(id) => crate::pages::playlists::open_playlist(&ctx, id),
                SyncItem::Track(_) => {}
            });
        }
        let remove = gtk::Button::builder()
            .icon_name("list-remove-symbolic")
            .tooltip_text(trf("Remove from {0}", &[("0", &phone.name)]))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        {
            let (ctx, phone, item) = (ctx.clone(), phone.clone(), e.item.clone());
            remove.connect_clicked(move |_| keep(&ctx, &phone, item.clone(), false));
        }
        row.add_suffix(&entry_copies(ctx, phone, e));
        row.add_suffix(&remove);
        g.add(&row);
    }
    g
}
