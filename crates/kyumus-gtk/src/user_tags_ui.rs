//! Personal tags: the row of tags on an album page (add, remove, open), the
//! tags to give an album being imported, the Tags section, and renaming or deleting a tag from its page.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use adw::{glib, gtk};
use kyumus_library::{AlbumScope, TagSummary, UserTag};

use crate::ctx::Ctx;
use crate::i18n::{tr, trf};
use crate::pages;
use crate::widgets::grid;
use crate::widgets::tile::Tile;

// ---- the album page ----

/// Called with the name of the tag picked or typed.
type Pick = Rc<dyn Fn(String)>;

fn flow_box() -> adw::WrapBox {
    adw::WrapBox::builder()
        .child_spacing(6)
        .line_spacing(6)
        .css_classes(["user-tags"])
        .build()
}

/// `WrapBox::remove_all` needs libadwaita 1.8.
fn clear(flow: &adw::WrapBox) {
    while let Some(c) = flow.first_child() {
        flow.remove(&c);
    }
}

/// The album's tags as chips, and a button to add one. Hidden while the
/// album has none: [`add_to_album`] opens the picker from the album's menu.
pub fn album_row(ctx: &Ctx, album: i64) -> adw::WrapBox {
    let flow = flow_box();
    let refresh: Rc<dyn Fn()> = {
        let flow = flow.downgrade();
        let ctx = ctx.clone();
        Rc::new(move || {
            let Some(flow) = flow.upgrade() else { return };
            let ctx = ctx.clone();
            glib::spawn_future_local(async move {
                match ctx.db.query(move |lib| lib.album_user_tags(album)).await {
                    Ok(tags) => fill(&ctx, &flow, album, &tags),
                    Err(e) => ctx.error("Could not read the album's tags", &e),
                }
            });
        })
    };
    refresh();
    {
        let flow = flow.downgrade();
        ctx.on_tags_changed(move || {
            let Some(_) = flow.upgrade() else {
                return false;
            };
            refresh();
            true
        });
    }
    flow
}

fn fill(ctx: &Ctx, flow: &adw::WrapBox, album: i64, tags: &[UserTag]) {
    clear(flow);
    for t in tags {
        let open = {
            let ctx = ctx.clone();
            let t = t.clone();
            move || open_tag(&ctx, t.id, &t.name)
        };
        let remove = {
            let ctx = ctx.clone();
            let id = t.id;
            move || {
                let ctx = ctx.clone();
                glib::spawn_future_local(async move {
                    match ctx.db.write(move |lib| lib.untag_album(album, id)).await {
                        Ok(()) => ctx.tags_changed(),
                        Err(e) => ctx.error("Could not remove the tag", &e),
                    }
                });
            }
        };
        flow.append(&chip(&t.name, Some(Box::new(open)), Box::new(remove)));
    }
    let pick: Pick = {
        let ctx = ctx.clone();
        Rc::new(move |name: String| {
            let ctx = ctx.clone();
            glib::spawn_future_local(async move {
                let done = ctx
                    .db
                    .write(move |lib| {
                        let t = lib.user_tag(&name)?;
                        lib.tag_album(album, t.id)
                    })
                    .await;
                match done {
                    Ok(()) => ctx.tags_changed(),
                    Err(e) => ctx.error("Could not add the tag", &e),
                }
            });
        })
    };
    let names = tags.iter().map(|t| t.name.clone()).collect();
    let add = add_button(ctx, names, pick);
    if tags.is_empty()
        && let Some(popover) = add.popover()
    {
        // Shown only for the picker: hide again if nothing was added.
        let flow = flow.downgrade();
        popover.connect_closed(move |_| {
            if let Some(flow) = flow.upgrade() {
                flow.set_visible(false);
            }
        });
    }
    flow.append(&add);
    flow.set_visible(!tags.is_empty());
}

/// Open the tag picker of an [`album_row`], showing the row if it was
/// hidden.
pub fn add_to_album(row: &adw::WrapBox) {
    if let Some(add) = row.last_child().and_downcast::<gtk::MenuButton>() {
        row.set_visible(true);
        add.popup();
    }
}

// ---- the import dialog ----

