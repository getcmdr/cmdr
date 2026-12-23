//! The menu item's text, in the first of the reader's Windows display languages Cmdr ships.

use crate::labels::{DEFAULT_SCRIPTS, LABELS, REGION_SCRIPTS};

/// One language's text, in the script its readers read. All tags are lowercase.
pub(crate) struct Label {
    pub language: &'static str,
    pub script: &'static str,
    pub text: &'static str,
}

/// The label for a reader whose Windows display languages are `preferences`, in order
/// (`de-DE`, `zh-Hant-TW`). English when none of them ships.
///
/// Same rule as the app's own language pick (`src-tauri/src/intl/resolve.rs`): the same language
/// in the same script, so `pt-PT` reads the Brazilian text but `zh-TW` never the Simplified one.
/// The app also walks regional variants, which no label has.
pub fn label_for(preferences: &[String]) -> &'static str {
    preferences
        .iter()
        .find_map(|preference| label_in(&preference.replace('_', "-").to_ascii_lowercase()))
        .unwrap_or("Open in Cmdr")
}

fn label_in(tag: &str) -> Option<&'static str> {
    let language = tag.split('-').next()?;
    let script = script_of(tag, language)?;
    LABELS
        .iter()
        .find(|label| label.language == language && label.script == script)
        .map(|label| label.text)
}

/// The script a tag is written in: its own script subtag, else what its region implies, else the
/// language's usual one. `None` for a language Cmdr doesn't ship.
fn script_of<'a>(tag: &'a str, language: &str) -> Option<&'a str> {
    let (_, usual) = DEFAULT_SCRIPTS.iter().find(|(shipped, _)| *shipped == language)?;
    // A one-letter subtag opens an extension, whose parts name no script or region.
    let subtags = || tag.split('-').skip(1).take_while(|part| part.len() > 1);
    if let Some(script) = subtags().find(|part| part.len() == 4 && part.bytes().all(|b| b.is_ascii_alphabetic())) {
        return Some(script);
    }
    let implied = subtags().find_map(|part| {
        REGION_SCRIPTS
            .iter()
            .find(|(shipped, region, _)| *shipped == language && *region == part)
    });
    Some(implied.map_or(*usual, |(_, _, script)| *script))
}

#[cfg(test)]
#[path = "label_tests.rs"]
mod tests;
