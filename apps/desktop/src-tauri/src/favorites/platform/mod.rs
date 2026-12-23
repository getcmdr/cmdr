//! Which favorites a first launch seeds, and which letters the location picker ships with, per OS.
//! A platform seam (`docs/guides/platform-seams.md`): one arm per OS, picked below.

use std::path::{Path, PathBuf};

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn(&Path) -> Vec<(PathBuf, &'static str, char)> = default_seed;
}

/// The folders a first launch seeds as favorites, in menu order, each with the name its row
/// shows and its default picker letter (`../letters.rs`).
///
/// The names are this OS's own words for the places (`docs/style-guide.md` § "Platform
/// vocabulary"), in English: a seeded name is written to `favorites.json` once and is the
/// user's to rename from then on, so it never follows the UI language. The letters are the
/// name's most telling free letter, clear of `C`, `I`, and `S`, which [`default_volume_letters`] takes.
pub(super) use imp::default_seed;

/// The id of the switcher's Servers row, which the frontend synthesizes
/// (`navigation/volume-grouping.ts`) and every MCP surface names the same way.
const SERVERS_ROW_ID: &str = "network";

/// The default letters of the picker's non-favorite rows, by volume id: `C` for the boot disk (the
/// drive letter people coming from Total Commander expect), `S` for Servers, and on macOS `I`
/// for iCloud Drive.
pub(super) fn default_volume_letters() -> Vec<(String, char)> {
    [
        (cmdr_fs::volume::DEFAULT_VOLUME_ID.to_string(), 'C'),
        (SERVERS_ROW_ID.to_string(), 'S'),
    ]
    .into_iter()
    .chain(imp::cloud_letter())
    .collect()
}
