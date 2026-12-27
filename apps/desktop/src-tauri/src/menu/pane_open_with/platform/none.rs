//! Linux and Windows: no "Open with" menu in the pane, so no apps, and nothing opens.

use tauri::AppHandle;

use super::super::{Offered, OpenWithOutcome, OpenWithRows};
use crate::file_system::open_rules::RuleApp;

/// [`super::offered`].
pub(crate) async fn offered(_rows: Vec<String>) -> Option<Offered> {
    None
}

/// [`super::open_with`].
pub(crate) async fn open_with(_app: &AppHandle, _picked: RuleApp, _rows: OpenWithRows) -> OpenWithOutcome {
    OpenWithOutcome::NotOpened
}

/// [`super::open_with_other`].
pub(crate) async fn open_with_other(_app: &AppHandle, _rows: OpenWithRows) -> OpenWithOutcome {
    OpenWithOutcome::NotOpened
}
