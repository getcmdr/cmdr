//! The answers a test put in place of the backend's own (`set_test_ipc_answer`), and the one the
//! `network` volume reads itself: a refused share list. `playwright-e2e` builds only.
#![cfg(feature = "playwright-e2e")]

use crate::ignore_poison::IgnorePoison;

/// One stubbed IPC answer (`commands::e2e::set_test_ipc_answer`): `Ok` resolves the call, `Err` rejects it.
pub(crate) type StubbedIpcAnswer = Result<serde_json::Value, serde_json::Value>;

pub(crate) static STUBBED_IPC_ANSWERS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, StubbedIpcAnswer>>,
> = std::sync::LazyLock::new(Default::default);

/// The pseudo-command a test stubs (through `set_test_ipc_answer`) to make every server's share
/// list refuse a person's listing with that `ShareListError`, before any host lookup or dial: a
/// server wanting an account is a state no fixture outside the SMB Docker stack can produce.
pub const SHARE_LIST_LISTING_STUB: &str = "share_list_listing";

/// The share-list refusal a test stubbed under [`SHARE_LIST_LISTING_STUB`], if any.
pub fn stubbed_share_list_refusal() -> Option<cmdr_fs::share_list::ShareListError> {
    let stubbed = STUBBED_IPC_ANSWERS
        .lock_ignore_poison()
        .get(SHARE_LIST_LISTING_STUB)
        .cloned()?;
    let value = match stubbed {
        Ok(value) | Err(value) => value,
    };
    serde_json::from_value(value).ok()
}
