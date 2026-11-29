//! Preferences → Appearance: light or dark style, and whether albums tint
//! the accent colour from their cover or the system accent is used.

use std::path::{Path, PathBuf};

use adw::prelude::*;
use serde::{Deserialize, Serialize};

use crate::ctx::Ctx;
use crate::i18n::{N_, tr};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub style: Style,
    /// Tint album pages and the player with the cover's colour; otherwise
    /// the system accent colour is used everywhere.
    pub accent_from_cover: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            style: Style::System,
            accent_from_cover: true,
        }
    }
}

fn file(data_dir: &Path) -> PathBuf {
    data_dir.join("appearance.json")
}

impl Appearance {
    pub fn load(data_dir: &Path) -> Self {
        std::fs::read(file(data_dir))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn save(&self, data_dir: &Path) {
        if let Ok(json) = serde_json::to_vec_pretty(self)
            && let Err(e) = std::fs::write(file(data_dir), json)
        {
            crate::diag::warn(&format!("could not save appearance settings: {e}"));
        }
    }

    pub fn apply(&self) {
        adw::StyleManager::default().set_color_scheme(match self.style {
            Style::System => adw::ColorScheme::Default,
            Style::Light => adw::ColorScheme::ForceLight,
            Style::Dark => adw::ColorScheme::ForceDark,
        });
        crate::accent::set_follow_cover(self.accent_from_cover);
    }
}

const STYLES: [(Style, &str); 3] = [
    (Style::System, N_("Follow System")),
    (Style::Light, N_("Light")),
    (Style::Dark, N_("Dark")),
];

pub fn page(ctx: &Ctx) -> adw::PreferencesPage {
    let current = Appearance::load(&ctx.data_dir);
    let style = adw::ComboRow::builder()
        .title(tr("Style"))
        .model(&gtk::StringList::new(
            &STYLES.map(|(_, n)| tr(n)).each_ref().map(String::as_str),
        ))
        .selected(
            STYLES
                .iter()
                .position(|(s, _)| *s == current.style)
                .unwrap_or(0) as u32,
        )
        .build();
    let accent = adw::SwitchRow::builder()
        .title(tr("Accent Colour from Cover Art"))
        .subtitle(tr(
            "Album pages and the player take their colour from the cover. \
             Off uses the system accent colour.",
        ))
        .active(current.accent_from_cover)
        .build();
    let group = adw::PreferencesGroup::builder()
        .title(tr("Appearance"))
        .build();
    group.add(&style);
    group.add(&accent);
    let contrast = adw::ActionRow::builder()
        .title(tr("High Contrast"))
        .subtitle(tr(
            "Follows the system setting (Accessibility → High Contrast)",
        ))
        .build();
    group.add(&contrast);

    let save = {
        let (ctx, style, accent) = (ctx.clone(), style.clone(), accent.clone());
        move || {
            let a = Appearance {
                style: STYLES[style.selected() as usize % STYLES.len()].0,
                accent_from_cover: accent.is_active(),
            };
            a.apply();
            a.save(&ctx.data_dir);
        }
    };
    let save = std::rc::Rc::new(save);
    {
        let s = save.clone();
        style.connect_selected_notify(move |_| s());
    }
    accent.connect_active_notify(move |_| save());

    let page = adw::PreferencesPage::builder()
        .title(tr("Appearance"))
        .name("appearance")
        .icon_name("applications-graphics-symbolic")
        .build();
    page.add(&group);
    page
}
