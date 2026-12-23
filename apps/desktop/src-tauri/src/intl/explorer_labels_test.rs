//! "Open in Cmdr" in Explorer's menu, drawn by the Store build's handler DLL
//! (`crates/cmdr-explorer-command/`) from a generated table: it says what the catalogs say, and
//! picks the language this app would.

use std::collections::HashMap;

use super::resolve::{base_language, resolve_ui_locale};
use super::shipped_locales::SHIPPED_LOCALES;

const KEY: &str = "settings.finderExtension.card";

/// A catalog's own text for the item, or `None` where it inherits one.
fn catalog_text(tag: &str) -> Option<String> {
    let messages = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../src/lib/intl/messages");
    let raw = std::fs::read_to_string(messages.join(tag).join("settings.json")).ok()?;
    let catalog: serde_json::Value = serde_json::from_str(&raw).expect("a catalog is JSON");
    catalog.get(KEY)?.as_str().map(str::to_string)
}

/// The languages Windows may list: each catalog's own tag, each shipped language in every
/// two-letter region, and one Cmdr doesn't ship.
fn windows_languages() -> Vec<String> {
    let mut tags = vec!["fi-FI".to_string()];
    for locale in SHIPPED_LOCALES {
        tags.push(locale.tag.to_string());
        let language = base_language(locale.tag);
        for first in 'A'..='Z' {
            tags.extend(('A'..='Z').map(|second| format!("{language}-{first}{second}")));
        }
    }
    tags
}

#[test]
fn explorers_label_reads_as_this_app_would_in_every_language() {
    let texts: HashMap<&str, String> = SHIPPED_LOCALES
        .iter()
        .map(|locale| {
            let text = catalog_text(locale.tag).or_else(|| catalog_text(base_language(locale.tag)));
            (locale.tag, text.expect("every language has the item's name"))
        })
        .collect();
    for tag in windows_languages() {
        let preferences = [tag];
        let locale = resolve_ui_locale(&preferences, SHIPPED_LOCALES).unwrap_or_else(|| "en".to_string());
        assert_eq!(
            cmdr_explorer_command::label_for(&preferences),
            texts[locale.as_str()],
            "{preferences:?}: run `pnpm intl:explorer-labels` from apps/desktop"
        );
    }
}
