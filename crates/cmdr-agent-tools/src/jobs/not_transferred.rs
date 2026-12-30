//! What a copy or move couldn't bring over, as every job tool answers it.
//!
//! Each name sits in a field of its own, in its shown form, and a reason is a kind, ❌ never a message:
//! a server, or a name in it, could have chosen those words.

use cmdr_operation_log::types::{
    LoggedNotSureItem, LoggedNotTransferred, LoggedNotTransferredItem, NotTransferredReason,
};
use serde::Serialize;
use serde_json::{Value, json};

use crate::budget::fit_to_result_budget;
use crate::json::wire;
use crate::shown::{holds_escape, is_false, shown};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ItemView<'a> {
    #[serde(serialize_with = "shown")]
    path: &'a str,
    #[serde(skip_serializing_if = "is_false")]
    unaddressable: bool,
    reason: NotTransferredReason,
    /// A whole folder stayed, with `filesInside` files, `null` when nobody could count them.
    #[serde(skip_serializing_if = "is_false")]
    whole_folder: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    files_inside: Option<Option<u64>>,
    /// What it was to replace is still at the destination.
    #[serde(skip_serializing_if = "is_false")]
    original_stands: bool,
}

impl<'a> From<&'a LoggedNotTransferredItem> for ItemView<'a> {
    fn from(item: &'a LoggedNotTransferredItem) -> Self {
        Self {
            path: &item.path,
            unaddressable: holds_escape(&item.path),
            reason: item.reason,
            whole_folder: item.is_folder,
            files_inside: item.is_folder.then(|| (!item.holds_uncounted).then_some(item.files)),
            original_stands: item.original_stands,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NotSureView<'a> {
    #[serde(serialize_with = "shown")]
    path: &'a str,
    #[serde(serialize_with = "shown")]
    may_be_at: &'a str,
}

/// The items nobody can tell about, where an answer names them.
pub(super) fn not_sure_json(items: &[LoggedNotSureItem]) -> Value {
    let views = items.iter().map(|item| NotSureView {
        path: &item.path,
        may_be_at: &item.place,
    });
    wire(&views.collect::<Vec<_>>())
}

/// How many files stayed, the first items with why each did, and the ones nobody can tell about, never
/// cut. `truncated` when `items` hasn't got them all: cut to `budget` here, or past what Cmdr lists.
pub(super) fn not_transferred_json(list: &LoggedNotTransferred, budget: usize) -> Value {
    let fitted = fit_to_result_budget(list.items.iter().map(ItemView::from).collect(), budget);
    let shown_files: u64 = list.items.iter().take(fitted.items.len()).map(|item| item.files).sum();
    json!({
        "files": list.files,
        "items": wire(&fitted.items),
        "truncated": shown_files < list.files,
        "notSure": not_sure_json(&list.not_sure),
    })
}
