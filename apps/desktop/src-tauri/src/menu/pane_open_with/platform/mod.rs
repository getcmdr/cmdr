//! Which OS has the pane's "Open with" menu: macOS. The others offer no apps and open nothing.

use std::future::Future;

use cmdr_listing::Listings;
use tauri::AppHandle;

use super::{Offered, OpenWithOutcome, OpenWithRows};
use crate::file_system::open_rules::RuleApp;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(any(target_os = "linux", target_os = "windows"), path = "none.rs")]
mod imp;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape). An
/// `async fn` doesn't coerce to a fn pointer, so these name each one's arguments and its answer.
fn _signatures(app: &AppHandle, listings: &Listings, picked: RuleApp, rows: OpenWithRows) {
    fn resolves_to<T, F: Future<Output = T>>(_: F) {}
    resolves_to::<Option<Offered>, _>(offered(app, listings, rows.clone()));
    let _: fn(&AppHandle, &Listings, &OpenWithRows) -> bool = is_offered;
    resolves_to::<OpenWithOutcome, _>(open_with(app, listings, picked, rows.clone()));
    resolves_to::<OpenWithOutcome, _>(open_with_other(app, listings, rows));
}

/// Whether an app can be handed the rows at all: not when one is a folder only Cmdr reads.
pub(crate) use imp::is_offered;

/// The apps the OS offers for every one of the rows, its default first, and whether one is a folder.
/// `None` when it didn't answer in time.
pub(crate) use imp::offered;

/// Opens the rows with an app, looked up afresh, and remembers it as the right-click menu does.
pub(crate) use imp::open_with;

/// Opens the rows with an app picked in the OS's panel.
pub(crate) use imp::open_with_other;