/// Tags to give an album once it's imported, starting with `initial`: chips
/// and an Add Tag button, and the list as it stands.
pub fn pending_row(ctx: &Ctx, initial: Vec<String>) -> (adw::WrapBox, Rc<RefCell<Vec<String>>>) {
    let flow = flow_box();
    let names = Rc::new(RefCell::new(initial));
    refill_pending(ctx, &flow, &names);
    (flow, names)
}

fn refill_pending(ctx: &Ctx, flow: &adw::WrapBox, names: &Rc<RefCell<Vec<String>>>) {
    clear(flow);
    for name in names.borrow().iter() {
        let remove = {
            let (ctx, flow, names) = (ctx.clone(), flow.downgrade(), names.clone());
            let name = name.clone();
            move || {
                names.borrow_mut().retain(|n| n != &name);
                if let Some(flow) = flow.upgrade() {
                    refill_pending(&ctx, &flow, &names);
                }
            }
        };
        flow.append(&chip(name, None, Box::new(remove)));
    }
    let pick: Pick = {
        let (ctx, flow, names) = (ctx.clone(), flow.downgrade(), names.clone());
        Rc::new(move |name: String| {
            let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
            let key = name.to_lowercase();
            if name.is_empty() || names.borrow().iter().any(|n| n.to_lowercase() == key) {
                return;
            }
            names.borrow_mut().push(name);
            if let Some(flow) = flow.upgrade() {
                refill_pending(&ctx, &flow, &names);
            }
        })
    };
    flow.append(&add_button(ctx, names.borrow().clone(), pick));
}

// ---- shared ----

/// A tag: its name (which opens it, if `open` is given) and a remove button.
fn chip(name: &str, open: Option<Box<dyn Fn()>>, remove: Box<dyn Fn()>) -> gtk::Box {
    let bx = gtk::Box::builder()
        .halign(gtk::Align::Start)
        .css_classes(["tag-chip", "linked"])
        .build();
    let label = gtk::Button::builder()
        .label(name)
        .css_classes(["tag-name"])
        .build();
    match open {
        Some(open) => {
            label.set_tooltip_text(Some(&tr("Albums with This Tag")));
            label.connect_clicked(move |_| open());
        }
        None => label.set_can_target(false),
    }
    let rm = gtk::Button::builder()
        .icon_name("window-close-symbolic")
        .tooltip_text(trf("Remove “{tag}”", &[("tag", &name)]))
        .css_classes(["tag-remove"])
        .build();
    rm.connect_clicked(move |_| remove());
    bx.append(&label);
    bx.append(&rm);
    bx
}

