//! "Check on Discogs" on the album page, the Discogs token in Preferences,
//! and the token itself, kept in the desktop keyring.
//!
//! Discogs' API terms: data may be shown only while under six hours old,
//! credited "Data provided by Discogs" with a link to the release, and not
//! kept longer than needed. So reports live only in memory, for this run,
//! and are dropped once six hours old; nothing is written to disk.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use adw::{glib, gtk};
use kyumus_import::discogs::{self, Candidate, Level, Outcome, ReleaseIds, Report};

use crate::ctx::Ctx;
use crate::db::runtime;
use crate::i18n::{tr, trf};

/// Required wherever the app uses Discogs data publicly (API terms).
pub const NOTICE: &str = "This application uses Discogs’ API but is not affiliated with, \
     sponsored or endorsed by Discogs. ‘Discogs’ is a trademark of Zink Media, LLC.";

const TOKEN_URL: &str = "https://www.discogs.com/settings/developers";

// ---- the token ----

const ATTRIBUTES: [(&str, &str); 2] = [("application", "kyumus"), ("service", "discogs")];

thread_local! {
    /// Read from the keyring once per run.
    static TOKEN: RefCell<Option<Option<String>>> = const { RefCell::new(None) };
}

/// The saved token, if any.
pub async fn token() -> anyhow::Result<Option<String>> {
    if let Some(t) = TOKEN.with_borrow(Clone::clone) {
        return Ok(t);
    }
    let t = runtime()
        .spawn(async {
            let keyring = oo7::Keyring::new().await?;
            let items = keyring.search_items(&ATTRIBUTES).await?;
            let Some(item) = items.first() else {
                return Ok::<_, oo7::Error>(None);
            };
            let secret = item.secret().await?;
            Ok(Some(
                String::from_utf8_lossy(secret.as_bytes()).into_owned(),
            ))
        })
        .await??;
    TOKEN.set(Some(t.clone()));
    Ok(t)
}

async fn save_token(token: String) -> anyhow::Result<()> {
    let t = token.clone();
    runtime()
        .spawn(async move {
            let keyring = oo7::Keyring::new().await?;
            keyring
                .create_item(
                    "Kyumus: Discogs token",
                    &ATTRIBUTES,
                    oo7::Secret::text(&t),
                    true,
                )
                .await
        })
        .await??;
    TOKEN.set(Some(Some(token)));
    Ok(())
}

async fn remove_token() -> anyhow::Result<()> {
    runtime()
        .spawn(async {
            let keyring = oo7::Keyring::new().await?;
            keyring.delete(&ATTRIBUTES).await
        })
        .await??;
    TOKEN.set(Some(None));
    Ok(())
}

// ---- Preferences ----

