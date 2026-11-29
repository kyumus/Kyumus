//! Translations (gettext). Strings are marked with [`tr`] (and `toast`,
//! `error`, `N_` for constants); `po/` holds the catalog.

use gettextrs::{bind_textdomain_codeset, bindtextdomain, textdomain};

pub const DOMAIN: &str = "kyumus";

/// Where compiled catalogs are: `KYUMUS_LOCALEDIR`, else `share/locale`
/// beside the binary's prefix (`/app/bin/kyumus` → `/app/share/locale`).
fn locale_dir() -> std::path::PathBuf {
    if let Some(d) = std::env::var_os("KYUMUS_LOCALEDIR") {
        return d.into();
    }
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent()?.parent().map(|p| p.join("share/locale")))
        .unwrap_or_else(|| "/usr/share/locale".into())
}

/// GTK sets the locale itself when it starts; this only binds the catalog.
pub fn init() {
    let _ = bindtextdomain(DOMAIN, locale_dir());
    let _ = bind_textdomain_codeset(DOMAIN, "UTF-8");
    let _ = textdomain(DOMAIN);
}

/// Translate `s`.
pub fn tr(s: &str) -> String {
    if s.is_empty() {
        return String::new();
    }
    gettextrs::gettext(s)
}

/// Mark a constant for extraction; translate it with [`tr`] where used.
#[allow(non_snake_case)]
pub const fn N_(s: &str) -> &str {
    s
}

/// Translate `s`, then fill in `{name}` placeholders.
pub fn trf(s: &str, args: &[(&str, &dyn std::fmt::Display)]) -> String {
    let mut out = tr(s);
    for (k, v) in args {
        out = out.replace(&format!("{{{k}}}"), &v.to_string());
    }
    out
}

/// `n` of something, with the language's plural forms.
pub fn ntr(one: &str, many: &str, n: u32) -> String {
    gettextrs::ngettext(one, many, n).replace("{n}", &n.to_string())
}