/// "Add Tag", with a popover to pick a tag or name a new one. Tags named
/// in `taken` (already on the album) aren't offered.
fn add_button(ctx: &Ctx, taken: Vec<String>, pick: Pick) -> gtk::MenuButton {
    let entry = gtk::SearchEntry::builder()
        .placeholder_text(tr("Find or create a tag"))
        .build();
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(320)
        .child(&list)
        .build();
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .width_request(280)
        .build();
    content.append(&entry);
    content.append(&scroller);
    let popover = gtk::Popover::builder().child(&content).build();
    let button = gtk::MenuButton::builder()
        .popover(&popover)
        .child(
            &adw::ButtonContent::builder()
                .icon_name("list-add-symbolic")
                .label(tr("Add Tag"))
                .build(),
        )
        .halign(gtk::Align::Start)
        .css_classes(["flat", "tag-add"])
        .build();

    let taken: Rc<Vec<String>> = Rc::new(taken.iter().map(|n| n.to_lowercase()).collect());
    let all: Rc<RefCell<Vec<TagSummary>>> = Rc::default();
    let choose: Pick = {
        let popover = popover.downgrade();
        Rc::new(move |name: String| {
            if let Some(p) = popover.upgrade() {
                p.popdown();
            }
            pick(name);
        })
    };

    let show = {
        let list = list.clone();
        let all = all.clone();
        let taken = taken.clone();
        let choose = choose.clone();
        move |text: &str| {
            list.remove_all();
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            let needle = text.to_lowercase();
            let all = all.borrow();
            let matches: Vec<&TagSummary> = all
                .iter()
                .filter(|t| !taken.contains(&t.name.to_lowercase()))
                .filter(|t| needle.is_empty() || t.name.to_lowercase().contains(&needle))
                .collect();
            let exists =
                all.iter().any(|t| t.name.to_lowercase() == needle) || taken.contains(&needle);
            if !text.is_empty() && !exists {
                let row = adw::ActionRow::builder()
                    .title(
                        glib::markup_escape_text(&trf("Create “{tag}”", &[("tag", &text)]))
                            .as_str(),
                    )
                    .activatable(true)
                    .build();
                row.add_prefix(&gtk::Image::from_icon_name("list-add-symbolic"));
                let choose = choose.clone();
                let text = text.clone();
                row.connect_activated(move |_| choose(text.clone()));
                list.append(&row);
            }
            for t in matches {
                let row = adw::ActionRow::builder()
                    .title(glib::markup_escape_text(&t.name).as_str())
                    .subtitle(crate::format::count(t.albums, "album"))
                    .activatable(true)
                    .build();
                let choose = choose.clone();
                let name = t.name.clone();
                row.connect_activated(move |_| choose(name.clone()));
                list.append(&row);
            }
            if list.first_child().is_none() {
                let note = if taken.contains(&needle) {
                    trf("This album already has “{tag}”.", &[("tag", &text)])
                } else if all.is_empty() {
                    tr("No tags yet. Type a name to create the first.")
                } else {
                    tr("This album has every tag. Type a name to create another.")
                };
                list.append(
                    &gtk::Label::builder()
                        .label(note)
                        .wrap(true)
                        .margin_top(12)
                        .margin_bottom(12)
                        .margin_start(12)
                        .margin_end(12)
                        .css_classes(["dim-label"])
                        .build(),
                );
            }
        }
    };
    {
        let show = show.clone();
        entry.connect_search_changed(move |e| show(&e.text()));
    }
    {
        // Enter takes the first row: "Create …" or the best match.
        let list = list.clone();
        entry.connect_activate(move |_| {
            if let Some(row) = list.row_at_index(0) {
                row.activate();
            }
        });
    }
    {
        let ctx = ctx.clone();
        let entry = entry.clone();
        popover.connect_show(move |_| {
            entry.set_text("");
            entry.grab_focus();
            let ctx = ctx.clone();
            let all = all.clone();
            let show = show.clone();
            glib::spawn_future_local(async move {
                if let Ok(tags) = ctx.db.query(|lib| lib.user_tags()).await {
                    all.replace(tags);
                    show("");
                }
            });
        });
    }
    button
}

// ---- the Tags section and a tag's page ----

pub fn tags_page(ctx: &Ctx) -> adw::NavigationPage {
    let store = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
    let open = {
        let ctx = ctx.clone();
        move |t: &TagSummary| open_tag(&ctx, t.id, &t.name)
    };
    let grid = grid::grid_view(&store, grid::SMALL_TILE, false, Tile::show_tag, open);
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&grid)
        .vexpand(true)
        .build();
    let empty = adw::StatusPage::builder()
        .icon_name("user-bookmarks-symbolic")
        .title(tr("No Tags Yet"))
        .description(tr(
            "Tag albums with anything that matters to you: where you bought them, a place, \
             a time in your life. Open an album and press Add Tag.",
        ))
        .build();
    let stack = gtk::Stack::new();
    stack.add_named(&scroller, Some("grid"));
    stack.add_named(&empty, Some("empty"));
    let heading = adw::WindowTitle::new(&tr("Tags"), "");
    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&heading));
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&stack));
    let page = adw::NavigationPage::builder()
        .title(tr("Tags"))
        .tag("tags")
        .child(&view)
        .build();
    let load: Rc<dyn Fn()> = {
        let ctx = ctx.clone();
        Rc::new(move || {
            let ctx = ctx.clone();
            let store = store.clone();
            let heading = heading.clone();
            let stack = stack.clone();
            glib::spawn_future_local(async move {
                match ctx.db.query(|lib| lib.user_tags()).await {
                    Ok(list) => {
                        heading.set_subtitle(&crate::format::count(list.len() as u32, "tag"));
                        stack.set_visible_child_name(if list.is_empty() {
                            "empty"
                        } else {
                            "grid"
                        });
                        grid::fill(&store, list);
                    }
                    Err(e) => ctx.error("Could not list tags", &e),
                }
            });
        })
    };
    {
        let load = load.clone();
        pages::people::reload_on_change(ctx, &page, move || load());
    }
    {
        let page = page.downgrade();
        ctx.on_tags_changed(move || {
            if page.upgrade().is_none() {
                return false;
            }
            load();
            true
        });
    }
    page
}