/// The Discogs group for Preferences → Playback.
pub fn prefs_group(ctx: &Ctx) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(tr("Discogs"))
        .description(tr(
            "Album pages can check how sought-after a CD is on Discogs. That needs your own \
             Discogs personal access token. Discogs is sent the release's ID, barcode or \
             catalogue number, nothing else.",
        ))
        .build();
    let entry = adw::PasswordEntryRow::builder()
        .title(tr("Personal Access Token"))
        .show_apply_button(true)
        .build();
    let saved = adw::ActionRow::builder()
        .title(tr("Token saved in your keyring"))
        .visible(false)
        .build();
    let remove = gtk::Button::builder()
        .label(tr("Remove"))
        .valign(gtk::Align::Center)
        .css_classes(["destructive-action"])
        .build();
    saved.add_suffix(&remove);
    let get = adw::ActionRow::builder()
        .title(tr("Get a Token"))
        .subtitle(tr("Discogs → Settings → Developers → Generate new token"))
        .activatable(true)
        .build();
    get.add_suffix(&gtk::Image::from_icon_name("adw-external-link-symbolic"));
    get.connect_activated(|row| {
        gtk::UriLauncher::new(TOKEN_URL).launch(
            row.root().and_downcast_ref::<gtk::Window>(),
            gtk::gio::Cancellable::NONE,
            |_| {},
        );
    });
    group.add(&saved);
    group.add(&entry);
    group.add(&get);
    group.add(
        &gtk::Label::builder()
            .label(tr(NOTICE))
            .wrap(true)
            .xalign(0.0)
            .margin_top(6)
            .css_classes(["dim-label", "caption"])
            .build(),
    );

    let show_saved = {
        let saved = saved.clone();
        let entry = entry.clone();
        move |has: bool| {
            saved.set_visible(has);
            entry.set_title(&if has {
                tr("Replace Token")
            } else {
                tr("Personal Access Token")
            });
        }
    };
    {
        let show_saved = show_saved.clone();
        glib::spawn_future_local(async move {
            show_saved(matches!(token().await, Ok(Some(_))));
        });
    }
    {
        let ctx = ctx.clone();
        let show_saved = show_saved.clone();
        entry.connect_apply(move |e| {
            let t = e.text().trim().to_owned();
            if t.is_empty() {
                return;
            }
            e.set_text("");
            let ctx = ctx.clone();
            let show_saved = show_saved.clone();
            glib::spawn_future_local(async move {
                match save_token(t).await {
                    Ok(()) => {
                        show_saved(true);
                        ctx.toast("Discogs token saved");
                    }
                    Err(e) => ctx.error("Could not save the token", &e),
                }
            });
        });
    }
    {
        let ctx = ctx.clone();
        remove.connect_clicked(move |_| {
            let ctx = ctx.clone();
            let show_saved = show_saved.clone();
            glib::spawn_future_local(async move {
                match remove_token().await {
                    Ok(()) => show_saved(false),
                    Err(e) => ctx.error("Could not remove the token", &e),
                }
            });
        });
    }
    group
}

// ---- the album page ----

thread_local! {
    /// Reports fetched this run, by the first track of the copy checked.
    /// Memory only, and dropped once six hours old.
    static REPORTS: RefCell<HashMap<PathBuf, Report>> = RefCell::default();
}

fn cached(key: &PathBuf) -> Option<Report> {
    REPORTS.with_borrow_mut(|m| {
        m.retain(|_, r| r.is_fresh());
        m.get(key).cloned()
    })
}

/// Files that were imported: what Discogs said about the copy being imported
/// goes with it, so its album page shows it without asking again.
pub fn carry_over(files: &[(PathBuf, PathBuf)]) {
    REPORTS.with_borrow_mut(|m| {
        for (from, to) in files {
            if let Some(r) = m.get(from).cloned() {
                m.insert(to.clone(), r);
            }
        }
    });
}

/// What a card's button does.
type Action = Box<dyn Fn(&Card)>;

/// The "Collector Interest" card: a button, then what Discogs says.
#[derive(Clone)]
pub struct Card {
    list: gtk::ListBox,
    ctx: Ctx,
    /// The first track of the copy shown; its tags identify the release.
    track: Rc<RefCell<Option<PathBuf>>>,
    /// "Artist Title", to search the website by when nothing else works.
    name: Rc<str>,
}

impl Card {
    pub fn new(ctx: &Ctx, name: &str) -> Self {
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list", "discogs-card"])
            .build();
        Self {
            list,
            ctx: ctx.clone(),
            track: Rc::default(),
            name: name.into(),
        }
    }

    pub fn widget(&self) -> &gtk::ListBox {
        &self.list
    }

    /// Show the copy whose first track is `track`.
    pub fn set_release(&self, track: Option<PathBuf>) {
        self.track.replace(track.clone());
        match track.as_ref().and_then(cached) {
            Some(r) => self.show_report(&r),
            None => self.show_idle(),
        }
    }

    fn clear(&self) {
        self.list.remove_all();
    }

    fn header(&self, subtitle: &str, button: Option<(&str, Action)>) {
        let row = adw::ActionRow::builder()
            .title(tr("Collector Interest"))
            .subtitle(glib::markup_escape_text(subtitle).as_str())
            .build();
        if let Some((label, action)) = button {
            let b = gtk::Button::builder()
                .label(label)
                .valign(gtk::Align::Center)
                .build();
            let this = self.clone();
            b.connect_clicked(move |_| action(&this));
            row.add_suffix(&b);
        }
        self.list.append(&row);
    }

