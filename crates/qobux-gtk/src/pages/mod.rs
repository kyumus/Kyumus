pub mod album;
pub mod albums;
pub mod artist;
pub mod import;
pub mod people;
pub mod search;
pub mod tracks;

/// A section that arrives in a later phase.
pub fn coming_later(title: &str, tag: &str, icon: &str, description: &str) -> adw::NavigationPage {
    let status = adw::StatusPage::builder()
        .icon_name(icon)
        .title(title)
        .description(description)
        .build();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&status));
    adw::NavigationPage::builder()
        .title(title)
        .tag(tag)
        .child(&view)
        .build()
}