/// The albums with a tag, with Rename and Delete in the header.
pub fn open_tag(ctx: &Ctx, id: i64, name: &str) {
    let menu = gtk::gio::Menu::new();
    menu.append(Some(&tr("Rename Tag…")), Some("tag.rename"));
    menu.append(Some(&tr("Delete Tag…")), Some("tag.delete"));
    let more = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .tooltip_text(tr("Tag"))
        .menu_model(&menu)
        .build();
    let page = pages::albums::page_with(
        ctx,
        AlbumScope::UserTag(id),
        name,
        &format!("user-tag-{id}"),
        Some(more.upcast_ref()),
    );
    let actions = gtk::gio::SimpleActionGroup::new();
    let rename = gtk::gio::SimpleAction::new("rename", None);
    {
        let ctx = ctx.clone();
        let page = page.downgrade();
        let name = name.to_owned();
        rename.connect_activate(move |_, _| {
            if let Some(p) = page.upgrade() {
                rename_dialog(&ctx, &p, id, &name);
            }
        });
    }
    let delete = gtk::gio::SimpleAction::new("delete", None);
    {
        let ctx = ctx.clone();
        let page = page.downgrade();
        let name = name.to_owned();
        delete.connect_activate(move |_, _| {
            if let Some(p) = page.upgrade() {
                delete_dialog(&ctx, &p, id, &name);
            }
        });
    }
    actions.add_action(&rename);
    actions.add_action(&delete);
    page.insert_action_group("tag", Some(&actions));
    ctx.push_page(&page);
}

fn rename_dialog(ctx: &Ctx, page: &adw::NavigationPage, id: i64, name: &str) {
    let entry = gtk::Entry::builder()
        .text(name)
        .activates_default(true)
        .build();
    let dialog = adw::AlertDialog::builder()
        .heading(tr("Rename Tag"))
        .body(tr("Using another tag's name merges the two."))
        .extra_child(&entry)
        .close_response("cancel")
        .default_response("rename")
        .build();
    dialog.add_responses(&[("cancel", &tr("_Cancel")), ("rename", &tr("_Rename"))]);
    dialog.set_response_appearance("rename", adw::ResponseAppearance::Suggested);
    let window = ctx.window.clone();
    let ctx = ctx.clone();
    let page = page.downgrade();
    dialog.connect_response(Some("rename"), move |_, _| {
        let name = entry.text().to_string();
        let ctx = ctx.clone();
        let page = page.clone();
        glib::spawn_future_local(async move {
            match ctx
                .db
                .write(move |lib| lib.rename_user_tag(id, &name))
                .await
            {
                Ok(t) => {
                    ctx.tags_changed();
                    if let Some(p) = page.upgrade() {
                        // The page's title, or a merged tag's page.
                        ctx.nav.pop_to_page(&p);
                        ctx.nav.pop();
                    }
                    open_tag(&ctx, t.id, &t.name);
                }
                Err(e) => ctx.error("Could not rename the tag", &e),
            }
        });
    });
    dialog.present(Some(&window));
}

fn delete_dialog(ctx: &Ctx, page: &adw::NavigationPage, id: i64, name: &str) {
    let dialog = adw::AlertDialog::builder()
        .heading(trf("Delete “{tag}”?", &[("tag", &name)]))
        .body(tr(
            "The tag is taken off every album. The albums themselves aren't touched.",
        ))
        .close_response("cancel")
        .default_response("cancel")
        .build();
    dialog.add_responses(&[("cancel", &tr("_Cancel")), ("delete", &tr("_Delete"))]);
    dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    let window = ctx.window.clone();
    let ctx = ctx.clone();
    let page = page.downgrade();
    dialog.connect_response(Some("delete"), move |_, _| {
        let ctx = ctx.clone();
        let page = page.clone();
        glib::spawn_future_local(async move {
            match ctx.db.write(move |lib| lib.delete_user_tag(id)).await {
                Ok(()) => {
                    ctx.tags_changed();
                    if let Some(p) = page.upgrade() {
                        ctx.nav.pop_to_page(&p);
                        ctx.nav.pop();
                    }
                }
                Err(e) => ctx.error("Could not delete the tag", &e),
            }
        });
    });
    dialog.present(Some(&window));
}