    fn show_idle(&self) {
        self.clear();
        self.header(
            &tr(
                "How sought-after this CD is, from Discogs: who wants it, how scarce it is, \
                 and what it sells for.",
            ),
            Some((&tr("Check on Discogs"), Box::new(|c: &Self| c.check(None)))),
        );
    }

    fn show_busy(&self) {
        self.clear();
        let row = adw::ActionRow::builder()
            .title(tr("Collector Interest"))
            .subtitle(tr("Checking Discogs…"))
            .build();
        row.add_suffix(&adw::Spinner::new());
        self.list.append(&row);
    }

    fn show_error(&self, e: &str) {
        self.clear();
        self.header(
            e,
            Some((&tr("Try Again"), Box::new(|c: &Self| c.check(None)))),
        );
    }

    /// Look the copy up, or fetch release `id` the user picked.
    fn check(&self, id: Option<u64>) {
        let Some(track) = self.track.borrow().clone() else {
            return;
        };
        let this = self.clone();
        glib::spawn_future_local(async move {
            let token = match token().await {
                Ok(Some(t)) => t,
                Ok(None) => return this.ask_for_token(),
                Err(e) => {
                    crate::diag::error(&format!("Discogs token from keyring: {e:#}"));
                    return this.show_error(&trf(
                        "Could not read the Discogs token from the keyring: {e}",
                        &[("e", &e)],
                    ));
                }
            };
            this.show_busy();
            let t = track.clone();
            let result = runtime()
                .spawn_blocking(move || {
                    let ids = kyumus_import::tags::release_ids(&t);
                    let outcome = match id {
                        Some(id) => {
                            discogs::report(&token, id).map(|r| Outcome::Found(Box::new(r)))
                        }
                        None => discogs::lookup(&token, &ids),
                    };
                    (ids, outcome)
                })
                .await;
            // The page may have switched to another copy meanwhile.
            if this.track.borrow().as_ref() != Some(&track) {
                return;
            }
            match result {
                Ok((_, Ok(Outcome::Found(r)))) => {
                    REPORTS.with_borrow_mut(|m| m.insert(track, (*r).clone()));
                    this.show_report(&r);
                }
                Ok((_, Ok(Outcome::Choose(c)))) => this.show_choices(&c),
                Ok((ids, Ok(Outcome::NotFound))) => this.show_not_found(&ids),
                Ok((_, Err(e))) => this.show_error(&e.to_string()),
                Err(e) => this.show_error(&e.to_string()),
            }
        });
    }

    fn ask_for_token(&self) {
        let dialog = adw::AlertDialog::builder()
            .heading(tr("Discogs Token Needed"))
            .body(tr(
                "Discogs only answers apps that send a personal access token. Generate one \
                 on Discogs under Settings → Developers, then paste it into Preferences.",
            ))
            .close_response("close")
            .default_response("prefs")
            .build();
        dialog.add_responses(&[
            ("close", &tr("_Cancel")),
            ("prefs", &tr("Open _Preferences")),
        ]);
        dialog.set_response_appearance("prefs", adw::ResponseAppearance::Suggested);
        let ctx = self.ctx.clone();
        dialog.connect_response(None, move |_, r| {
            if r == "prefs" {
                crate::prefs::show(&ctx, Some("playback"));
            }
        });
        dialog.present(Some(&self.ctx.window));
    }

    fn show_report(&self, r: &Report) {
        self.clear();
        let d = &r.desirability;
        let level = match d.level() {
            Level::High => tr("High"),
            Level::Moderate => tr("Moderate"),
            Level::Low => tr("Low"),
        };
        let price = r
            .lowest_price
            .as_ref()
            .map(|(v, cur)| format!("{v:.2} {cur}"));
        let title = trf(
            "Desirability {score} / 10 · {level}",
            &[("score", &format!("{:.1}", d.score)), ("level", &level)],
        );
        let head = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&title).as_str())
            .subtitle(tr(
                "Mixes demand (want/have, 40%), scarcity (copies for sale against owners, \
                 30%) and the lowest price (30%).",
            ))
            .css_classes(["discogs-score"])
            .build();
        let refresh = gtk::Button::builder()
            .icon_name("view-refresh-symbolic")
            .tooltip_text(tr("Check Again"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        {
            let this = self.clone();
            let id = r.id;
            refresh.connect_clicked(move |_| this.check(Some(id)));
        }
        head.add_suffix(&refresh);
        self.list.append(&head);

        let property = |title: &str, value: &str| {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(title).as_str())
                .subtitle(glib::markup_escape_text(value).as_str())
                .css_classes(["property"])
                .build();
            self.list.append(&row);
        };
        property(
            &tr("Have / Want"),
            &trf(
                "{have} have it, {want} want it",
                &[("have", &r.have), ("want", &r.want)],
            ),
        );
        property(
            &tr("For Sale"),
            &match (&price, r.for_sale) {
                (_, 0) => tr("None"),
                (Some(p), n) => trf("{n}, from {p}", &[("n", &n), ("p", p)]),
                (None, n) => n.to_string(),
            },
        );
        if let Some((avg, count)) = r.rating {
            property(
                &tr("Community Rating"),
                &trf(
                    "{avg} / 5 from {count}",
                    &[("avg", &format!("{avg:.2}")), ("count", &count)],
                ),
            );
        }
        let mut release = vec![r.title.clone()];
        if !r.format.is_empty() {
            release.push(r.format.clone());
        }
        release.extend(r.country.clone());
        release.extend(r.year.map(|y| y.to_string()));
        property(&tr("Matched Release"), &release.join(" · "));

        // The credit Discogs requires, linked to the release.
        let credit = gtk::LinkButton::builder()
            .uri(&r.url)
            .label(tr("Data provided by Discogs"))
            .halign(gtk::Align::Start)
            .build();
        let row = gtk::ListBoxRow::builder()
            .activatable(false)
            .child(&credit)
            .build();
        self.list.append(&row);

        // Drop it from view once it's six hours old.
        let left = discogs::MAX_AGE.saturating_sub(r.fetched.elapsed());
        let this = self.clone();
        let track = self.track.borrow().clone();
        glib::timeout_add_local_once(left, move || {
            if *this.track.borrow() == track {
                this.set_release(track);
            }
        });
    }

    fn show_choices(&self, found: &[Candidate]) {
        self.clear();
        self.header(
            &tr("Several CD releases match. Pick the one you have."),
            None,
        );
        for c in found {
            let mut sub = vec![c.format.clone()];
            sub.extend(c.catalogue_number.clone());
            sub.extend(c.country.clone());
            sub.extend(c.year.clone());
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&c.title).as_str())
                .subtitle(glib::markup_escape_text(&sub.join(" · ")).as_str())
                .activatable(true)
                .build();
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            let this = self.clone();
            let id = c.id;
            row.connect_activated(move |_| this.check(Some(id)));
            self.list.append(&row);
        }
    }

    fn show_not_found(&self, ids: &ReleaseIds) {
        self.clear();
        let has_ids = ids.musicbrainz.is_some() || ids.barcode.is_some();
        self.header(
            &if has_ids {
                tr("Discogs has no CD release matching this one's tags.")
            } else {
                tr(
                    "This copy has no MusicBrainz release ID, barcode or catalogue number to \
                    look it up by.",
                )
            },
            Some((&tr("Try Again"), Box::new(|c: &Self| c.check(None)))),
        );
        let search = gtk::LinkButton::builder()
            .uri(discogs::search_url(ids, &self.name))
            .label(tr("Search on Discogs"))
            .halign(gtk::Align::Start)
            .build();
        self.list.append(
            &gtk::ListBoxRow::builder()
                .activatable(false)
                .child(&search)
                .build(),
        );
    }
}
